//! The interface contract a native shader replacement must keep: what the
//! rest of the pipeline was built against when the translator answered the
//! stage, read from each DXIL container's own parts.
//!
//! - **Stage**: the DXIL program kind and the PSV0 stage byte.
//! - **Bindings** (PSV0 resource table): every register the replacement binds
//!   (class, space, register) is one the translated stage binds. The title's
//!   derived root signature declares the translated set, so a subset binds
//!   inside it; `dxc` drops an unread resource, so equality would refuse a
//!   replacement for reading less. Of a table whose views the translated stage
//!   finds by register (`t/u/b<entry>`, the table's own space), the
//!   replacement may take the start instead (`b<table>`): the derivation gives
//!   every title table that word, and beside it the views.
//! - **Heap indexing** (SFI0): the replacement indexes a descriptor heap
//!   directly only where the translated stage does, or finds a view of a table
//!   by register, which is the same view (every derived signature allows the
//!   view heap).
//! - **Signatures** (ISG1, OSG1, PSG1): equal element sets (semantic name
//!   case-insensitive, index, system value, component type, register, mask,
//!   stream, min precision). The used/written mask is not part of the
//!   contract. The other stages of the pipeline and the input layout link
//!   against these rows.
//! - **Stage facts** (PSV0 runtime info): vertex position output, pixel depth
//!   output and sample frequency, geometry primitive/topology/stream/max
//!   vertices, compute and mesh thread group, mesh payload, output limits and
//!   topology.
//!
//! Not part of the contract: wave size, group-shared size, the shader model,
//! optimisation. Any difference in the rows above is one [`Mismatch`]; the
//! caller refuses the replacement by name with all of them.

use super::super::make::root_layout::{Binding, Class, stage_bindings};
use enginehook_decompiler::engine::layout::TABLE_SPACE;
use super::super::make::table_cbv_param::table_cbv_space;
use crate::dxbc::{Container, FourCC};

/// One interface row that differs: its name and both sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Mismatch {
    pub(in crate::pipeline) field: String,
    pub(in crate::pipeline) translated: String,
    pub(in crate::pipeline) replacement: String,
}

/// One signature element (DXBC `ISG1`/`OSG1`/`PSG1` row).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::pipeline) struct SigRow {
    pub(in crate::pipeline) register: u32,
    pub(in crate::pipeline) mask: u8,
    pub(in crate::pipeline) name: String,
    pub(in crate::pipeline) index: u32,
    pub(in crate::pipeline) system_value: u32,
    pub(in crate::pipeline) component: u32,
    pub(in crate::pipeline) stream: u32,
    pub(in crate::pipeline) min_precision: u32,
}

/// The interface of one DXIL container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Interface {
    pub(in crate::pipeline) kind: u32,
    pub(in crate::pipeline) facts: Vec<(&'static str, u32)>,
    pub(in crate::pipeline) bindings: Vec<Binding>,
    pub(in crate::pipeline) heap_flags: u64,
    pub(in crate::pipeline) signatures: [Vec<SigRow>; 3],
}

/// SFI0 direct indexing of the view heap (`root_layout`'s).
const SFI_VIEW_HEAP: u64 = 0x200_0000;
/// SFI0 direct heap indexing bits: the view heap's and the sampler heap's.
const SFI_HEAPS: u64 = SFI_VIEW_HEAP | 0x400_0000;
const SIGNATURES: [(FourCC, &str); 3] =
    [(FourCC::ISG1, "input-signature"), (FourCC::OSG1, "output-signature"), (FourCC::PSG1, "primitive-signature")];

/// DXIL program kinds (`DXIL::ShaderKind`).
const PIXEL: u32 = 0;
const VERTEX: u32 = 1;
const GEOMETRY: u32 = 2;
const COMPUTE: u32 = 5;
const MESH: u32 = 13;

impl Interface {
    /// Reads the interface of `dxil`; `None` when a required part is missing
    /// or short (the caller names it `shader-replacement-interface-unreadable`).
    pub(in crate::pipeline) fn of(dxil: &[u8]) -> Option<Self> {
        let parsed = Container::parse(dxil)?;
        let program = parsed.part(FourCC::DXIL)?.data;
        let kind = u32::from_le_bytes(program.get(..4)?.try_into().ok()?) >> 16;
        let psv = parsed.part(FourCC::PSV0)?.data;
        let size = u32::from_le_bytes(psv.get(..4)?.try_into().ok()?) as usize;
        if size < 48 {
            return None;
        }
        let info = psv.get(4..4 + size)?;
        let (mut bindings, flags) = stage_bindings(dxil)?;
        bindings.dedup();
        let mut signatures: [Vec<SigRow>; 3] = Default::default();
        for (rows, (fourcc, _)) in signatures.iter_mut().zip(SIGNATURES) {
            if let Some(part) = parsed.part(fourcc) {
                *rows = signature(part.data)?;
            }
        }
        Some(Self { kind, facts: facts(kind, info), bindings, heap_flags: flags & SFI_HEAPS, signatures })
    }
}

/// The PSV0 runtime-info facts of a program kind (`PSVRuntimeInfo0..2`).
fn facts(kind: u32, info: &[u8]) -> Vec<(&'static str, u32)> {
    let b = |at: usize| u32::from(info[at]);
    let h = |at: usize| u32::from(u16::from_le_bytes([info[at], info[at + 1]]));
    let w = |at: usize| u32::from_le_bytes([info[at], info[at + 1], info[at + 2], info[at + 3]]);
    let mut out = vec![("psv-stage", b(24))];
    let threads = [("threads-x", w(36)), ("threads-y", w(40)), ("threads-z", w(44))];
    match kind {
        VERTEX => out.push(("vs-output-position", b(0))),
        PIXEL => out.extend([("ps-depth-output", b(0)), ("ps-sample-frequency", b(1))]),
        GEOMETRY => out.extend([
            ("gs-input-primitive", w(0)),
            ("gs-output-topology", w(4)),
            ("gs-stream-mask", w(8)),
            ("gs-output-position", b(12)),
            ("gs-max-vertices", h(26)),
        ]),
        COMPUTE => out.extend(threads),
        MESH => {
            out.extend(threads);
            out.extend([
                ("ms-payload-bytes", w(8)),
                ("ms-max-vertices", h(12)),
                ("ms-max-primitives", h(14)),
                ("ms-topology", b(27)),
            ]);
        }
        _ => {}
    }
    out
}

/// The rows of one signature part, sorted (`[count][offset]`, then 32-byte
/// elements; names are offsets into the part).
fn signature(part: &[u8]) -> Option<Vec<SigRow>> {
    let word = |at: usize| part.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")));
    let count = word(0)? as usize;
    let first = word(4)? as usize;
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let at = first.checked_add(i.checked_mul(32)?)?;
        let name_at = word(at + 4)? as usize;
        let name = part.get(name_at..)?;
        let name = &name[..name.iter().position(|&c| c == 0)?];
        rows.push(SigRow {
            stream: word(at)?,
            name: String::from_utf8_lossy(name).to_ascii_uppercase(),
            index: word(at + 8)?,
            system_value: word(at + 12)?,
            component: word(at + 16)?,
            register: word(at + 20)?,
            mask: *part.get(at + 24)?,
            min_precision: word(at + 28)?,
        });
    }
    rows.sort();
    Some(rows)
}

/// Whether `stage` finds a view of the title's table `table` by its register.
fn reads_table(stage: &Interface, table: u32) -> bool {
    u8::try_from(table).is_ok_and(|table| stage.bindings.iter().any(|b| b.space == table_cbv_space(table)))
}

/// Whether the title's derived root signature declares `binding` because the
/// `translated` stage binds what it does.
fn declared(translated: &Interface, binding: &Binding) -> bool {
    translated.bindings.contains(binding)
        || (binding.class == Class::Cbv && binding.space == TABLE_SPACE && reads_table(translated, binding.register))
}

/// Every row in which `replacement` breaks the contract `translated` set.
pub(in crate::pipeline) fn compare(translated: &Interface, replacement: &Interface) -> Vec<Mismatch> {
    let mut out = Vec::new();
    let mut push = |field: &str, t: String, r: String| out.push(Mismatch { field: field.into(), translated: t, replacement: r });
    if translated.kind != replacement.kind {
        push("program-kind", translated.kind.to_string(), replacement.kind.to_string());
    }
    if translated.facts != replacement.facts {
        for (name, value) in &translated.facts {
            let theirs = replacement.facts.iter().find(|(n, _)| n == name).map(|(_, v)| *v);
            if theirs != Some(*value) {
                push(name, value.to_string(), theirs.map_or("-".into(), |v| v.to_string()));
            }
        }
    }
    for binding in replacement.bindings.iter().filter(|b| !declared(translated, b)) {
        push("binding", "-".into(), format!("{:?} space {} register {}", binding.class, binding.space, binding.register));
    }
    let by_register = (0..=u32::from(u8::MAX)).any(|table| reads_table(translated, table));
    let allowed = translated.heap_flags | if by_register { SFI_VIEW_HEAP } else { 0 };
    let extra_heaps = replacement.heap_flags & !allowed;
    if extra_heaps != 0 {
        push("heap-indexing", format!("{:#x}", translated.heap_flags), format!("{:#x}", replacement.heap_flags));
    }
    for ((name, t), r) in SIGNATURES.iter().map(|(_, n)| *n).zip(&translated.signatures).zip(&replacement.signatures) {
        for row in t.iter().filter(|row| !r.contains(row)) {
            push(name, format!("{row:?}"), "-".into());
        }
        for row in r.iter().filter(|row| !t.contains(row)) {
            push(name, "-".into(), format!("{row:?}"));
        }
    }
    out
}
