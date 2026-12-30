//! The pipelines a listed base create derives: the masked variant
//! ([`crate::pipeline::variant::masked`]) of every listed 1x graphics or mesh create,
//! as the record the variant's own create would list.
//!
//! The base create builds its masked variant beside it, on the title's PSO
//! job. The walk replays only what a create recorded, so a variant added by
//! a code change was compiled on the title's creates for one run (about 70k
//! in game). The boot precompile ([`super::super::precompile`], the only
//! part of the boot that holds the console containers) derives each listed
//! base's variant record instead ([`masked_graphics`], [`variant_mesh`]);
//! the walk creates the records the list lacks and lists them.
//!
//! # Which bases
//!
//! Exactly those whose create builds a variant: a graphics record that is
//! not a variant itself and a mesh record whose source is not in the masked
//! form, drawing one sample per pixel (`masked::takes_variant`, the base
//! create's own test). A record names a stage-store key for every stage, so
//! its stages are console containers: the base create's host-pixel refusal
//! never applies. A mesh record without console sources (a host stage the
//! plan carried) cannot be built again and is not derived.
//!
//! A mesh record also derives its limited variants (`crate::pipeline::variant::limited`):
//! the record itself and its masked variant, each with the mesh stage in its
//! limited form, when the listed root signature carries the record's address
//! (`mesh_limit_param::carried`), the create's own test. Whether the engine's
//! ring draws a program is not in its container, so every such mesh record
//! derives them.
//!
//! # What a variant record holds
//!
//! The base record with the masked flag (graphics) or the masked source form
//! `[false, true]` (mesh: the masked pixel form ignores the force flag), its
//! early test where the state writes neither depth nor stencil
//! (`masked::mask_early`), and the variant's final stage keys:
//!
//! - graphics: the masked console pixel at the position row of the last
//!   pre-raster stage ([`crate::pipeline::PixelForm::mask_row`]), or no pixel key for a
//!   depth-only pass (the walk rebuilds the host depth pixel);
//! - mesh: the keys the mesh create's own stage build answers for the masked
//!   pair; a depth-only pass's variant names no pixel key and no pixel
//!   source ([`depth_pixel`]).
//!
//! The name is not derived (it is the description's, which only the walk
//! builds): a derived record carries name 0, and the walk names every entry
//! from the description it rebuilds. A record's recipe leaves the name out,
//! so the variant's own create of the same pipeline is the same recipe.
//!
//! # When
//!
//! Once per derivation code and translator build: [`MARKER`] in the shader
//! store names [`identity`] (this file, the precompile's derivation
//! and `masked.rs`), written after the walk listed a complete derivation. A
//! translator change has a set, and a marker, of its own. Between two
//! changes every base a create lists built and listed its variant in the
//! same create, so nothing is derived again.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::D3D12_DEPTH_STENCIL_DESC;

use crate::pipeline::stage::stage_store::StageStore;
use super::list::{Graphics, Mesh, MeshSource, Record, StageKey};
use crate::pipeline::ShaderStage;

/// A listed base and what its variant derives from.
#[derive(Clone, Copy, Debug)]
pub(in crate::pipeline) enum Base<'r> {
    Graphics(&'r Graphics),
    /// The mesh record and its variant's source ([`masked_source`]).
    Mesh(&'r Mesh, MeshSource),
}

/// Whether the graphics record `g` is a base whose create builds a variant.
pub(in crate::pipeline) fn graphics_base(g: &Graphics) -> bool {
    !g.masked && crate::pipeline::variant::masked::takes_variant(g.sample_desc.Count).is_ok()
}

/// The variant's source of the mesh record `m`, when `m` is a base whose
/// create builds a variant the list can name.
pub(in crate::pipeline) fn mesh_base(m: &Mesh) -> Option<MeshSource> {
    let source = m.source?;
    (!source.form[1] && !source.limit && crate::pipeline::variant::masked::takes_variant(m.state.sample_desc.Count).is_ok()).then(|| masked_source(source, &m.state.depth))
}

/// The masked form of a mesh source of a pipeline with the depth state
/// `depth`: the variant create's pixel form (`masked::masked_form`).
pub(in crate::pipeline) fn masked_source(source: MeshSource, depth: &D3D12_DEPTH_STENCIL_DESC) -> MeshSource {
    MeshSource { form: [false, true], mask_early: crate::pipeline::variant::masked::mask_early(source.pixel.is_some(), depth), ..source }
}

/// The sources of the limited variants of the mesh base `m`: its own and its
/// masked variant's; none for a record that is a variant itself.
pub(in crate::pipeline) fn limited_sources(m: &Mesh) -> [Option<MeshSource>; 2] {
    let limited = |source: MeshSource| MeshSource { limit: true, ..source };
    [m.source.filter(|s| !s.form[1] && !s.limit).map(limited), mesh_base(m).map(limited)]
}

/// The bases among `records`, in list order; a mesh record once per variant
/// it derives.
pub(in crate::pipeline) fn bases(records: &[Record]) -> Vec<Base<'_>> {
    let limit: HashSet<u128> = records
        .iter()
        .filter_map(|record| match record {
            Record::Root(root) if crate::pipeline::variant::mesh_limit_param::carried(&root.blob) => Some(root.key),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for record in records {
        match record {
            Record::Graphics(g) if graphics_base(g) => out.push(Base::Graphics(g)),
            Record::Mesh(m) => {
                out.extend(mesh_base(m).map(|source| Base::Mesh(m, source)));
                if limit.contains(&m.root) {
                    out.extend(limited_sources(m).into_iter().flatten().map(|source| Base::Mesh(m, source)));
                }
            }
            _ => {}
        }
    }
    out
}

/// The stage key of the last pre-raster stage of the graphics record `g`:
/// the row its position output takes is the masked pixel's
/// (`masked::last_pre_raster`, the variant create's choice).
pub(in crate::pipeline) fn last_pre_raster(g: &Graphics) -> Option<StageKey> {
    let stages = [(ShaderStage::Vertex, g.vs), (ShaderStage::Geometry, g.gs)];
    let present: Vec<(ShaderStage, StageKey)> = stages.into_iter().filter_map(|(stage, key)| Some((stage, key?))).collect();
    let at = crate::pipeline::variant::masked::last_pre_raster(present.iter().map(|(stage, _)| *stage), g.rect_list)?;
    present.get(at).map(|(_, key)| *key)
}

/// The variant record of the graphics base `g`: `ps` is the masked pixel's
/// key, `None` for a depth-only pass (`g.ps` is `None`).
pub(in crate::pipeline) fn masked_graphics(g: &Graphics, ps: Option<StageKey>) -> Graphics {
    Graphics { name: 0, masked: true, mask_early: crate::pipeline::variant::masked::mask_early(ps.is_some(), &g.depth), ps, ..g.clone() }
}

/// The variant record (masked, limited or both) of the mesh base `m` with the variant's `source` and
/// the final stage `keys` its stage build answered; `None` when a stage the
/// list must name has no key.
pub(in crate::pipeline) fn variant_mesh(m: &Mesh, source: MeshSource, [ms, ps]: [Option<StageKey>; 2]) -> Option<Mesh> {
    let ps = match source.pixel {
        Some(_) => Some(ps?),
        // The host depth pixel: no key ([`depth_pixel`]).
        None => None,
    };
    Some(Mesh { name: 0, ms: ms?, ps, source: Some(source), ..m.clone() })
}

/// Whether the mesh record `m` is a depth-only pass's variant: no pixel key
/// and a masked source without a pixel container. Its pixel stage is the
/// host depth pixel at row 0 (`masked::depth_pixel`). No other mesh record
/// has this shape: a masked create always has a pixel stage.
pub(in crate::pipeline) fn depth_pixel(m: &Mesh) -> bool {
    m.ps.is_none() && m.source.is_some_and(|s| s.form[1] && s.pixel.is_none())
}

// ---- hand-off -----------------------------------------------------------

/// What one boot precompile derived.
#[derive(Debug, Default)]
pub(in crate::pipeline) struct Derived {
    pub(in crate::pipeline) records: Vec<Record>,
    /// Every base was derived or refused by name: none missed a container
    /// or a stage. Only a complete derivation is marked done.
    pub(in crate::pipeline) complete: bool,
}

static DERIVED: Mutex<Option<Derived>> = Mutex::new(None);

/// Hands `derived` to the walk (a later derivation replaces it).
pub(in crate::pipeline) fn publish(derived: Derived) {
    *DERIVED.lock().unwrap_or_else(PoisonError::into_inner) = Some(derived);
}

/// Whether a derivation waits for the walk.
pub(in crate::pipeline) fn any_published() -> bool {
    DERIVED.lock().unwrap_or_else(PoisonError::into_inner).is_some()
}

/// Makes the published records' stage keys again from their source keys: what
/// a stage key says was settled after the derivation (screen effects left out).
pub(in crate::pipeline) fn rekey_published() {
    use crate::pipeline::stage::stage_key::{host_key, source_of};
    if let Some(derived) = DERIVED.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        for record in &mut derived.records {
            if let Some(now) = super::list::rekey(record, |key| source_of(key).map(|source| host_key(&source))) {
                *record = now;
            }
        }
    }
}

/// The stage keys the published graphics records name.
pub(in crate::pipeline) fn published_keys() -> HashSet<StageKey> {
    DERIVED.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|derived| super::form_keys(&derived.records)).unwrap_or_default()
}

/// The derivation the precompile published, once (it ended before the walk
/// starts).
pub(in crate::pipeline) fn take() -> Option<Derived> {
    DERIVED.lock().unwrap_or_else(PoisonError::into_inner).take()
}

// ---- marker ---------------------------------------------------------------

/// The marker: a note in the shader store.
pub(in crate::pipeline) const MARKER: &str = "derived";

/// The derivation code's identity: what a derived record depends on besides
/// the translator (each has a set of its own).
pub(in crate::pipeline) fn identity() -> String {
    env!("ENGINEHOOK_DERIVE_SOURCE_HASH").to_owned()
}

fn marker_line() -> String {
    format!("identity = {}\n", identity())
}

/// Whether `store` marks a complete derivation by this code.
pub(in crate::pipeline) fn current(store: &StageStore) -> bool {
    store.note(MARKER).is_some_and(|text| text == marker_line().as_bytes())
}

/// Marks a complete derivation by this code done in `store`.
pub(in crate::pipeline) fn mark(store: &StageStore) {
    store.set_note(MARKER, marker_line().as_bytes());
}

/// Drops the mark in `store`: the list gained bases no create derived from
/// (merged lists), so the next boot derives again.
pub(in crate::pipeline) fn unmark(store: &StageStore) {
    store.set_note(MARKER, b"");
}

#[cfg(test)]
#[path = "derive_tests.rs"]
mod tests;
