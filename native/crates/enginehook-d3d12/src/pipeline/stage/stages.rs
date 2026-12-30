//! The host stage store: one translation per distinct console program, kept
//! for the process and, once [`super::super::install_disk_cache`] has run, across
//! runs.
//!
//! The PSO create needs only two facts of a translated stage: its hardware
//! stage and its host DXIL. The store keeps exactly those, so a stage reused
//! by many pipelines is never emitted again.
//!
//! A stage is answered, by its key (`stage_key::stage_key`: the container's
//! BLAKE3 plus the emit inputs outside it), from
//!
//! 1. the store ([`super::stage_store`]): the stages of this translator, from
//!    memory until the store's writer has them on the disk, then with one
//!    positional read and a checksum (tens of microseconds for a stage of tens of
//!    KB). A pipeline keeps nothing of the DXIL once the driver has built it, so
//!    the bytes of a written stage are not kept resident (they were ~37 KB a
//!    stage, 0.6-0.8 GiB a run);
//! 2. the translator ([`super::translator::translate`]), milliseconds per
//!    program. The result is put in the store; the create never waits for the disk.
//!
//! Both answer the same bytes for the same key: the set of the store is this
//! translator's. A stored stage that does not hold is counted
//! (`pipeline/stage-disk-corrupt`) and translated again: the result is
//! identical, so this is not a second path.
//!
//! A process without a store (a test, a tool) keeps its stages in a map.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use enginehook_decompiler::engine::Form;
use enginehook_telemetry::{count, counters, timed};

use super::super::prepare::disk;
use crate::descriptor::immediate::slots;
use super::super::ShaderStage;
use super::inflight::{self, Claim};
use super::stage_store::{Answer, StageStore};
use super::translator::Stopped;

counters! {
    pub STAGE_MEMORY_HIT = "pipeline/stage-memory-hit";
    pub STAGE_DISK_HIT = "pipeline/stage-disk-hit";
    pub STAGE_EMIT = "pipeline/stage-emit";
    pub STAGE_INFLIGHT_WAIT = "pipeline/stage-inflight-wait";
    pub STAGE_REFUSAL_HIT = "pipeline/stage-refusal-hit";
    pub STAGE_SLOT_CONFLICT = "pipeline/stage-slot-conflict";
}

/// An emit slower than this is logged with its key (the boot's cost report).
const SLOW_EMIT: std::time::Duration = std::time::Duration::from_millis(500);

/// One translated stage: what the PSO create reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct HostStage {
    pub(in crate::pipeline) stage: ShaderStage,
    pub(in crate::pipeline) dxil: Arc<[u8]>,
    /// The immediate sampler slots the DXIL indexes, with their descriptions
    /// (`crate::descriptor::immediate::slots`): re-booked when the stage comes
    /// from the disk cache.
    pub(in crate::pipeline) samplers: Arc<[ImmediateSlot]>,
}

/// One immediate sampler slot a stage's DXIL names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct ImmediateSlot {
    pub(in crate::pipeline) slot: u32,
    pub(in crate::pipeline) bits: [u32; 10],
}

impl HostStage {
    /// Books this stage's slots in the process table: `false` when one holds
    /// another description (a stage stored by another run), which the caller
    /// treats as a miss.
    fn claim(&self) -> bool {
        self.samplers.iter().all(|s| slots::claim(s.slot, s.bits))
    }
}

/// The stages of a process without a store.
fn unstored() -> &'static Mutex<HashMap<[u8; 32], HostStage>> {
    static MAP: OnceLock<Mutex<HashMap<[u8; 32], HostStage>>> = OnceLock::new();
    MAP.get_or_init(Mutex::default)
}

/// The host stage for `container`, from the first tier that holds it.
///
/// A failed emit is never stored as a stage; the caller names the error. Two
/// threads missing the same key translate once (`inflight`): the second waits
/// for the first answer. A refusal the precompile stored answers as the same
/// error. The map lock is never held across disk or emit work.
///
/// `key` is the container's stage key in `form`, taken by the caller: the PSO
/// create keeps it for the pre-create list ([`super::super::prepare::precreate`]).
pub(in crate::pipeline) fn host_stage_keyed(key: [u8; 32], container: &[u8], form: Form<'_>) -> Result<HostStage, Stopped> {
    host_stage_in_keyed(disk::shaders(), key, container, form)
}

/// The stage stored under `key`, with its immediate sampler slots claimed;
/// `None` when there is none (or its slots conflict). Never emits: the pre-create only creates what a create
/// already translated.
pub(in crate::pipeline) fn stored_stage(shaders: Option<&StageStore>, key: &[u8; 32]) -> Option<HostStage> {
    let Some(shaders) = shaders else {
        let hit = unstored().lock().unwrap_or_else(PoisonError::into_inner).get(key).cloned()?;
        count!(STAGE_MEMORY_HIT);
        return Some(hit);
    };
    let stage = load(shaders, key)?;
    if !stage.claim() {
        count!(STAGE_SLOT_CONFLICT);
        return None;
    }
    count!(STAGE_DISK_HIT);
    Some(stage)
}

/// [`host_stage`] against a test's own store `shaders`.
#[cfg(test)]
pub(in crate::pipeline) fn host_stage_in(
    shaders: Option<&StageStore>,
    container: &[u8],
) -> Result<HostStage, Stopped> {
    host_stage_in_keyed(
        shaders,
        super::stage_key::stage_key(container, super::super::PixelForm::PLAIN),
        container,
        Form::Plain,
    )
}

fn host_stage_in_keyed(
    shaders: Option<&StageStore>,
    key: [u8; 32],
    container: &[u8],
    form: Form<'_>,
) -> Result<HostStage, Stopped> {
    if let Some(shaders) = shaders {
        match shaders.load(&key) {
            Some(Answer::Stage(stage)) => {
                if stage.claim() {
                    count!(STAGE_DISK_HIT);
                    return Ok(stage);
                }
                count!(STAGE_SLOT_CONFLICT);
            }
            // A refusal stored by the precompile: the create stops with the
            // same name the translator gave, never a stage.
            Some(Answer::Refusal(error)) => {
                count!(STAGE_REFUSAL_HIT);
                return Err(error);
            }
            None => {}
        }
    } else if let Some(hit) = stored_stage(None, &key) {
        return Ok(hit);
    }
    // One translation per key: a concurrent caller (the boot precompile or
    // another create) holds the claim and this one waits for its answer.
    let lead = match inflight::claim(&key) {
        Claim::Done(answer) => return answer,
        Claim::Lead(lead) => lead,
    };
    // The previous claimer may have finished between the probe and the claim.
    if let Some(hit) = stored_stage(shaders, &key) {
        lead.finish(&Ok(hit.clone()));
        return Ok(hit);
    }
    let answer = emit_and_store(shaders, &key, container, form);
    lead.finish(&answer);
    answer
}

fn emit_and_store(
    shaders: Option<&StageStore>,
    key: &[u8; 32],
    container: &[u8],
    form: Form<'_>,
) -> Result<HostStage, Stopped> {
    let place = super::super::prepare::scheduler::shared().place();
    let started = std::time::Instant::now();
    enginehook_contract::progress::note(enginehook_contract::progress::Signal::Shader);
    let busy = enginehook_contract::progress::Busy::enter();
    let host = timed!(STAGE_EMIT, super::translator::translate(container, form));
    drop(busy);
    drop(place);
    let took = started.elapsed();
    if took >= SLOW_EMIT {
        slow_emit(key, container.len(), host.as_ref().ok().map(|h| h.stage), took);
    }
    let stage = host?;
    Ok(keep_and_store(shaders, *key, stage))
}

/// Puts an emitted stage in the store, or in the map of a process without
/// one, and answers it. Never waits for the disk.
pub(in crate::pipeline) fn keep_and_store(shaders: Option<&StageStore>, key: [u8; 32], stage: HostStage) -> HostStage {
    match shaders {
        Some(shaders) => {
            shaders.keep(&key, &stage);
            stage
        }
        None => unstored().lock().unwrap_or_else(PoisonError::into_inner).entry(key).or_insert(stage).clone(),
    }
}

/// The stage stored under `key`; `None` for a miss and for a refusal.
pub(in crate::pipeline) fn load(shaders: &StageStore, key: &[u8; 32]) -> Option<HostStage> {
    match shaders.load(key)? {
        Answer::Stage(stage) => Some(stage),
        Answer::Refusal(_) => None,
    }
}

/// One slow emit, for the boot's cost report: the store key's first 8 bytes
/// (the stage id), the container size, the stage and the time.
#[cold]
fn slow_emit(key: &[u8; 32], bytes: usize, stage: Option<ShaderStage>, took: std::time::Duration) {
    let id: String = key[..8].iter().map(|b| format!("{b:02x}")).collect();
    tracing::info!(stage_id = %id, container_bytes = bytes, stage = ?stage, ms = took.as_millis() as u64, "pipeline: slow stage emit");
}
