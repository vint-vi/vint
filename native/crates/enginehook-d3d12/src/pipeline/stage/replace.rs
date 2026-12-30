//! Native shader replacements: hand-written PC HLSL for a console stage,
//! compiled to DXIL at build time and used in place of the translator's
//! output for that one stage.
//!
//! The table is keyed by the console program's source identity
//! (`stage_key::source_key`: the container and the pixel form,
//! without the host settings), so a replacement survives a change of host
//! (AGS on or off, another adapter). The create holds the stage-store key
//! (`stage_key::stage_key`, the source key plus the host settings); [`resolve`]
//! compares it with each entry's source under this host's settings
//! (`stage_key::host_key`), so a stage key read back from disk, with no source
//! recorded in this process, still finds its replacement. `build.rs` compiles
//! `replacements/<source key>.<stage>.hlsl` with a fixed `dxc` flag set and
//! embeds the packed table; the boot decodes it once ([`load`], from
//! `install_disk_cache`).
//!
//! At the create ([`resolve`]) a listed stage is still translated (the stage
//! store serves it, from disk after the first run): the translator's answer
//! is the interface the derived root signature, the input layout and the
//! other stages were built against. The replacement's interface is checked
//! against it once per key ([`super::replace_interface`]). A match answers
//! the replacement's DXIL; a mismatch stops the create by name
//! (`shader-replacement-interface-mismatch`, every differing row logged) and
//! neither program is used. A key not in the table answers the translated
//! stage unchanged.
//!
//! A replacement that samples through the program's literal samplers names
//! its own slots of the immediate sampler range (sampler pins, see
//! `build_replacements.rs`): the translator books its slots at run time, so
//! the source cannot name them. At the create each pin is booked with the
//! description of the translated stage's immediate sampler it names; a slot
//! holding another description stops the create by name.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use enginehook_telemetry::{count, counters};

use super::replace_interface::{Interface, Mismatch, compare};
use super::super::ShaderStage;
use super::stages::{HostStage, ImmediateSlot};
use crate::error::{Error, Result, Step};

counters! {
    pub STAGE_REPLACED = "pipeline/stage-replaced";
    pub STAGE_TRANSLATED = "pipeline/stage-translated";
    pub STAGE_REPLACEMENT_REFUSED = "pipeline/stage-replacement-refused";
}

/// The table `build.rs` packed.
static EMBEDDED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/shader_replacements.bin"));

/// The replacement's interface differs from the translated stage's.
pub(in crate::pipeline) const INTERFACE_MISMATCH: &str = "shader-replacement-interface-mismatch";
/// One of the two containers has no readable interface parts.
pub(in crate::pipeline) const INTERFACE_UNREADABLE: &str = "shader-replacement-interface-unreadable";
/// The embedded table does not decode.
pub(in crate::pipeline) const TABLE_MALFORMED: &str = "shader-replacement-table-malformed";
/// A listed stage reached a linked mesh/pixel re-emit, which has no
/// replacement form.
pub(in crate::pipeline) const LINKED_UNPORTED: &str = "shader-replacement-linked-stage-unported";
/// A sampler pin names an immediate sampler the translated stage does not have.
pub(in crate::pipeline) const SAMPLER_UNKNOWN: &str = "shader-replacement-sampler-unknown";
/// A sampler pin's slot already holds another description.
pub(in crate::pipeline) const SAMPLER_SLOT_TAKEN: &str = "shader-replacement-sampler-slot-taken";

/// One replacement: its stage, its DXIL, and the verdict of its interface
/// check (taken once, against the first translated stage of its key).
#[derive(Debug)]
pub(in crate::pipeline) struct Entry {
    pub(in crate::pipeline) stage: ShaderStage,
    pub(in crate::pipeline) dxil: Arc<[u8]>,
    /// Its form for a host with exact view starts (RADV), if it has one: the
    /// translated stage binds no view words there.
    pub(in crate::pipeline) exact: Option<Arc<[u8]>>,
    /// The sampler pins: (immediate slot, translated immediate sampler index).
    pub(in crate::pipeline) pins: Box<[(u16, u8)]>,
    verdict: OnceLock<std::result::Result<(), &'static str>>,
}

impl Entry {
    /// The DXIL for this host.
    fn form(&self) -> &Arc<[u8]> {
        self.exact.as_ref().filter(|_| super::translate::exact_view_starts()).unwrap_or(&self.dxil)
    }
}

/// The decoded table.
#[derive(Debug, Default)]
pub(in crate::pipeline) struct Table {
    entries: HashMap<[u8; 32], Entry>,
}

const MAGIC: [u8; 4] = *b"EHSR";
const VERSION: u32 = 3;

impl Table {
    /// Decodes a packed table (`build_replacements::pack`): sorted, unique
    /// keys, known stage bytes, whole entries, nothing after the last.
    pub(in crate::pipeline) fn decode(bytes: &[u8]) -> std::result::Result<Self, &'static str> {
        let mut at = 0usize;
        let mut take = |n: usize| {
            let part = bytes.get(at..at.checked_add(n)?)?;
            at += n;
            Some(part)
        };
        let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let header = (|| {
            let magic = take(4)?;
            let version = word(take(4)?);
            let count = word(take(4)?);
            (magic == MAGIC && version == VERSION).then_some(count)
        })();
        let count = header.ok_or(TABLE_MALFORMED)?;
        let mut entries = HashMap::with_capacity(count as usize);
        let mut last: Option<[u8; 32]> = None;
        for _ in 0..count {
            let key: [u8; 32] = take(32).ok_or(TABLE_MALFORMED)?.try_into().expect("32 bytes");
            let stage = stage_of(take(1).ok_or(TABLE_MALFORMED)?[0]).ok_or(TABLE_MALFORMED)?;
            let pin_count = take(1).ok_or(TABLE_MALFORMED)?[0];
            let mut pins = Vec::with_capacity(usize::from(pin_count));
            for _ in 0..pin_count {
                let pin = take(3).ok_or(TABLE_MALFORMED)?;
                pins.push((u16::from_le_bytes([pin[0], pin[1]]), pin[2]));
            }
            let len = word(take(4).ok_or(TABLE_MALFORMED)?) as usize;
            let dxil = take(len).ok_or(TABLE_MALFORMED)?;
            let len = word(take(4).ok_or(TABLE_MALFORMED)?) as usize;
            let exact = take(len).ok_or(TABLE_MALFORMED)?;
            let exact = (!exact.is_empty()).then(|| Arc::from(exact));
            if last.is_some_and(|prev| prev >= key) || dxil.is_empty() {
                return Err(TABLE_MALFORMED);
            }
            last = Some(key);
            let pins = pins.into_boxed_slice();
            entries.insert(key, Entry { stage, dxil: Arc::from(dxil), exact, pins, verdict: OnceLock::new() });
        }
        if at != bytes.len() {
            return Err(TABLE_MALFORMED);
        }
        Ok(Self { entries })
    }

    pub(in crate::pipeline) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(in crate::pipeline) fn listed(&self, key: &[u8; 32]) -> bool {
        self.entries.contains_key(key)
    }

    /// The source key of the entry whose stage-store key under this host's
    /// settings (`stage_key::host_key`) is `stage_key`. Computed from the entries
    /// (a handful), not looked up from the stage key: a stage key read back
    /// from disk (stage store, slot table) has no source recorded in this
    /// process, and it must still find its replacement.
    fn source_of_stage(&self, stage_key: &[u8; 32]) -> Option<[u8; 32]> {
        // A replacement draws the whole program: none for one with a screen
        // effect left out.
        let whole = |source: &[u8; 32]| !crate::pipeline::stage::stage_key::left_out(source).any();
        self.entries.keys().copied().filter(whole).find(|source| crate::pipeline::stage::stage_key::host_key(source) == *stage_key)
    }

    /// [`Self::resolve`] for the stage-store key `stage_key`: the entry of
    /// its source identity, the same under every host.
    pub(in crate::pipeline) fn resolve_stage(
        &self,
        stage_key: &[u8; 32],
        translated: HostStage,
    ) -> std::result::Result<HostStage, &'static str> {
        match self.source_of_stage(stage_key) {
            Some(source) => self.resolve(&source, translated),
            None => {
                count!(STAGE_TRANSLATED);
                Ok(translated)
            }
        }
    }


    /// The stage the create uses for `key`: `translated` when the key is not
    /// listed, the replacement when its interface matches, a named refusal
    /// otherwise.
    pub(in crate::pipeline) fn resolve(&self, key: &[u8; 32], translated: HostStage) -> std::result::Result<HostStage, &'static str> {
        let Some(entry) = self.entries.get(key) else {
            count!(STAGE_TRANSLATED);
            return Ok(translated);
        };
        let verdict = *entry.verdict.get_or_init(|| verify(key, entry, &translated));
        if let Err(shape) = verdict {
            count!(STAGE_REPLACEMENT_REFUSED);
            return Err(shape);
        }
        // The translated stage's immediate slots stay booked (process state
        // the descriptor sync writes either way); each pin is booked with the
        // description of the translated sampler it names, and listed with them.
        let mut samplers = translated.samplers.to_vec();
        for &(slot, n) in &entry.pins {
            let Some(source) = translated.samplers.get(usize::from(n)) else {
                count!(STAGE_REPLACEMENT_REFUSED);
                tracing::error!(key = %hex(key), slot, n, "pipeline: STRICT STOP shader-replacement-sampler-unknown");
                return Err(SAMPLER_UNKNOWN);
            };
            if !crate::descriptor::immediate::slots::claim(u32::from(slot), source.bits) {
                count!(STAGE_REPLACEMENT_REFUSED);
                tracing::error!(key = %hex(key), slot, n, "pipeline: STRICT STOP shader-replacement-sampler-slot-taken");
                return Err(SAMPLER_SLOT_TAKEN);
            }
            samplers.push(ImmediateSlot { slot: u32::from(slot), bits: source.bits });
        }
        count!(STAGE_REPLACED);
        Ok(HostStage { stage: entry.stage, dxil: Arc::clone(entry.form()), samplers: Arc::from(samplers) })
    }
}

/// The interface check of one entry against the translated stage of its key.
fn verify(key: &[u8; 32], entry: &Entry, translated: &HostStage) -> std::result::Result<(), &'static str> {
    let (Some(theirs), Some(ours)) = (Interface::of(&translated.dxil), Interface::of(entry.form())) else {
        refusal_report(INTERFACE_UNREADABLE, key, translated.stage, entry.stage, &[]);
        return Err(INTERFACE_UNREADABLE);
    };
    let mut rows = compare(&theirs, &ours);
    if translated.stage != entry.stage {
        let stage = Mismatch {
            field: "stage".into(),
            translated: format!("{:?}", translated.stage),
            replacement: format!("{:?}", entry.stage),
        };
        rows.insert(0, stage);
    }
    if rows.is_empty() {
        return Ok(());
    }
    refusal_report(INTERFACE_MISMATCH, key, translated.stage, entry.stage, &rows);
    Err(INTERFACE_MISMATCH)
}

/// Logs a refused replacement with every field the stop needs: the key, both
/// stages and each differing interface row. Once per key (the verdict is kept).
#[cold]
fn refusal_report(shape: &'static str, key: &[u8; 32], translated: ShaderStage, replacement: ShaderStage, rows: &[Mismatch]) {
    tracing::error!(
        seam = "pipeline/stage",
        shape,
        source_key = %hex(key),
        translated_stage = ?translated,
        replacement_stage = ?replacement,
        mismatches = rows.len(),
        "shader replacement refused: its interface is not the translated stage's"
    );
    for row in rows {
        tracing::error!(
            seam = "pipeline/stage",
            shape,
            source_key = %hex(key),
            field = %row.field,
            translated = %row.translated,
            replacement = %row.replacement,
            "shader replacement interface row"
        );
    }
}

fn hex(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// The stage store's stage byte (`stages::stage_byte`) of a table entry.
const fn stage_of(byte: u8) -> Option<ShaderStage> {
    Some(match byte {
        4 => ShaderStage::Geometry,
        5 => ShaderStage::Vertex,
        6 => ShaderStage::Pixel,
        7 => ShaderStage::Mesh,
        8 => ShaderStage::Compute,
        _ => return None,
    })
}

fn embedded() -> std::result::Result<&'static Table, &'static str> {
    static TABLE: OnceLock<std::result::Result<Table, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| Table::decode(EMBEDDED)).as_ref().map_err(|shape| *shape)
}

fn refused(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Pipeline, shape }
}

/// The embedded table's bytes: which stages are replaced, and with what.
pub(in crate::pipeline) fn table_bytes() -> &'static [u8] {
    EMBEDDED
}

/// Decodes the embedded table at boot; answers how many stages it replaces.
pub(in crate::pipeline) fn load() -> Result<usize> {
    let table = embedded().map_err(refused)?;
    if table.len() > 0 {
        tracing::info!(replacements = table.len(), "pipeline: native shader replacements loaded");
    }
    Ok(table.len())
}

/// [`Table::resolve_stage`] against the embedded table (`key` is the
/// stage-store key).
pub(in crate::pipeline) fn resolve(key: &[u8; 32], translated: HostStage) -> Result<HostStage> {
    embedded().and_then(|table| table.resolve_stage(key, translated)).map_err(refused)
}

/// Refuses the console program whose source identity is `source`
/// (`stage_key::source_key`, a `mesh_memo::StageId::Console`) by name when it is
/// listed: the caller is a path that re-emits the console program (the
/// linked mesh/pixel pair) and would drop the replacement.
pub(in crate::pipeline) fn refuse_listed(source: &[u8; 32]) -> Result<()> {
    let table = embedded().map_err(refused)?;
    if table.listed(source) { Err(refused(LINKED_UNPORTED)) } else { Ok(()) }
}
