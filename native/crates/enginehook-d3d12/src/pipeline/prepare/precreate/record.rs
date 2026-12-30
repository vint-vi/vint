//! The record side of the pre-create list: what a create sends and the
//! background thread that hands it to the pipeline logs (see [`super`], "Record").
//!
//! A create the list cannot rebuild is not recorded and is counted by its
//! reason (`pipeline/precreate-unrecorded`, the `UNRECORDED_*` names); the
//! measuring build logs each one with its kind and key, every build names
//! the first of each reason once. A create that compiled a pipeline whose
//! recipe the list already holds is counted `pipeline/precreate-listed-compiled`:
//! the walk skipped it (see the walk's `skipped_by`) or came too late for it, or
//! the driver did not keep what the walk made; the measuring build logs the
//! first ones and then the total each time it doubles.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};

use enginehook_core::pipelines::Form;
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_INPUT_ELEMENT_DESC,
    D3D12_SHADER_BYTECODE, ID3D12RootSignature,
};

use super::super::compiling::worth_a_line;
use crate::pipeline::make::driver_key::{self, DriverKey};
use crate::pipeline::make::book::Links;
use crate::pipeline::variant::variants;
use super::derive;
use super::list::{self, Compute, Element, Graphics, Id, List, MeshSource, Record, Root, StageKey};
use super::GraphicsKeys;

counters! {
    pub PRECREATE_UNRECORDED = "pipeline/precreate-unrecorded";
    pub PRECREATE_RECORDED = "pipeline/precreate-recorded";
    // A record with a stage key this process did not make from a source
    // identity (`stage_key::source_of`): not written.
    pub PRECREATE_UNSOURCED = "pipeline/precreate-unsourced";
    // A create compiled a pipeline whose recipe the list already held.
    pub PRECREATE_LISTED_COMPILED = "pipeline/precreate-listed-compiled";
}

/// A shader slot holds bytes with no stage-store key (host DXIL the plan
/// carried, a linked stage whose sampler slots were not stored), or a key
/// without bytes.
pub(in crate::pipeline) const UNRECORDED_STAGE: &str = "precreate-unrecorded-stage-unkeyed";
/// The root signature has no blob key ([`driver_key::root_key`] 0).
pub(in crate::pipeline) const UNRECORDED_ROOT: &str = "precreate-unrecorded-root-unkeyed";
/// The description carries a cached blob, a hull or domain stage, or stream
/// output: a shape the walk does not rebuild.
pub(in crate::pipeline) const UNRECORDED_SHAPE: &str = "precreate-unrecorded-shape";

enum Msg {
    /// A record with its id, and whether the create that sent it compiled the
    /// pipeline.
    Record(Record, Id, bool),
    /// A draw asked for the variant whose record has this id, in this form.
    Used(u128, Form),
    Flush(SyncSender<()>),
}

/// The list's background writer.
pub(in crate::pipeline) struct Recorder {
    tx: Sender<Msg>,
}

impl Recorder {
    /// Starts the list's thread. `seen`: what is listed already; `keep` takes
    /// each new record's bytes under the recipe they name, in the order they came;
    /// `used` the recipe of a variant a draw asked for.
    pub(in crate::pipeline) fn start(seen: Seen, keep: impl Fn(Id, Vec<u8>) + Send + 'static, used: impl Fn(u128, Form) + Send + 'static) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("enginehook-pso-list".into()).spawn(move || run_writer(&rx, seen, keep, used))?;
        Ok(Self { tx })
    }

    fn send(&self, record: Record, id: Id, compiled: bool) {
        // A closed writer only loses the record: the list is a cache.
        let _ = self.tx.send(Msg::Record(record, id, compiled));
    }

    /// A draw asked for the variant whose record has the id `id`.
    pub(in crate::pipeline) fn used(&self, id: u128, form: Form) {
        let _ = self.tx.send(Msg::Used(id, form));
    }

    /// Waits until every record sent before this call was given on.
    pub(in crate::pipeline) fn flush(&self) {
        let (ack, done) = mpsc::sync_channel(1);
        if self.tx.send(Msg::Flush(ack)).is_ok() {
            let _ = done.recv();
        }
    }
}

/// What the writer does with one record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Taken {
    /// A recipe the list lacks: appended.
    Write,
    /// Listed already, and quickly made: nothing to do.
    Listed,
    /// Listed already, yet the create compiled it.
    ListedCompiled,
}

/// What is listed: the id of each record on this host, and its key in the log,
/// which outlives a change of the host's stage keys. `None`: seen, not written.
pub(in crate::pipeline) type Seen = HashMap<Id, Option<u128>, foldhash::fast::RandomState>;

/// The writer's decision for the recipe `id` against the recipes `seen`. A new one
/// has no key until it is written.
pub(in crate::pipeline) fn take(seen: &mut Seen, id: Id, compiled: bool) -> Taken {
    use std::collections::hash_map::Entry;
    match (seen.entry(id), compiled) {
        (Entry::Vacant(new), _) => {
            new.insert(None);
            Taken::Write
        }
        (Entry::Occupied(_), false) => Taken::Listed,
        (Entry::Occupied(_), true) => Taken::ListedCompiled,
    }
}

fn kind(record: &Record) -> (&'static str, u128) {
    match record {
        Record::Graphics(g) => (if g.bounds { "bounds" } else { "graphics" }, g.name),
        Record::Compute(c) => ("compute", c.name),
        Record::Mesh(m) => ("mesh", m.name),
        Record::Root(r) => ("root", r.key),
    }
}

/// The ids `list` holds. A root signature is written in this build's form too, so
/// that a record on it finds it whoever reads the list.
pub(super) fn seen(list: &List) -> Seen {
    let pipelines = list.ids.iter().zip(&list.keys).filter(|(id, _)| matches!(id, Id::Pso(_))).map(|(id, key)| (*id, Some(*key)));
    pipelines.chain(list.recorded_roots.iter().map(|key| (Id::Root(*key), Some(*key)))).collect()
}

fn run_writer(rx: &Receiver<Msg>, mut seen: Seen, keep: impl Fn(Id, Vec<u8>), used: impl Fn(u128, Form)) {
    let mut listed_compiled = 0;
    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Record(record, id, compiled) => {
                match take(&mut seen, id, compiled) {
                    Taken::Write => {
                        // The file keeps each stage key's source identity.
                        match list::rekey(&record, crate::pipeline::stage::stage_key::source_of) {
                            Some(sourced) => {
                                count!(PRECREATE_RECORDED);
                                let recipe = sourced.id();
                                seen.insert(id, Some(recipe.key()));
                                keep(recipe, list::encode(&sourced));
                            }
                            None => {
                                count!(PRECREATE_UNSOURCED);
                                enginehook_telemetry::once! {
                                    tracing::warn!(
                                        refusal = "precreate-key-unsourced",
                                        "pipeline: a create's stage key has no source identity in this process; not listed"
                                    );
                                }
                            }
                        }
                    }
                    Taken::Listed => {}
                    Taken::ListedCompiled => {
                        count!(PRECREATE_LISTED_COMPILED);
                        listed_compiled += 1;
                        if cfg!(feature = "telemetry") && worth_a_line(listed_compiled) {
                            let (kind, name) = kind(&record);
                            tracing::info!(
                                total = listed_compiled,
                                kind,
                                key = format_args!("{name:032x}"),
                                "pipeline: a listed recipe was compiled at a title create (the walk skipped it, or the driver did not keep it)"
                            );
                        }
                    }
                }
            }
            Msg::Used(id, form) => {
                if let Some(Some(recipe)) = seen.get(&Id::Pso(id)) {
                    used(*recipe, form);
                }
            }
            Msg::Flush(ack) => {
                let _ = ack.send(());
            }
        }
    }
}

pub(in crate::pipeline) static RECORDER: OnceLock<Recorder> = OnceLock::new();

/// Counts and names a create the list cannot rebuild (`why`, an
/// `UNRECORDED_*` name). A cold path: a few creates per run.
#[cold]
fn unrecorded(why: &'static str, kind: &'static str, key: &DriverKey) {
    count!(PRECREATE_UNRECORDED);
    if cfg!(feature = "telemetry") {
        tracing::info!(reason = why, kind, key = %key, "pipeline: create not listed for pre-create");
    } else {
        enginehook_telemetry::once! {
            tracing::warn!(reason = why, kind, key = %key, "pipeline: a create is not listed for pre-create (first of the run)");
        }
    }
}

// ---- graphics --------------------------------------------------------------

/// The record of a successful graphics create of the content `key`, or the
/// `UNRECORDED_*` reason it cannot be created again from the stage store.
pub(in crate::pipeline) fn graphics_record(
    key: &DriverKey,
    desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    keys: &GraphicsKeys,
) -> Result<Graphics, &'static str> {
    let root = (*desc.pRootSignature).as_ref().map_or(0, driver_key::root_key);
    graphics_fields(key.0, root, desc, keys)
}

/// [`graphics_record`] for the root signature whose blob key is `root` (the
/// description's root pointer is not read).
pub(in crate::pipeline) fn graphics_fields(
    name: u128,
    root: u128,
    desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    keys: &GraphicsKeys,
) -> Result<Graphics, &'static str> {
    let filled = |code: &D3D12_SHADER_BYTECODE| !code.pShaderBytecode.is_null() && code.BytecodeLength != 0;
    let slot = |code: &D3D12_SHADER_BYTECODE, key: Option<StageKey>| filled(code) == key.is_some();
    let gs_ok = if keys.rect_list { keys.gs.is_none() && filled(&desc.GS) } else { slot(&desc.GS, keys.gs) };
    let ps_ok = if keys.depth_pixel { keys.masked && keys.ps.is_none() && filled(&desc.PS) } else { slot(&desc.PS, keys.ps) };
    if root == 0 {
        return Err(UNRECORDED_ROOT);
    }
    if !(slot(&desc.VS, keys.vs) && ps_ok && gs_ok) {
        return Err(UNRECORDED_STAGE);
    }
    if filled(&desc.DS)
        || filled(&desc.HS)
        || desc.StreamOutput.NumEntries != 0
        || desc.StreamOutput.NumStrides != 0
        || desc.CachedPSO.CachedBlobSizeInBytes != 0
    {
        return Err(UNRECORDED_SHAPE);
    }
    let il = &desc.InputLayout;
    let elements: &[D3D12_INPUT_ELEMENT_DESC] = if il.pInputElementDescs.is_null() || il.NumElements == 0 {
        &[]
    } else {
        // SAFETY: the description's arrays live for the create this runs in.
        unsafe { std::slice::from_raw_parts(il.pInputElementDescs, il.NumElements as usize) }
    };
    let input_layout = elements
        .iter()
        .map(|e| {
            // SAFETY: a semantic name in a host description is a
            // NUL-terminated string that lives for the create.
            let name = if e.SemanticName.is_null() { Vec::new() } else { unsafe { e.SemanticName.as_bytes() }.to_vec() };
            Element {
                name,
                semantic_index: e.SemanticIndex,
                format: e.Format,
                input_slot: e.InputSlot,
                aligned_byte_offset: e.AlignedByteOffset,
                input_slot_class: e.InputSlotClass,
                instance_data_step_rate: e.InstanceDataStepRate,
            }
        })
        .collect();
    Ok(Graphics {
        name,
        root,
        vs: keys.vs,
        ps: keys.ps,
        gs: keys.gs,
        rect_list: keys.rect_list,
        masked: keys.masked,
        mask_early: keys.mask_early,
        bounds: keys.bounds,
        blend: desc.BlendState,
        sample_mask: desc.SampleMask,
        rasterizer: desc.RasterizerState,
        depth: desc.DepthStencilState,
        input_layout,
        strip_cut: desc.IBStripCutValue,
        topology: desc.PrimitiveTopologyType,
        num_render_targets: desc.NumRenderTargets,
        rtv_formats: desc.RTVFormats,
        dsv_format: desc.DSVFormat,
        sample_desc: desc.SampleDesc,
        node_mask: desc.NodeMask,
        flags: desc.Flags,
    })
}

// ---- compute ---------------------------------------------------------------

/// The record of a successful compute create, or the `UNRECORDED_*` reason.
pub(in crate::pipeline) fn compute_record(
    key: &DriverKey,
    desc: &D3D12_COMPUTE_PIPELINE_STATE_DESC,
    cs: Option<StageKey>,
) -> Result<Compute, &'static str> {
    let root = (*desc.pRootSignature).as_ref().map_or(0, driver_key::root_key);
    if root == 0 {
        return Err(UNRECORDED_ROOT);
    }
    if desc.CachedPSO.CachedBlobSizeInBytes != 0 {
        return Err(UNRECORDED_SHAPE);
    }
    let cs = cs.ok_or(UNRECORDED_STAGE)?;
    Ok(Compute { name: key.0, root, cs, node_mask: desc.NodeMask, flags: desc.Flags })
}

// ---- mesh ------------------------------------------------------------------

/// The pixel stage of a mesh create, as the list names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum MeshPixel {
    /// No pixel stage.
    None,
    /// A pixel stage the store keeps (its key is the second key).
    Keyed,
    /// The host masked depth pixel of a depth-only pass's variant
    /// (`masked::is_mesh_depth_pixel`): no key, named by the source's
    /// masked form with no pixel container ([`super::derive::depth_pixel`]).
    Depth,
}

/// The record of a successful mesh create, or the `UNRECORDED_*` reason: a
/// final stage without a stage-store key (host DXIL the plan carried, an
/// emit whose slots were not kept), or a root without a key.
pub(in crate::pipeline) fn mesh_record(
    key: &DriverKey,
    root: &ID3D12RootSignature,
    keys: [Option<StageKey>; 2],
    pixel: MeshPixel,
    state: &crate::pipeline::make::mesh_stream::MeshState,
    source: Option<MeshSource>,
) -> Result<list::Mesh, &'static str> {
    mesh_fields(key.0, driver_key::root_key(root), keys, pixel, state, source)
}

/// [`mesh_record`] for the root signature whose blob key is `root`.
pub(in crate::pipeline) fn mesh_fields(
    name: u128,
    root: u128,
    [ms, ps]: [Option<StageKey>; 2],
    pixel: MeshPixel,
    state: &crate::pipeline::make::mesh_stream::MeshState,
    source: Option<MeshSource>,
) -> Result<list::Mesh, &'static str> {
    if root == 0 {
        return Err(UNRECORDED_ROOT);
    }
    let keyed = match pixel {
        MeshPixel::None => ps.is_none(),
        MeshPixel::Keyed => ps.is_some(),
        // Rebuilt from the masked source alone: a source the walk can read
        // it from, and no key beside it.
        MeshPixel::Depth => ps.is_none() && source.is_some_and(|s| s.pixel.is_none() && s.form[1]),
    };
    if !keyed {
        return Err(UNRECORDED_STAGE);
    }
    let ms = ms.ok_or(UNRECORDED_STAGE)?;
    Ok(list::Mesh { name, root, ms, ps, state: *state, source })
}

// ---- what a create sends ---------------------------------------------------

/// What one create lists: its record, sent once the pipeline exists, and the
/// records of the variants made of it.
#[derive(Default)]
pub(in crate::pipeline) struct Listing {
    record: Option<(Record, Id)>,
    pub(in crate::pipeline) links: Links,
}

impl Listing {
    /// Before the list is opened nothing is listed.
    fn of(key: &DriverKey, kind: &'static str, record: impl FnOnce() -> Result<Record, &'static str>, variants: impl FnOnce(&Record, &mut Links)) -> Self {
        if RECORDER.get().is_none() {
            return Self::default();
        }
        match record() {
            Ok(record) => {
                let id = record.id();
                let mut links = Links::default();
                if let Id::Pso(own) = id {
                    links.set(Form::Base, own);
                }
                variants(&record, &mut links);
                Self { record: Some((record, id)), links }
            }
            Err(why) => {
                unrecorded(why, kind, key);
                Self::default()
            }
        }
    }

    /// A graphics create of the content `key`. `keys` is `None` when a stage has
    /// no stage-store key; `masked_pixel` answers the pixel stage of the masked
    /// variant's record (`masked::listed_pixel`).
    pub(in crate::pipeline) fn graphics(
        key: &DriverKey,
        desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
        keys: Option<&GraphicsKeys>,
        masked_pixel: impl FnOnce() -> Option<Option<StageKey>>,
    ) -> Self {
        let kind = if keys.is_some_and(|k| k.bounds) { "bounds" } else { "graphics" };
        let record = || Ok(Record::Graphics(Box::new(graphics_record(key, desc, keys.ok_or(UNRECORDED_STAGE)?)?)));
        Self::of(key, kind, record, |record, links| {
            if let Record::Graphics(g) = record
                && derive::graphics_base(g)
                && let Some(ps) = masked_pixel()
                && let Id::Pso(id) = Record::Graphics(Box::new(derive::masked_graphics(g, ps))).id()
            {
                links.set(Form::Masked, id);
            }
        })
    }

    /// A compute create.
    pub(in crate::pipeline) fn compute(key: &DriverKey, desc: &D3D12_COMPUTE_PIPELINE_STATE_DESC, cs: Option<StageKey>) -> Self {
        Self::of(key, "compute", || compute_record(key, desc, cs).map(Record::Compute), |_, _| ())
    }

    /// A mesh create. The stages of its variants are known only once they are
    /// built: their records are found in the list by all the rest
    /// ([`variants::linked`]).
    pub(in crate::pipeline) fn mesh(
        key: &DriverKey,
        root: &ID3D12RootSignature,
        keys: [Option<StageKey>; 2],
        pixel: MeshPixel,
        state: &crate::pipeline::make::mesh_stream::MeshState,
        source: impl FnOnce() -> Option<MeshSource>,
    ) -> Self {
        let record = || mesh_record(key, root, keys, pixel, state, source()).map(|mesh| Record::Mesh(Box::new(mesh)));
        Self::of(key, "mesh", record, |record, links| {
            let Record::Mesh(m) = record else { return };
            let [limited, limited_masked] = derive::limited_sources(m);
            for (form, source) in [(Form::Masked, derive::mesh_base(m)), (Form::Limited, limited), (Form::LimitedMasked, limited_masked)] {
                if let Some(id) = source.and_then(|source| variants::linked(m, source)) {
                    links.set(form, id);
                }
            }
        })
    }

    /// The pipeline exists: its record goes to the list. `compiled`: this
    /// create had the driver compile it. Answers the links.
    pub(in crate::pipeline) fn send(self, compiled: bool) -> Links {
        if let Some((record, id)) = self.record
            && let Some(recorder) = RECORDER.get()
        {
            recorder.send(record, id, compiled);
        }
        self.links
    }
}

/// Lists a record the pre-create derived from a listed base
/// ([`super::derive`]) and the walk made (no-op before the install). Not a
/// title create: never counted as a compile of a listed recipe.
pub(in crate::pipeline) fn record_derived(record: Record) {
    if let Some(recorder) = RECORDER.get() {
        let id = record.id();
        recorder.send(record, id, false);
    }
}

/// Records a root signature's blob (no-op before the install).
pub(in crate::pipeline) fn record_root(key: u128, node_mask: u32, blob: &[u8]) {
    if let Some(recorder) = RECORDER.get() {
        let record = Record::Root(Root { key, node_mask, blob: blob.to_vec() });
        let id = record.id();
        recorder.send(record, id, false);
    }
}

/// Sends `record` to `recorder` (tests: a recorder of their own).
#[cfg(test)]
pub(in crate::pipeline) fn send_to(recorder: &Recorder, record: Record, compiled: bool) {
    let id = record.id();
    recorder.send(record, id, compiled);
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
