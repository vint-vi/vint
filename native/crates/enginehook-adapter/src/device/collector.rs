//! The book's collector thread: `ResourceBook::collect` off the present path.
//!
//! The present (`frame_presented`) only asks for a collect and returns. One
//! background thread runs it: the book's retirement decision is unchanged
//! (copy and queue clocks passed, sole owner, generation bumped under the
//! shard's lock), only the thread that runs it moved. The native destroys
//! still go from there to the release thread (`enginehook_d3d12::resource::
//! release`), as a PC title frees deferred resources off its render thread.
//!
//! Asks coalesce: presents that arrive while a collect runs give one more
//! collect, not one per present (a collect is O(retired), so one late pass
//! frees what several would have). A dead collector thread is the named stop
//! `frame-collector-gone`: there is no second way to retire.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_telemetry::{count, counters, timed};

use super::DeviceOwner;

counters! {
    // A present asked for a collect (units: 1 when one was already pending).
    pub COLLECT_ASKED = "frame/collector/asked";
    // One collect on the collector thread, timed (`frame/boundary/collected`
    // counts the entries it freed).
    pub COLLECT_RUN = "frame/collector/run";
}

/// The collector thread could not be started.
pub const COLLECTOR_SPAWN: Refusal = Refusal::new("frame-collector-spawn");
/// The collector thread ended: nothing retires the released resources.
pub const COLLECTOR_GONE: Refusal = Refusal::new("frame-collector-gone");

struct Collector {
    pending: AtomicBool,
    thread: JoinHandle<()>,
}

static COLLECTOR: OnceLock<Collector> = OnceLock::new();

/// Starts the collector for `owner` (once per process, at install).
pub(super) fn start(owner: &'static DeviceOwner) -> Result<(), Refusal> {
    if COLLECTOR.get().is_some() {
        return Ok(());
    }
    let thread = std::thread::Builder::new()
        .name("enginehook-collect".to_owned())
        .spawn(move || run(owner))
        .map_err(|_| COLLECTOR_SPAWN)?;
    COLLECTOR.set(Collector { pending: AtomicBool::new(false), thread }).map_err(|_| COLLECTOR_SPAWN)
}

/// Asks for one collect and returns at once (the present path).
pub(super) fn ask(seam: &'static str) {
    let Some(c) = COLLECTOR.get() else {
        stop(seam, COLLECTOR_GONE);
    };
    if c.thread.is_finished() {
        stop(seam, COLLECTOR_GONE);
    }
    let _was = c.pending.swap(true, Ordering::Release);
    count!(COLLECT_ASKED, u64::from(_was));
    c.thread.thread().unpark();
}

fn run(owner: &'static DeviceOwner) {
    // A collect takes locks title threads wait on (the book's shards, the
    // recycle shelf): off their processors they do not preempt it holding one.
    let _ = enginehook_d3d12::workers::place_current(enginehook_d3d12::workers::Work::Waited);
    let pending = || &COLLECTOR.get().expect("set right after the spawn").pending;
    let mut looked = None;
    loop {
        // `start` sets the static right after the spawn: wait for it.
        if COLLECTOR.get().is_none() || !pending().swap(false, Ordering::Acquire) {
            std::thread::park();
            continue;
        }
        let _freed = timed!(COLLECT_RUN, owner.book().collect());
        count!(super::frame::FRAME_COLLECTED, _freed);
        crate::dstorage::textures::ahead::release_unused(owner, &mut looked);
        crate::dstorage::retention::bound_retained(owner);
    }
}
