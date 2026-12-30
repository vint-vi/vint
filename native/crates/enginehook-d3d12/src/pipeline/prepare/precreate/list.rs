//! The pre-create list: what one successful PSO create needs to be created
//! again without the title.
//!
//! The records live in `recipes.log` of the pipeline store ([`super::stored`]),
//! each as `[kind u8][fields LE]`. One that does not decode is a newer program's:
//! it is counted ([`List::unread`]) and stays. So a new kind or flag bit needs no
//! new version.
//!
//! # The file of earlier versions
//!
//! `pso-list/precreate.list`, read once, for the import:
//!
//! ```text
//! header: "EHPSOL04" [len u16][identity utf-8]
//! record: [len u32][xxh3-64 of payload u64][payload]
//! ```
//!
//! A record whose length or checksum does not hold is stepped over
//! ([`enginehook_cache::records`]). A file of another version or identity is
//! not read (`precreate-list-format`).
//!
//! # Records
//!
//! - **Graphics**: the name, the root signature's blob key, the
//!   stage-store key of each shader slot, the rect-list flag (the geometry
//!   slot is the host stage built from the vertex and pixel stages), the
//!   partial-mask flag (the pixel key is the masked form; one more flag when it
//!   keeps its early test, only beside a state that writes neither depth nor
//!   stencil), and every other
//!   field of `D3D12_GRAPHICS_PIPELINE_STATE_DESC`.
//!   A depth-bounds create (the stream form of the same description,
//!   [`crate::pipeline::make::bounds`]) sets the bounds flag: its name is the bounded
//!   one.
//! - **Compute**: the name, the root key, the compute stage key, node mask and
//!   flags.
//! - **Mesh**: the name, the root key, the stage-store key of the final mesh
//!   stage and of the pixel stage (the linked forms when the mesh links),
//!   every field of the mesh stream ([`crate::pipeline::make::mesh_stream::MeshState`]),
//!   and the console sources the final stages were built from
//!   ([`MeshSource`]: each container's default-form translation key and the
//!   pixel form), when both are console containers. The boot precompile
//!   builds the final stages again from those sources after a translator
//!   change ([`super::super::precompile`]): the linked forms and the
//!   masked / forced-`Z_ORDER` pixel forms are not default-form
//!   translations, so without the sources the walk could not rebuild the
//!   pipeline and the title compiled it in play.
//!
//! Every stage key is kept as its source identity (`stage_key::source_key`, or a
//! link key derived only from source keys), without the host settings; the reader
//! adds the current host's (`stage_key::host_key`, [`host`]), so a change of
//! adapter or of AGS keeps the list.
//!
//! - **Root**: one root signature blob under its key, with its node mask. It is
//!   the recording flavour's; [`host`] answers this build's
//!   ([`super::flavour`]), so one list serves every flavour.

use std::collections::HashSet;
use std::path::Path;

use enginehook_cache::records;
use enginehook_core::pipelines::Form;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND, D3D12_BLEND_DESC, D3D12_BLEND_OP, D3D12_COMPARISON_FUNC,
    D3D12_CONSERVATIVE_RASTERIZATION_MODE, D3D12_CULL_MODE, D3D12_DEPTH_STENCIL_DESC,
    D3D12_DEPTH_STENCILOP_DESC, D3D12_DEPTH_WRITE_MASK, D3D12_FILL_MODE,
    D3D12_INDEX_BUFFER_STRIP_CUT_VALUE, D3D12_INPUT_CLASSIFICATION, D3D12_LOGIC_OP,
    D3D12_PIPELINE_STATE_FLAGS, D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D12_RASTERIZER_DESC,
    D3D12_STENCIL_OP,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::BOOL;

use crate::pipeline::PixelForm;
use crate::pipeline::make::mesh_stream::MeshState;

/// A stage-store key (`stage_key::stage_key`).
pub(in crate::pipeline) type StageKey = [u8; 32];

/// File magic and format version.
const MAGIC: &[u8; 8] = b"EHPSOL04";
/// The name of an earlier version's file.
pub(in crate::pipeline) const FILE: &str = "precreate.list";

const KIND_GRAPHICS: u8 = 1;
const KIND_COMPUTE: u8 = 2;
const KIND_ROOT: u8 = 3;
const KIND_MESH: u8 = 4;

/// Graphics flag bits: rect list, masked pixel, depth bounds, early masked pixel.
const BIT_RECT_LIST: u8 = 1;
const BIT_MASKED: u8 = 2;
const BIT_BOUNDS: u8 = 4;
const BIT_MASK_EARLY: u8 = 8;

/// One input element, owned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Element {
    /// The semantic name without its NUL.
    pub(in crate::pipeline) name: Vec<u8>,
    pub(in crate::pipeline) semantic_index: u32,
    pub(in crate::pipeline) format: DXGI_FORMAT,
    pub(in crate::pipeline) input_slot: u32,
    pub(in crate::pipeline) aligned_byte_offset: u32,
    pub(in crate::pipeline) input_slot_class: D3D12_INPUT_CLASSIFICATION,
    pub(in crate::pipeline) instance_data_step_rate: u32,
}

/// A graphics create: the description minus bytecode and root pointer.
#[derive(Clone, Debug)]
pub(in crate::pipeline) struct Graphics {
    pub(in crate::pipeline) name: u128,
    pub(in crate::pipeline) root: u128,
    pub(in crate::pipeline) vs: Option<StageKey>,
    pub(in crate::pipeline) ps: Option<StageKey>,
    /// A stored geometry stage; `None` with `rect_list` set means the host
    /// rect-list stage, built again from the vertex and pixel DXIL.
    pub(in crate::pipeline) gs: Option<StageKey>,
    pub(in crate::pipeline) rect_list: bool,
    /// The partial-mask (masked) variant: `ps` is the masked pixel form.
    pub(in crate::pipeline) masked: bool,
    /// Its pixel keeps the program's early test (`PixelForm::mask_early`).
    pub(in crate::pipeline) mask_early: bool,
    /// Created as a stream with the depth-bounds test enabled; `name` is
    /// the bounded name.
    pub(in crate::pipeline) bounds: bool,
    pub(in crate::pipeline) blend: D3D12_BLEND_DESC,
    pub(in crate::pipeline) sample_mask: u32,
    pub(in crate::pipeline) rasterizer: D3D12_RASTERIZER_DESC,
    pub(in crate::pipeline) depth: D3D12_DEPTH_STENCIL_DESC,
    pub(in crate::pipeline) input_layout: Vec<Element>,
    pub(in crate::pipeline) strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    pub(in crate::pipeline) topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    pub(in crate::pipeline) num_render_targets: u32,
    pub(in crate::pipeline) rtv_formats: [DXGI_FORMAT; 8],
    pub(in crate::pipeline) dsv_format: DXGI_FORMAT,
    pub(in crate::pipeline) sample_desc: DXGI_SAMPLE_DESC,
    pub(in crate::pipeline) node_mask: u32,
    pub(in crate::pipeline) flags: D3D12_PIPELINE_STATE_FLAGS,
}

/// A compute create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Compute {
    pub(in crate::pipeline) name: u128,
    pub(in crate::pipeline) root: u128,
    pub(in crate::pipeline) cs: StageKey,
    pub(in crate::pipeline) node_mask: u32,
    pub(in crate::pipeline) flags: D3D12_PIPELINE_STATE_FLAGS,
}

/// A mesh stream create.
#[derive(Clone, Debug)]
pub(in crate::pipeline) struct Mesh {
    pub(in crate::pipeline) name: u128,
    pub(in crate::pipeline) root: u128,
    /// The final mesh stage (linked when the program links).
    pub(in crate::pipeline) ms: StageKey,
    /// The final pixel stage, when the stream names one.
    pub(in crate::pipeline) ps: Option<StageKey>,
    pub(in crate::pipeline) state: MeshState,
    /// The console sources of the final stages; `None` when a stage was
    /// host DXIL the plan carried (nothing to build again).
    pub(in crate::pipeline) source: Option<MeshSource>,
}

/// The console sources of one mesh create: what the boot precompile needs
/// to build its final stages again ([`crate::pipeline::stage::translate`]'s mesh
/// stage build).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::pipeline) struct MeshSource {
    /// The console mesh container's default-form translation key.
    pub(in crate::pipeline) mesh: StageKey,
    /// The console pixel container's default-form translation key (the
    /// key the precompile finds it under), when the create has a pixel stage.
    pub(in crate::pipeline) pixel: Option<StageKey>,
    /// The pixel form: force `Z_ORDER`, quad mask.
    pub(in crate::pipeline) form: [bool; 2],
    /// The masked pixel keeps its early test (`PixelForm::mask_early`).
    pub(in crate::pipeline) mask_early: bool,
    /// The mesh stage in its limited form ([`crate::pipeline::variant::limited`]).
    pub(in crate::pipeline) limit: bool,
}

impl MeshSource {
    /// The pixel form its stages are built in.
    pub(in crate::pipeline) fn pixel_form(&self) -> PixelForm {
        PixelForm { force_z_order: self.form[0], quad_mask: self.form[1], mask_early: self.mask_early, mesh_limit: self.limit, mask_row: None }
    }
}

/// Whether `record` is a masked variant an older build listed with the late
/// program where this build's keeps the early test
/// ([`crate::pipeline::variant::masked::mask_early`]): no create asks for it any more, and
/// its base derives the right one. Such a record stays in the file for the
/// older build.
pub(in crate::pipeline) fn superseded(record: &Record) -> bool {
    use crate::pipeline::variant::masked::mask_early;
    match record {
        Record::Graphics(g) => g.masked && !g.mask_early && mask_early(g.ps.is_some(), &g.depth),
        Record::Mesh(m) => m.source.is_some_and(|s| s.form[1] && !s.mask_early && mask_early(s.pixel.is_some(), &m.state.depth)),
        Record::Compute(_) | Record::Root(_) => false,
    }
}

/// Mesh source flag bits: present, force `Z_ORDER`, quad mask, limited mesh,
/// early masked pixel.
const SOURCE_PRESENT: u8 = 1;
const SOURCE_FORCE_Z: u8 = 2;
const SOURCE_QUAD_MASK: u8 = 4;
const SOURCE_MESH_LIMIT: u8 = 8;
const SOURCE_MASK_EARLY: u8 = 16;

/// A root signature blob under its key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Root {
    pub(in crate::pipeline) key: u128,
    pub(in crate::pipeline) node_mask: u32,
    pub(in crate::pipeline) blob: Vec<u8>,
}

/// One list record.
#[derive(Clone, Debug)]
pub(in crate::pipeline) enum Record {
    Graphics(Box<Graphics>),
    Compute(Compute),
    Root(Root),
    Mesh(Box<Mesh>),
}

/// What dedup keys a record: the PSO recipe, or the root key (separate
/// spaces).
///
/// A PSO record's recipe is the hash of everything it records but the name
/// (kind, root key, stage keys, description): equal recipes rebuild equal
/// descriptions under one translator, and the name changes with the
/// translator while the recipe does not, so a list kept across translator
/// builds holds each pipeline once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::pipeline) enum Id {
    Pso(u128),
    Root(u128),
}

impl Id {
    pub(in crate::pipeline) fn key(self) -> u128 {
        match self {
            Id::Pso(key) | Id::Root(key) => key,
        }
    }
}

/// The bytes of a PSO record's name in its payload (after the kind byte).
const NAME_BYTES: std::ops::Range<usize> = 1..17;

impl Record {
    pub(in crate::pipeline) fn id(&self) -> Id {
        match self {
            Record::Root(r) => Id::Root(r.key),
            Record::Graphics(_) | Record::Compute(_) | Record::Mesh(_) => {
                let mut payload = encode(self);
                payload[NAME_BYTES].fill(0);
                Id::Pso(xxhash_rust::xxh3::xxh3_128(&payload))
            }
        }
    }
}

/// `record` with every stage key mapped by `f` (the slots, the mesh
/// sources); `None` when `f` has no answer for one of them.
///
/// The file keeps each key's source identity (host-independent); records in
/// memory hold the stage keys of this process's host. [`host`] maps
/// sources to stage keys (`host_key`), the writer maps back (`source_of`).
pub(in crate::pipeline) fn rekey(record: &Record, f: impl Fn(&StageKey) -> Option<StageKey>) -> Option<Record> {
    let opt = |k: Option<StageKey>| match k {
        None => Some(None),
        Some(k) => f(&k).map(Some),
    };
    Some(match record {
        Record::Graphics(g) => {
            Record::Graphics(Box::new(Graphics { vs: opt(g.vs)?, ps: opt(g.ps)?, gs: opt(g.gs)?, ..(**g).clone() }))
        }
        Record::Compute(c) => Record::Compute(Compute { cs: f(&c.cs)?, ..c.clone() }),
        Record::Root(r) => Record::Root(r.clone()),
        Record::Mesh(m) => {
            let source = match m.source {
                Some(src) => Some(MeshSource { mesh: f(&src.mesh)?, pixel: opt(src.pixel)?, ..src }),
                None => None,
            };
            Record::Mesh(Box::new(Mesh { ms: f(&m.ms)?, ps: opt(m.ps)?, source, ..(**m).clone() }))
        }
    })
}

impl Record {
    /// The name it was recorded under (a root's key).
    pub(in crate::pipeline) fn name(&self) -> u128 {
        match self {
            Record::Graphics(g) => g.name,
            Record::Compute(c) => c.name,
            Record::Mesh(m) => m.name,
            Record::Root(r) => r.key,
        }
    }

    /// Which form of its base pipeline it is.
    pub(in crate::pipeline) fn form(&self) -> Form {
        let of = |masked, limited| match (masked, limited) {
            (false, false) => Form::Base,
            (true, false) => Form::Masked,
            (false, true) => Form::Limited,
            (true, true) => Form::LimitedMasked,
        };
        match self {
            Record::Graphics(g) => of(g.masked, false),
            Record::Mesh(m) => m.source.map_or(Form::Base, |source| of(source.form[1], source.limit)),
            Record::Compute(_) | Record::Root(_) => Form::Base,
        }
    }

    /// The key of the root signature a pipeline is made on.
    pub(in crate::pipeline) fn root(&self) -> Option<u128> {
        match self {
            Record::Graphics(g) => Some(g.root),
            Record::Compute(c) => Some(c.root),
            Record::Mesh(m) => Some(m.root),
            Record::Root(_) => None,
        }
    }
}

/// Where a record's payload lies in its file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct Place {
    pub(in crate::pipeline) at: u64,
    pub(in crate::pipeline) len: u32,
}

/// The records of one list, in file order.
#[derive(Debug, Default)]
pub(in crate::pipeline) struct List {
    pub(in crate::pipeline) records: Vec<Record>,
    /// Where each record's payload lies in the file.
    pub(in crate::pipeline) places: Vec<Place>,
    /// The key each record has in the file: the [`Id`] of what was recorded, which
    /// says nothing of this host. After [`host`] that of every record; before it,
    /// of the first ones, those of `recipes.log`.
    pub(in crate::pipeline) keys: Vec<u128>,
    /// The key and the [`Id::Pso`] here of those recorded once more
    /// (`repeated`): what is known of them holds for the record that stayed.
    pub(in crate::pipeline) again: Vec<(u128, u128)>,
    /// The payloads this build does not decode: a newer one's.
    pub(in crate::pipeline) unread: Vec<Vec<u8>>,
    /// Bytes between the whole records of an old file that belong to none.
    pub(in crate::pipeline) damaged: usize,
    /// Of an old file: false when the header was missing, damaged or named
    /// another identity.
    pub(in crate::pipeline) header_ok: bool,
    /// Each record's [`Id`], filled in by [`host`] like what follows
    /// ([`super::flavour`]).
    pub(in crate::pipeline) ids: Vec<Id>,
    /// The root signatures recorded in another build's form.
    pub(in crate::pipeline) roots: super::flavour::Roots,
    /// The keys the file holds a root signature under.
    pub(in crate::pipeline) recorded_roots: HashSet<u128>,
    /// Pipelines recorded once more by another flavour: not in `records`.
    pub(in crate::pipeline) repeated: usize,
    /// Records only another flavour can read: not in `records`.
    pub(in crate::pipeline) foreign: usize,
}

impl List {
    /// Adds the record of `payload`, which lies at `at` in its file.
    pub(in crate::pipeline) fn take(&mut self, at: u64, payload: &[u8]) {
        match decode(payload) {
            Some(record) => {
                self.records.push(record);
                self.places.push(Place { at, len: payload.len() as u32 });
            }
            None => self.unread.push(payload.to_vec()),
        }
    }
}

// ---- encode -------------------------------------------------------------

struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u128(&mut self, v: u128) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
    }
    fn key(&mut self, k: Option<&StageKey>) {
        match k {
            Some(k) => {
                self.u8(1);
                self.0.extend_from_slice(k);
            }
            None => self.u8(0),
        }
    }
    fn face(&mut self, f: &D3D12_DEPTH_STENCILOP_DESC) {
        self.i32(f.StencilFailOp.0);
        self.i32(f.StencilDepthFailOp.0);
        self.i32(f.StencilPassOp.0);
        self.i32(f.StencilFunc.0);
    }
    fn blend(&mut self, b: &D3D12_BLEND_DESC) {
        self.i32(b.AlphaToCoverageEnable.0);
        self.i32(b.IndependentBlendEnable.0);
        for rt in &b.RenderTarget {
            self.i32(rt.BlendEnable.0);
            self.i32(rt.LogicOpEnable.0);
            self.i32(rt.SrcBlend.0);
            self.i32(rt.DestBlend.0);
            self.i32(rt.BlendOp.0);
            self.i32(rt.SrcBlendAlpha.0);
            self.i32(rt.DestBlendAlpha.0);
            self.i32(rt.BlendOpAlpha.0);
            self.i32(rt.LogicOp.0);
            self.u8(rt.RenderTargetWriteMask);
        }
    }
    fn rasterizer(&mut self, r: &D3D12_RASTERIZER_DESC) {
        self.i32(r.FillMode.0);
        self.i32(r.CullMode.0);
        self.i32(r.FrontCounterClockwise.0);
        self.i32(r.DepthBias);
        self.u32(r.DepthBiasClamp.to_bits());
        self.u32(r.SlopeScaledDepthBias.to_bits());
        self.i32(r.DepthClipEnable.0);
        self.i32(r.MultisampleEnable.0);
        self.i32(r.AntialiasedLineEnable.0);
        self.u32(r.ForcedSampleCount);
        self.i32(r.ConservativeRaster.0);
    }
    fn depth(&mut self, d: &D3D12_DEPTH_STENCIL_DESC) {
        self.i32(d.DepthEnable.0);
        self.i32(d.DepthWriteMask.0);
        self.i32(d.DepthFunc.0);
        self.i32(d.StencilEnable.0);
        self.u8(d.StencilReadMask);
        self.u8(d.StencilWriteMask);
        self.face(&d.FrontFace);
        self.face(&d.BackFace);
    }
    fn formats(&mut self, num_render_targets: u32, rtv: &[DXGI_FORMAT; 8]) {
        self.u32(num_render_targets);
        for f in rtv {
            self.i32(f.0);
        }
    }
}

/// The payload of one record (kind byte first).
pub(in crate::pipeline) fn encode(record: &Record) -> Vec<u8> {
    let mut o = Out(Vec::with_capacity(256));
    match record {
        Record::Graphics(g) => {
            o.u8(KIND_GRAPHICS);
            o.u128(g.name);
            o.u128(g.root);
            o.key(g.vs.as_ref());
            o.key(g.ps.as_ref());
            o.key(g.gs.as_ref());
            let bits = if g.rect_list { BIT_RECT_LIST } else { 0 }
                | if g.masked { BIT_MASKED } else { 0 }
                | if g.bounds { BIT_BOUNDS } else { 0 }
                | if g.mask_early { BIT_MASK_EARLY } else { 0 };
            o.u8(bits);
            o.blend(&g.blend);
            o.u32(g.sample_mask);
            o.rasterizer(&g.rasterizer);
            o.depth(&g.depth);
            o.u32(g.input_layout.len() as u32);
            for e in &g.input_layout {
                o.bytes(&e.name);
                o.u32(e.semantic_index);
                o.i32(e.format.0);
                o.u32(e.input_slot);
                o.u32(e.aligned_byte_offset);
                o.i32(e.input_slot_class.0);
                o.u32(e.instance_data_step_rate);
            }
            o.i32(g.strip_cut.0);
            o.i32(g.topology.0);
            o.formats(g.num_render_targets, &g.rtv_formats);
            o.i32(g.dsv_format.0);
            o.u32(g.sample_desc.Count);
            o.u32(g.sample_desc.Quality);
            o.u32(g.node_mask);
            o.i32(g.flags.0);
        }
        Record::Compute(c) => {
            o.u8(KIND_COMPUTE);
            o.u128(c.name);
            o.u128(c.root);
            o.0.extend_from_slice(&c.cs);
            o.u32(c.node_mask);
            o.i32(c.flags.0);
        }
        Record::Root(r) => {
            o.u8(KIND_ROOT);
            o.u128(r.key);
            o.u32(r.node_mask);
            o.bytes(&r.blob);
        }
        Record::Mesh(m) => {
            o.u8(KIND_MESH);
            o.u128(m.name);
            o.u128(m.root);
            o.0.extend_from_slice(&m.ms);
            o.key(m.ps.as_ref());
            let s = &m.state;
            o.blend(&s.blend);
            o.u32(s.sample_mask);
            o.rasterizer(&s.rasterizer);
            o.depth(&s.depth);
            o.u8(u8::from(s.depth_bounds));
            o.formats(s.num_render_targets, &s.rtv_formats);
            o.i32(s.dsv_format.0);
            o.u32(s.sample_desc.Count);
            o.u32(s.sample_desc.Quality);
            o.i32(s.topology.0);
            o.u32(s.node_mask);
            o.i32(s.flags.0);
            match &m.source {
                Some(src) => {
                    let mut bits = SOURCE_PRESENT;
                    if src.form[0] {
                        bits |= SOURCE_FORCE_Z;
                    }
                    if src.form[1] {
                        bits |= SOURCE_QUAD_MASK;
                    }
                    if src.limit {
                        bits |= SOURCE_MESH_LIMIT;
                    }
                    if src.mask_early {
                        bits |= SOURCE_MASK_EARLY;
                    }
                    o.u8(bits);
                    o.0.extend_from_slice(&src.mesh);
                    o.key(src.pixel.as_ref());
                }
                None => o.u8(0),
            }
        }
    }
    o.0
}

// ---- decode -------------------------------------------------------------

struct In<'a>(&'a [u8]);

impl In<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u128(&mut self) -> Option<u128> {
        Some(u128::from_le_bytes(self.take(16)?.try_into().ok()?))
    }
    fn bool(&mut self) -> Option<BOOL> {
        Some(BOOL(self.i32()?))
    }
    fn bytes(&mut self) -> Option<Vec<u8>> {
        let n = self.u32()? as usize;
        Some(self.take(n)?.to_vec())
    }
    fn stage_key(&mut self) -> Option<StageKey> {
        self.take(32)?.try_into().ok()
    }
    fn key(&mut self) -> Option<Option<StageKey>> {
        match self.u8()? {
            0 => Some(None),
            1 => Some(Some(self.stage_key()?)),
            _ => None,
        }
    }
    fn face(&mut self) -> Option<D3D12_DEPTH_STENCILOP_DESC> {
        Some(D3D12_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D12_STENCIL_OP(self.i32()?),
            StencilDepthFailOp: D3D12_STENCIL_OP(self.i32()?),
            StencilPassOp: D3D12_STENCIL_OP(self.i32()?),
            StencilFunc: D3D12_COMPARISON_FUNC(self.i32()?),
        })
    }
    fn blend(&mut self) -> Option<D3D12_BLEND_DESC> {
        let mut blend =
            D3D12_BLEND_DESC { AlphaToCoverageEnable: self.bool()?, IndependentBlendEnable: self.bool()?, ..Default::default() };
        for rt in &mut blend.RenderTarget {
            rt.BlendEnable = self.bool()?;
            rt.LogicOpEnable = self.bool()?;
            rt.SrcBlend = D3D12_BLEND(self.i32()?);
            rt.DestBlend = D3D12_BLEND(self.i32()?);
            rt.BlendOp = D3D12_BLEND_OP(self.i32()?);
            rt.SrcBlendAlpha = D3D12_BLEND(self.i32()?);
            rt.DestBlendAlpha = D3D12_BLEND(self.i32()?);
            rt.BlendOpAlpha = D3D12_BLEND_OP(self.i32()?);
            rt.LogicOp = D3D12_LOGIC_OP(self.i32()?);
            rt.RenderTargetWriteMask = self.u8()?;
        }
        Some(blend)
    }
    fn rasterizer(&mut self) -> Option<D3D12_RASTERIZER_DESC> {
        Some(D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE(self.i32()?),
            CullMode: D3D12_CULL_MODE(self.i32()?),
            FrontCounterClockwise: self.bool()?,
            DepthBias: self.i32()?,
            DepthBiasClamp: f32::from_bits(self.u32()?),
            SlopeScaledDepthBias: f32::from_bits(self.u32()?),
            DepthClipEnable: self.bool()?,
            MultisampleEnable: self.bool()?,
            AntialiasedLineEnable: self.bool()?,
            ForcedSampleCount: self.u32()?,
            ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE(self.i32()?),
        })
    }
    fn depth(&mut self) -> Option<D3D12_DEPTH_STENCIL_DESC> {
        Some(D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: self.bool()?,
            DepthWriteMask: D3D12_DEPTH_WRITE_MASK(self.i32()?),
            DepthFunc: D3D12_COMPARISON_FUNC(self.i32()?),
            StencilEnable: self.bool()?,
            StencilReadMask: self.u8()?,
            StencilWriteMask: self.u8()?,
            FrontFace: self.face()?,
            BackFace: self.face()?,
        })
    }
    fn formats(&mut self) -> Option<(u32, [DXGI_FORMAT; 8])> {
        let num = self.u32()?;
        let mut rtv = [DXGI_FORMAT(0); 8];
        for f in &mut rtv {
            // As the stream decode answers it: a list another build recorded
            // names the title's own format.
            *f = DXGI_FORMAT(crate::target_format::of(self.i32()? as u32) as i32);
        }
        Some((num, rtv))
    }
    fn flag(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
}

/// The record a payload encodes; `None` for anything [`encode`] did not write.
pub(in crate::pipeline) fn decode(payload: &[u8]) -> Option<Record> {
    let mut i = In(payload);
    let record = match i.u8()? {
        KIND_GRAPHICS => Record::Graphics(Box::new(graphics(&mut i)?)),
        KIND_COMPUTE => Record::Compute(Compute {
            name: i.u128()?,
            root: i.u128()?,
            cs: i.stage_key()?,
            node_mask: i.u32()?,
            flags: D3D12_PIPELINE_STATE_FLAGS(i.i32()?),
        }),
        KIND_ROOT => Record::Root(Root { key: i.u128()?, node_mask: i.u32()?, blob: i.bytes()? }),
        KIND_MESH => Record::Mesh(Box::new(mesh(&mut i)?)),
        _ => return None,
    };
    // Trailing bytes are not a record this build wrote.
    i.0.is_empty().then_some(record)
}

fn graphics(i: &mut In<'_>) -> Option<Graphics> {
    let name = i.u128()?;
    let root = i.u128()?;
    let vs = i.key()?;
    let ps = i.key()?;
    let gs = i.key()?;
    let bits = i.u8()?;
    if bits & !(BIT_RECT_LIST | BIT_MASKED | BIT_BOUNDS | BIT_MASK_EARLY) != 0 {
        return None;
    }
    let blend = i.blend()?;
    let sample_mask = i.u32()?;
    let rasterizer = i.rasterizer()?;
    let depth = i.depth()?;
    let mask_early = bits & BIT_MASK_EARLY != 0;
    if mask_early && !(bits & BIT_MASKED != 0 && crate::pipeline::variant::masked::mask_early(ps.is_some(), &depth)) {
        return None;
    }
    let count = i.u32()? as usize;
    if count > 64 {
        return None;
    }
    let mut input_layout = Vec::with_capacity(count);
    for _ in 0..count {
        input_layout.push(Element {
            name: i.bytes()?,
            semantic_index: i.u32()?,
            format: DXGI_FORMAT(i.i32()?),
            input_slot: i.u32()?,
            aligned_byte_offset: i.u32()?,
            input_slot_class: D3D12_INPUT_CLASSIFICATION(i.i32()?),
            instance_data_step_rate: i.u32()?,
        });
    }
    let strip_cut = D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(i.i32()?);
    let topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE(i.i32()?);
    let (num_render_targets, rtv_formats) = i.formats()?;
    Some(Graphics {
        name,
        root,
        vs,
        ps,
        gs,
        rect_list: bits & BIT_RECT_LIST != 0,
        masked: bits & BIT_MASKED != 0,
        mask_early,
        bounds: bits & BIT_BOUNDS != 0,
        blend,
        sample_mask,
        rasterizer,
        depth,
        input_layout,
        strip_cut,
        topology,
        num_render_targets,
        rtv_formats,
        dsv_format: DXGI_FORMAT(i.i32()?),
        sample_desc: DXGI_SAMPLE_DESC { Count: i.u32()?, Quality: i.u32()? },
        node_mask: i.u32()?,
        flags: D3D12_PIPELINE_STATE_FLAGS(i.i32()?),
    })
}

fn mesh(i: &mut In<'_>) -> Option<Mesh> {
    let name = i.u128()?;
    let root = i.u128()?;
    let ms = i.stage_key()?;
    let ps = i.key()?;
    let blend = i.blend()?;
    let sample_mask = i.u32()?;
    let rasterizer = i.rasterizer()?;
    let depth = i.depth()?;
    let depth_bounds = i.flag()?;
    let (num_render_targets, rtv_formats) = i.formats()?;
    let state = MeshState {
        blend,
        sample_mask,
        rasterizer,
        depth,
        depth_bounds,
        num_render_targets,
        rtv_formats,
        dsv_format: DXGI_FORMAT(i.i32()?),
        sample_desc: DXGI_SAMPLE_DESC { Count: i.u32()?, Quality: i.u32()? },
        topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE(i.i32()?),
        node_mask: i.u32()?,
        flags: D3D12_PIPELINE_STATE_FLAGS(i.i32()?),
    };
    let bits = i.u8()?;
    if bits & !(SOURCE_PRESENT | SOURCE_FORCE_Z | SOURCE_QUAD_MASK | SOURCE_MESH_LIMIT | SOURCE_MASK_EARLY) != 0 {
        return None;
    }
    let source = if bits & SOURCE_PRESENT != 0 {
        Some(MeshSource {
            mesh: i.stage_key()?,
            pixel: i.key()?,
            form: [bits & SOURCE_FORCE_Z != 0, bits & SOURCE_QUAD_MASK != 0],
            mask_early: bits & SOURCE_MASK_EARLY != 0,
            limit: bits & SOURCE_MESH_LIMIT != 0,
        })
    } else if bits != 0 {
        return None;
    } else {
        None
    };
    if source.is_some_and(|s| s.mask_early && !(s.form[1] && crate::pipeline::variant::masked::mask_early(s.pixel.is_some(), &state.depth))) {
        return None;
    }
    Some(Mesh { name, root, ms, ps, state, source })
}

// ---- the file of earlier versions ----------------------------------------

/// The header for `identity`.
pub(in crate::pipeline) fn header(identity: &str) -> Vec<u8> {
    let mut h = MAGIC.to_vec();
    h.extend_from_slice(&(identity.len() as u16).to_le_bytes());
    h.extend_from_slice(identity.as_bytes());
    h
}

/// One framed record: length, checksum, payload.
#[cfg(test)]
pub(in crate::pipeline) fn frame(payload: &[u8]) -> Vec<u8> {
    records::frame(payload)
}

/// Parses a whole list file's bytes under `identity`.
pub(in crate::pipeline) fn parse(bytes: &[u8], identity: &str) -> List {
    let want = header(identity);
    if !bytes.starts_with(&want) {
        return List::default();
    }
    let mut list = List { header_ok: true, ..List::default() };
    list.damaged = records::scan(bytes, want.len(), |at, payload| list.take(at as u64, payload)).damaged;
    list
}

/// Reads the list at `path` (a missing file is an empty list). A file that is
/// there and cannot be read is an error, never an empty list.
pub(in crate::pipeline) fn read(path: &Path, identity: &str) -> std::io::Result<List> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(parse(&bytes, identity)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(List::default()),
        Err(error) => Err(error),
    }
}

/// A stored `record` as this process makes its pipeline: each source key made
/// the stage key of the current host settings
/// (`crate::pipeline::stage::stage_key::host_key`) and, where the list sets the depth
/// bias ([`crate::pipeline::make::depth_bias`]), a bias of its own left to the
/// list, as this card's creates record it. The one reading of a stored record:
/// the whole list's ([`host`]) and that of a single one read back by its place
/// (`crate::pipeline::variant::variants`), so that a record's id and the pipeline made
/// from it are of one description.
pub(in crate::pipeline) fn here(record: &Record) -> Record {
    let mut record = rekey(record, |k| Some(crate::pipeline::stage::stage_key::host_key(k))).expect("host_key answers every key");
    crate::pipeline::make::depth_bias::settle_record(&mut record, crate::pipeline::make::depth_bias::in_list());
    record
}

/// `list` with each record as this process makes it ([`here`]) and its root
/// signature this build's ([`super::flavour`]), each pipeline once: call it after
/// the translator's host facts are set (`set_host_device`). The records of one
/// shape under several depth biases are one pipeline where the list sets it.
pub(in crate::pipeline) fn host(mut list: List) -> List {
    let rest: Vec<u128> = list.records.iter().skip(list.keys.len()).map(|record| record.id().key()).collect();
    list.keys.extend(rest);
    for record in &mut list.records {
        *record = here(record);
    }
    super::flavour::view(&mut list);
    list
}
