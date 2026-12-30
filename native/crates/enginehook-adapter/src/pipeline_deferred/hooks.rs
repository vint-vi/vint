//! What runs at the title's post, its create and the draw setup's two sites.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, OnceLock};

use enginehook_contract::refusal::{Refusal, Value, stop, stop_with};
use enginehook_d3d12::pipeline::prepare::deferred;
use enginehook_telemetry::{count, timed};

use super::rows::{End, Rows, Want};
use super::{DONE_NULL, NOT_INSTALLED, SEAM};

/// In the title's job record: the entry the job creates.
const RECORD_ENTRY: usize = 0x20;

/// The sites' facts, from their rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Facts {
    /// In the draw context: the entry last applied, the entry asked for, the
    /// pipeline the draws test, and the byte that is 1 during the portrait.
    pub applied_entry: usize,
    pub requested_entry: usize,
    pub context_pipeline: usize,
    pub portrait: usize,
    /// In an entry: its pipeline.
    pub entry_pipeline: usize,
    /// The title's create of an entry (absolute).
    pub create: usize,
}

pub(super) static FACTS: OnceLock<Facts> = OnceLock::new();
static ROWS: LazyLock<Rows> = LazyLock::new(Rows::default);

fn facts() -> &'static Facts {
    FACTS.get().unwrap_or_else(|| stop(SEAM, NOT_INSTALLED))
}

fn refused(refusal: Refusal, entry: usize) -> ! {
    stop_with(SEAM, refusal, &[("entry", Value::Hex(entry as u64))])
}

/// The title posts `record`, filled for the create of an entry.
///
/// # Safety
/// `record` is the record the title's pipeline cache passes to its post.
pub unsafe fn posted(record: *const u8) {
    // SAFETY: by contract; the title filled it before the post.
    let entry = unsafe { record.add(RECORD_ENTRY).cast::<usize>().read() };
    if let Err(refusal) = ROWS.posted(entry) {
        refused(refusal, entry);
    }
}

/// Runs `create`, the title's own create of `entry`, unless it was run; again
/// when it was put off and a draw asked meanwhile.
pub fn decide(entry: usize, create: impl Fn() -> u64) -> u64 {
    let Some(mut may_wait) = ROWS.begin(entry) else { return 0 };
    loop {
        let (answer, not_yet) = deferred::asked(may_wait, &create);
        if not_yet {
            count!(super::DEFERRED);
        }
        match ROWS.end(entry, not_yet) {
            Ok(End::Again) => may_wait = false,
            Ok(End::Over) => return answer,
            Err(refusal) => refused(refusal, entry),
        }
    }
}

/// The entry's pipeline, as the create that wrote it on another thread left it.
///
/// # Safety
/// `entry` is an entry of the title's pipeline cache.
unsafe fn pipeline_of(entry: usize, facts: &Facts) -> usize {
    // SAFETY: by contract; an aligned pointer field the title writes whole.
    unsafe { &*std::ptr::with_exposed_provenance::<AtomicUsize>(entry + facts.entry_pipeline) }.load(Ordering::Acquire)
}

fn ask(entry: usize) -> Want {
    ROWS.want(entry, enginehook_contract::progress::now_ms()).unwrap_or_else(|refusal| refused(refusal, entry))
}

/// Runs the title's create of `entry` here, or waits for the thread that does.
/// After [`ask`], so that the create is not put off.
///
/// # Safety
/// As [`pipeline_of`].
unsafe fn create_here(entry: usize, facts: &Facts) {
    // SAFETY: the title's own create, which it runs on the asking thread itself
    // for a request that cannot wait; its entry is detoured into `decide`.
    let create = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> u64>(facts.create) };
    create(entry);
    // SAFETY: by contract.
    if unsafe { pipeline_of(entry, facts) } == 0 {
        refused(DONE_NULL, entry);
    }
}

/// The draw setup of `context` has applied an entry without a pipeline. Answers
/// the pipeline if there is one after all, and stores it where the draws test
/// for it, as the title did with what it read.
pub(super) extern "system" fn missing(context: usize) -> usize {
    let facts = facts();
    let field = |at: usize| std::ptr::with_exposed_provenance_mut::<usize>(context + at);
    // SAFETY: the title's live draw context, on its one recording thread; it
    // stored the entry just before, and read its pipeline.
    unsafe {
        let entry = field(facts.applied_entry).read();
        let done = match ask(entry) {
            _ if field(facts.portrait).cast::<u8>().read() == 1 => {
                timed!(super::PORTRAIT, create_here(entry, facts));
                true
            }
            Want::Make => {
                timed!(super::WANTED, create_here(entry, facts));
                true
            }
            Want::Done => true,
            Want::Coming => false,
        };
        let pipeline = pipeline_of(entry, facts);
        if pipeline != 0 {
            field(facts.context_pipeline).write(pipeline);
        } else if done {
            refused(DONE_NULL, entry);
        } else {
            count!(super::MISSING);
        }
        pipeline
    }
}

/// The body of the portrait's loop: the entry it waits for is created.
pub(super) extern "system" fn portrait_wait(context: usize) {
    let facts = facts();
    // SAFETY: as in `missing`; the loop reads the same field.
    unsafe {
        let entry = std::ptr::with_exposed_provenance::<usize>(context + facts.requested_entry).read();
        ask(entry);
        timed!(super::PORTRAIT, create_here(entry, facts));
    }
}
