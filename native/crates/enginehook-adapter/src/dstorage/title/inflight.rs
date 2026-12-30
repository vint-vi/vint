//! The DirectStorage work in flight, for the `load-stalled` stop
//! ([`enginehook_contract::pending`]): the requests, statuses and marks of
//! stored loads enqueued on a queue and not submitted, the batch a `Submit` is
//! running, and the status slots the engine polls that are not complete
//! (not landed, or behind the proof of their loads).
//!
//! Cost on the request path: none. The queues and status arrays are listed
//! once at creation and removed at their last release (rare); a batch stores
//! its first-enqueue time and `Submit` two relaxed words. The walk below
//! runs only on the watchdog thread, after the load signals were idle for its
//! limit, and never blocks on a queue lock a title thread holds (`try_lock`;
//! a held lock is named).

use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use enginehook_contract::pending::{Source, register};
use enginehook_contract::proof::Proof;

use super::com::{Command, Queue, Status, passed_seen};
use super::status_word::State;
use super::request::Codec;

/// Queues and status arrays alive (object addresses). An entry is removed
/// under this lock before its object is freed, so the walk, which holds it,
/// never reads a freed object.
static QUEUES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static STATUSES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Items listed per queue / per status array, and lines over all.
const PER_OBJECT: usize = 16;
const LINES: usize = 96;

pub(super) fn add_queue(queue: *const Queue) {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).push(queue as usize);
}

pub(super) fn remove_queue(queue: *const Queue) {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner()).retain(|&q| q != queue as usize);
}

pub(super) fn add_status(status: *const Status) {
    STATUSES.lock().unwrap_or_else(|e| e.into_inner()).push(status as usize);
}

pub(super) fn remove_status(status: *const Status) {
    STATUSES.lock().unwrap_or_else(|e| e.into_inner()).retain(|&s| s != status as usize);
}

/// Registers the DirectStorage source with the watchdog (once, at install).
pub fn register_pending() {
    register(Source { name: "dstorage", count, render });
}

/// Whether a status slot is still owed: enqueued and not landed,
/// or landed behind a proof its producers have not passed.
fn slot_owed(status: &Status, index: usize, passed: Option<Proof>) -> bool {
    match status.slots[index].state() {
        State::Complete => false,
        State::Unlanded => true,
        State::Landed(proof) => passed.is_none_or(|done| !done.covers(&proof)),
    }
}

fn count() -> u64 {
    let mut n = 0u64;
    for &q in QUEUES.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: listed, so alive (removed under this lock before drop).
        let queue = unsafe { &*(q as *const Queue) };
        n += queue.running.load(Ordering::Relaxed);
        n += queued_commands(queue);
        // A lock held by a title thread is a pending batch too.
        n += queue.pending.try_lock().map_or(1, |p| p.commands.len() as u64);
    }
    let passed = passed_seen();
    for &s in STATUSES.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: as above.
        let status = unsafe { &*(s as *const Status) };
        n += (0..status.slots.len()).filter(|&i| slot_owed(status, i, passed)).count() as u64;
    }
    n
}

/// Commands of submitted batches the queue's worker has not started (a held
/// lock counts as one).
fn queued_commands(queue: &Queue) -> u64 {
    queue.worker.get().map_or(0, |w| w.state.try_lock().map_or(1, |s| s.batches.iter().map(|b| b.commands.len() as u64).sum()))
}

fn codec_name(codec: Codec) -> (&'static str, u8) {
    match codec {
        Codec::Plain => ("plain", 0),
        Codec::Zlib => ("zlib", 0),
        Codec::Bcpack { bc } => ("bcpack", bc),
        Codec::ZlibBcpack { bc } => ("zlib-bcpack", bc),
        Codec::Lz4 => ("lz4", 0),
    }
}

/// The queue's name as the engine described it (static engine data), bounded.
fn queue_name(queue: &Queue) -> String {
    let name = queue.desc.name;
    if name.is_null() {
        return "-".to_owned();
    }
    // SAFETY: the engine's NUL-terminated static name (`DSTORAGE_QUEUE_DESC`),
    // read up to 64 bytes.
    let bytes: Vec<u8> = (0..64).map(|i| unsafe { *name.add(i) }).take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn render_command(lead: &str, command: &Command, out: &mut String) {
    match *command {
        Command::Read { read, file } => {
            let (codec, bc) = codec_name(read.codec);
            // SAFETY: the command's own reference keeps the file alive.
            let identity = unsafe { &*file }.identity();
            let _ = writeln!(
                out,
                "{lead}read file={identity:#x} offset={:#x} size={} codec={codec} bc={bc} destination={:#x} destination_size={}",
                read.offset, read.source_size, read.destination as usize, read.destination_size
            );
        }
        Command::Status { status, index } => {
            let _ = writeln!(out, "{lead}status array={:#x} index={index}", status as usize);
        }
        Command::Loaded { proof } => {
            let _ = writeln!(out, "{lead}stored loads: {proof}");
        }
    }
}

fn render(lead: &str, out: &mut String) {
    let now = enginehook_contract::progress::now_ms();
    let start = out.len();
    let full = |out: &String| out[start..].lines().count() >= LINES;
    for &q in QUEUES.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: listed, so alive.
        let queue = unsafe { &*(q as *const Queue) };
        let name = queue_name(queue);
        let closed = queue.closed.load(Ordering::Relaxed);
        let running = queue.running.load(Ordering::Relaxed);
        if running != 0 {
            let since = now.saturating_sub(queue.running_ms.load(Ordering::Relaxed));
            let _ = writeln!(out, "{lead}queue {q:#x} \"{name}\": worker running a batch of {running} command(s) for {since} ms (the dstorage-queue thread's stack is in the thread report)");
        }
        let queued = queued_commands(queue);
        if queued != 0 {
            let _ = writeln!(out, "{lead}queue {q:#x} \"{name}\": {queued} command(s) submitted, waiting for the worker");
        }
        let Ok(pending) = queue.pending.try_lock() else {
            let _ = writeln!(out, "{lead}queue {q:#x} \"{name}\": enqueue lock held by a title thread (batch not readable)");
            continue;
        };
        if pending.commands.is_empty() {
            continue;
        }
        let age = now.saturating_sub(pending.first_ms);
        let _ = writeln!(
            out,
            "{lead}queue {q:#x} \"{name}\" capacity={} closed={closed}: {} command(s) ({} title entries) enqueued, never submitted, oldest {age} ms ago",
            queue.desc.capacity,
            pending.commands.len(),
            pending.entries
        );
        for command in pending.commands.iter().take(PER_OBJECT) {
            render_command(&format!("{lead}  "), command, out);
        }
        if full(out) {
            let _ = writeln!(out, "{lead}(more not listed)");
            return;
        }
    }
    let passed = passed_seen();
    for &s in STATUSES.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        // SAFETY: listed, so alive.
        let status = unsafe { &*(s as *const Status) };
        let owed: Vec<usize> = (0..status.slots.len()).filter(|&i| slot_owed(status, i, passed)).collect();
        if owed.is_empty() {
            continue;
        }
        let _ = writeln!(out, "{lead}status array {s:#x}: {} slot(s) the engine polls are not complete", owed.len());
        for &i in owed.iter().take(PER_OBJECT) {
            match status.slots[i].state() {
                // Completed between the two reads: nothing owed any more.
                State::Complete => {}
                State::Unlanded => {
                    let _ = writeln!(out, "{lead}  index={i}: not landed (its batch was not submitted or is running)");
                }
                State::Landed(proof) => {
                    let done = passed.map_or("unknown".to_owned(), |p| p.to_string());
                    let _ = writeln!(out, "{lead}  index={i}: landed, waits for {proof}; passed: {done}");
                }
            }
        }
        if full(out) {
            let _ = writeln!(out, "{lead}(more not listed)");
            return;
        }
    }
}

#[cfg(test)]
#[path = "tests_inflight.rs"]
mod tests;
