//! Which pipelines are the interface's own, and so have no masked variant.
//!
//! The title makes every state of every interface program at its start: 494
//! pairs in 102 states each. The quad mask ([`super::masked`]) is state of the
//! draw context that only the scene's entity draws make partial, and no list
//! the interface records in can hold a partial one. So those pipelines get no
//! masked variant: not at their create, not from the derivation, and the ones
//! earlier builds listed are not made by the walk. The list keeps them.
//!
//! What tells them apart is the title's effect database: a program that only
//! the `scaleform_shaders_*` effects name ([`interface_programs`]). Known
//! before anything is made, kept in [`FILE`] and read again when the title's
//! files change.
//!
//! A masked draw on such a pipeline would mean the proof is wrong: it stops by
//! name ([`INTERFACE_MASK`]), and never compiles or waits.

use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;

use enginehook_cache::{Sealed, read_sealed, write_sealed};
use enginehook_telemetry::counters;

use super::super::prepare::precreate::StageKey;
use super::super::prepare::precreate::list::Record;
use super::super::{ShaderBytecode, ShaderContainer, ShaderStage};
use crate::error::{Error, Result, Step};

counters! {
    // Interface pipelines created without a masked variant.
    pub MASKED_NONE = "pipeline/masked-none-interface";
}

/// A masked draw on an interface pipeline.
pub const INTERFACE_MASK: &str = "sample-mask-interface";
/// The effect database names no interface program.
const NOT_FOUND: &str = "interface-programs-not-found";

/// The vertex programs' source keys, beside the cache's folders.
const FILE: &str = "interface-programs";
/// The layout of [`FILE`], part of its tag.
const LAYOUT: &str = "vertex-source-keys/1";

type Keys = HashSet<StageKey, foldhash::fast::RandomState>;

static VERTICES: OnceLock<Keys> = OnceLock::new();

/// Settles the interface's programs for this process, before the shader stage
/// and the walk. `stamp` names the title's files; `read` answers the
/// containers of the vertex programs only the interface's effects name, asked
/// only when the file under `root` is not of that stamp. Call after
/// [`super::super::set_host_device`] (the keys' host facts).
pub fn interface_programs(root: &Path, stamp: &str, read: impl FnOnce() -> Option<Vec<Vec<u8>>>) -> Result<()> {
    if VERTICES.get().is_none() {
        let sources = sources(root, stamp, read)?;
        let _ = VERTICES.set(sources.iter().map(crate::pipeline::stage::stage_key::host_key).collect());
    }
    Ok(())
}

fn refused(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Pipeline, shape }
}

/// The programs' source keys: from the file, or from `read` and then kept.
fn sources(root: &Path, stamp: &str, read: impl FnOnce() -> Option<Vec<Vec<u8>>>) -> Result<Vec<StageKey>> {
    let path = root.join(FILE);
    let tag = xxhash_rust::xxh3::xxh3_64(format!("{LAYOUT}; {stamp}").as_bytes());
    if let Sealed::Payload(bytes) = read_sealed(&path, tag).map_err(|_| refused("pipeline-cache-io"))?
        && let (keys, []) = bytes.as_chunks::<32>()
        && !keys.is_empty()
    {
        return Ok(keys.to_vec());
    }
    let containers = read().filter(|found| !found.is_empty()).ok_or(refused(NOT_FOUND))?;
    let mut keys: Vec<StageKey> = containers.iter().map(|bytes| crate::pipeline::stage::stage_key::source_key(bytes, super::super::PixelForm::PLAIN)).collect();
    keys.sort_unstable();
    keys.dedup();
    std::fs::create_dir_all(root).map_err(|_| refused("pipeline-cache-io"))?;
    write_sealed(&path, tag, keys.as_flattened()).map_err(|_| refused("pipeline-cache-io"))?;
    tracing::info!(vertices = keys.len(), "pipeline: interface programs read from the title's effects");
    Ok(keys)
}

/// Whether a pipeline of `stages` is the interface's.
pub(in crate::pipeline) fn draws(stages: &[ShaderBytecode<'_>]) -> bool {
    VERTICES.get().is_some_and(|vertices| draws_with(vertices, stages))
}

fn draws_with(vertices: &Keys, stages: &[ShaderBytecode<'_>]) -> bool {
    stages
        .iter()
        .find(|s| s.stage == ShaderStage::Vertex && s.container == ShaderContainer::Console)
        .is_some_and(|s| vertices.contains(&crate::pipeline::stage::stage_key::stage_key(s.bytes, super::super::PixelForm::PLAIN)))
}

/// Whether `record` is a create of an interface program, masked or not.
fn owns(vertices: &Keys, record: &Record) -> bool {
    matches!(record, Record::Graphics(g) if g.vs.is_some_and(|vs| vertices.contains(&vs)))
}

/// Whether `record` is a masked variant of the interface's, which no draw asks for.
pub(in crate::pipeline) fn masked_of_its_own(record: &Record) -> bool {
    VERTICES.get().is_some_and(|vertices| matches!(record, Record::Graphics(g) if g.masked) && owns(vertices, record))
}

/// `records` without the interface's masked variants, which no draw asks for.
pub(in crate::pipeline) fn without_masked(records: Vec<Record>) -> Vec<Record> {
    match VERTICES.get() {
        Some(vertices) => drop_masked(vertices, records),
        None => records,
    }
}

fn drop_masked(vertices: &Keys, mut records: Vec<Record>) -> Vec<Record> {
    let listed = records.len();
    records.retain(|record| !(matches!(record, Record::Graphics(g) if g.masked) && owns(vertices, record)));
    if records.len() != listed {
        tracing::info!(left_out = listed - records.len(), "pipeline: listed masked variants of the interface left out");
    }
    records
}

/// The records of `records` a variant is derived from or is one: without the
/// interface's.
pub(in crate::pipeline) fn with_variants(mut records: Vec<Record>) -> Vec<Record> {
    if let Some(vertices) = VERTICES.get() {
        records.retain(|record| !owns(vertices, record));
    }
    records
}

#[cfg(test)]
#[path = "tests/interface.rs"]
mod tests;
