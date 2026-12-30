//! Every thread at a stall: which ones burn CPU (a spin) and which ones sit
//! blocked (a wait), with their stacks. Registered with the watchdog
//! (`enginehook_contract::watchdog::set_thread_report`); runs once, at the
//! stall, on the watchdog's thread.
//!
//! CPU time is read twice, [`SPAN`] apart (`GetThreadTimes`, no
//! suspension). Then each thread is suspended only for the context and stack
//! copy (`stacks::frames_of`, which allocates nothing while the thread is
//! held) and unwound from the copy. Threads with the same stack (an idle
//! worker pool) are printed once with their ids. Bounded: [`GROUPS_MOST`]
//! groups of at most [`FRAMES_MOST`] frames, busiest first.

use std::fmt::Write as _;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetThreadTimes, OpenThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::report::crash::locate;
use crate::report::stacks::{frames_of, name_of, other_threads, start_of};

/// The CPU-time sample span.
const SPAN: std::time::Duration = std::time::Duration::from_secs(3);
/// Frames printed per stack.
const FRAMES_MOST: usize = 14;
/// Distinct stacks printed.
const GROUPS_MOST: usize = 48;

/// Registers the report with the watchdog. Call once, before the title runs.
pub fn register_stall_report() {
    enginehook_contract::watchdog::set_thread_report(report);
}

fn cpu_100ns(thread: HANDLE) -> u64 {
    let mut t: [FILETIME; 4] = unsafe { std::mem::zeroed() };
    let [a, b, c, d] = &mut t;
    // SAFETY: a thread handle with query access; four writable FILETIMEs.
    if unsafe { GetThreadTimes(thread, a, b, c, d) } == 0 {
        return 0;
    }
    let of = |f: &FILETIME| u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime);
    of(&t[2]) + of(&t[3])
}

struct Seen {
    id: u32,
    name: String,
    start: usize,
    cpu_ms: u64,
    frames: Vec<u64>,
}

/// One thread's busy share, as text: `cpu 2950 ms of 3000 (spinning)`.
pub(crate) fn busy_text(cpu_ms: u64, span_ms: u64) -> String {
    let what = if cpu_ms * 10 >= span_ms * 8 {
        "spinning or computing"
    } else if cpu_ms * 10 >= span_ms {
        "partly busy"
    } else {
        "blocked or idle"
    };
    format!("cpu {cpu_ms} ms of {span_ms} ({what})")
}

fn report(out: &mut String) {
    let ids = other_threads();
    let open = |id| unsafe {
        OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id)
    };
    let handles: Vec<(u32, HANDLE)> = ids.into_iter().map(|id| (id, open(id))).filter(|(_, h)| !h.is_null()).collect();
    let before: Vec<u64> = handles.iter().map(|(_, h)| cpu_100ns(*h)).collect();
    let started = std::time::Instant::now();
    std::thread::sleep(SPAN);
    let span_ms = started.elapsed().as_millis() as u64;
    let mut seen: Vec<Seen> = Vec::with_capacity(handles.len());
    for ((id, handle), before) in handles.iter().zip(before) {
        let cpu_ms = cpu_100ns(*handle).saturating_sub(before) / 10_000;
        let (mut frames, _) = frames_of(*handle);
        frames.truncate(FRAMES_MOST);
        seen.push(Seen { id: *id, name: name_of(*handle), start: start_of(*handle), cpu_ms, frames });
        // SAFETY: opened above, closed once.
        unsafe { CloseHandle(*handle) };
    }
    seen.sort_by(|a, b| b.cpu_ms.cmp(&a.cpu_ms).then(a.frames.cmp(&b.frames)));
    let _ = writeln!(out, "threads: {} (busiest first; same stack printed once)", seen.len());
    let mut groups: Vec<(Seen, Vec<u32>)> = Vec::new();
    for s in seen {
        // Only quiet threads are grouped: a busy one is always shown alone.
        match groups.iter_mut().find(|(g, _)| g.cpu_ms * 10 < span_ms && s.cpu_ms * 10 < span_ms && g.frames == s.frames) {
            Some((_, more)) => more.push(s.id),
            None => groups.push((s, Vec::new())),
        }
    }
    let total = groups.len();
    for (s, more) in groups.into_iter().take(GROUPS_MOST) {
        let also = if more.is_empty() {
            String::new()
        } else {
            let ids: Vec<String> = more.iter().map(u32::to_string).collect();
            format!(" (+{} with the same stack: {})", more.len(), ids.join(","))
        };
        let _ = writeln!(
            out,
            "thread {} \"{}\" start {} {}{also}",
            s.id,
            s.name,
            locate(s.start),
            busy_text(s.cpu_ms, span_ms)
        );
        for (i, pc) in s.frames.iter().enumerate() {
            let _ = writeln!(out, "  #{i:<2} {}", locate(*pc as usize));
        }
    }
    if total > GROUPS_MOST {
        let _ = writeln!(out, "({} more distinct stacks not printed)", total - GROUPS_MOST);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn busy_text_tells_a_spin_from_a_wait() {
        assert_eq!(super::busy_text(2950, 3000), "cpu 2950 ms of 3000 (spinning or computing)");
        assert_eq!(super::busy_text(600, 3000), "cpu 600 ms of 3000 (partly busy)");
        assert_eq!(super::busy_text(3, 3000), "cpu 3 ms of 3000 (blocked or idle)");
    }

    #[test]
    fn the_report_lists_a_parked_thread() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let parked = std::thread::Builder::new().name("parked-for-test".into()).spawn(move || rx.recv().ok()).unwrap();
        let mut out = String::new();
        super::report(&mut out);
        tx.send(()).unwrap();
        parked.join().unwrap();
        assert!(out.starts_with("threads: "), "{out}");
        assert!(out.contains("blocked or idle"), "{out}");
    }
}
