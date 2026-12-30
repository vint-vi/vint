use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::perf::Heartbeat;

/// The function a stalled thread sleeps in: the watchdog must name it.
#[inline(never)]
fn stall_marker(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
    std::hint::black_box(ms);
}

/// A thread that sleeps `ms` inside [`stall_marker`]; answers its OS id
/// once it is inside, and the flag it raises when it returns.
fn sleeper(ms: u64) -> (u32, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let tid = Arc::new(AtomicU32::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let (t, d) = (tid.clone(), done.clone());
    let join = std::thread::spawn(move || {
        // SAFETY: no arguments.
        t.store(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }, Ordering::Release);
        stall_marker(ms);
        d.store(true, Ordering::Release);
    });
    while tid.load(Ordering::Acquire) == 0 {
        std::thread::yield_now();
    }
    // Let it reach the sleep.
    std::thread::sleep(Duration::from_millis(30));
    (tid.load(Ordering::Acquire), done, join)
}

fn in_marker(pc: usize) -> bool {
    let start = stall_marker as *const () as usize;
    pc > start && pc < start + 0x400
}

#[test]
fn a_stall_samples_then_ends_with_its_duration() {
    let config = StallConfig { early: None, ..StallConfig::default() };
    let mut d = Detector::new(&config);
    let ms = |n: u64| n * 1_000_000;
    assert_eq!(d.poll(ms(0), 0), Action::Nothing, "no present yet: boot is no stall");
    assert_eq!(d.poll(ms(500), 0), Action::Nothing);
    assert_eq!(d.poll(ms(1000), 1), Action::Nothing);
    assert_eq!(d.poll(ms(1100), 1), Action::Nothing, "at the threshold, not past it");
    assert_eq!(d.poll(ms(1101), 1), Action::Sample { stall: 1, index: 0, stalled_ns: ms(101) });
    assert_eq!(d.poll(ms(1140), 1), Action::Nothing, "the next sample waits its interval");
    assert_eq!(d.poll(ms(1151), 1), Action::Sample { stall: 1, index: 1, stalled_ns: ms(151) });
    assert_eq!(d.poll(ms(1300), 2), Action::End { stall: 1, since_ns: ms(1000), duration_ns: ms(300), samples: 2 });
    assert_eq!(d.poll(ms(1350), 3), Action::Nothing);
    assert_eq!(d.poll(ms(1460), 3), Action::Sample { stall: 2, index: 0, stalled_ns: ms(110) });
}

#[test]
fn a_long_stall_stops_sampling_at_the_cap() {
    let config = StallConfig { max_samples: 2, early: None, ..StallConfig::default() };
    let mut d = Detector::new(&config);
    let ms = |n: u64| n * 1_000_000;
    d.poll(0, 1);
    assert!(matches!(d.poll(ms(101), 1), Action::Sample { index: 0, .. }));
    assert!(matches!(d.poll(ms(151), 1), Action::Sample { index: 1, .. }));
    assert_eq!(d.poll(ms(2000), 1), Action::Nothing);
    assert_eq!(d.poll(ms(3000), 2), Action::End { stall: 1, since_ns: 0, duration_ns: ms(3000), samples: 2 });
}

#[test]
fn a_late_frame_gets_one_small_sample_and_its_duration() {
    let mut d = Detector::new(&StallConfig::default());
    let ms = |n: u64| n * 1_000_000;
    d.poll(ms(1000), 1);
    assert_eq!(d.poll(ms(1040), 1), Action::Nothing, "at 40 ms, not past it");
    assert_eq!(d.poll(ms(1045), 1), Action::Early { early: 1, stalled_ns: ms(45) });
    assert_eq!(d.poll(ms(1060), 1), Action::Nothing, "one small sample a frame");
    assert_eq!(d.poll(ms(1070), 2), Action::Late { early: 1, since_ns: ms(1000), duration_ns: ms(70) });
    assert_eq!(d.poll(ms(1090), 3), Action::Nothing, "a frame in time says nothing");
    // A late frame that becomes a stall ends as the stall, not as a late frame.
    assert_eq!(d.poll(ms(1135), 3), Action::Early { early: 2, stalled_ns: ms(45) });
    assert_eq!(d.poll(ms(1195), 3), Action::Sample { stall: 1, index: 0, stalled_ns: ms(105) });
    assert_eq!(d.poll(ms(1200), 4), Action::End { stall: 1, since_ns: ms(1090), duration_ns: ms(110), samples: 1 });
    // A reading that comes after the threshold: the pass alone.
    assert_eq!(d.poll(ms(1320), 4), Action::Sample { stall: 2, index: 0, stalled_ns: ms(120) });
    assert_eq!(d.poll(ms(1330), 5), Action::End { stall: 2, since_ns: ms(1200), duration_ns: ms(130), samples: 1 });
    assert_eq!(d.poll(ms(1340), 6), Action::Nothing, "the stall's frame left no small sample behind");
}

#[test]
fn the_small_samples_stop_at_their_cap() {
    let mut d = Detector::new(&StallConfig { max_early: 1, ..StallConfig::default() });
    let ms = |n: u64| n * 1_000_000;
    d.poll(0, 1);
    assert!(matches!(d.poll(ms(50), 1), Action::Early { early: 1, .. }));
    assert!(matches!(d.poll(ms(60), 2), Action::Late { early: 1, .. }));
    assert_eq!(d.poll(ms(120), 2), Action::Nothing, "the cap is reached");
    assert_eq!(d.poll(ms(130), 3), Action::Nothing);
    assert!(matches!(d.poll(ms(240), 3), Action::Sample { stall: 1, .. }), "the stalls go on");
}

#[test]
fn the_rows_of_a_late_frame_keep_the_columns() {
    let thread = ThreadSample { tid: 7, name: "render".into(), ..Default::default() };
    let early = early_row(3, 12.5, 45.0, &thread, "begin", "title+0x1", "a < b", "as=render phase=in(x)+44.0ms");
    let fields: Vec<&str> = early.trim_end().split('\t').collect();
    assert_eq!(fields.len(), HEADER.trim_end().split('\t').count());
    assert_eq!((fields[0], fields[1], fields[4], fields[5], fields[12], fields[13]), ("early", "3", "45.0", "7", "as=render phase=in(x)+44.0ms", "a < b"));
    let late = late_row(3, 12.455, 70.04);
    let fields: Vec<&str> = late.trim_end().split('\t').collect();
    assert_eq!(fields.len(), HEADER.trim_end().split('\t').count());
    assert_eq!((fields[0], fields[1], fields[3], fields[4]), ("late", "3", "12.455", "70.0"));
}

#[test]
fn a_thread_without_a_title_role_has_nothing_to_say() {
    assert_eq!(doing(u32::MAX, 0, 1.0), "");
    let beat = Heartbeat { presents: 1, present_thread: 7, begin_thread: 8 };
    let threads = frame_threads(&beat);
    assert!(threads.ends_with(&[8, 7]), "{threads:?}");
    assert_eq!(frame_threads(&Heartbeat { presents: 1, present_thread: 9, begin_thread: 9 }).iter().filter(|t| **t == 9).count(), 1);
    assert!(!frame_threads(&Heartbeat::default()).contains(&0));
}

#[test]
fn roles_and_wait_names() {
    let beat = Heartbeat { presents: 1, present_thread: 7, begin_thread: 8 };
    assert_eq!(role(7, &beat, "x", "enginehook.exe"), "present");
    assert_eq!(role(8, &beat, "x", "enginehook.exe"), "begin");
    assert_eq!(role(9, &Heartbeat { presents: 1, present_thread: 9, begin_thread: 9 }, "x", ""), "frame");
    assert_eq!(role(1, &beat, "title+0x2215ea0 va=0x142215ea0", "enginehook.exe"), "title");
    assert_eq!(role(1, &beat, "enginehook.exe+0x10", "enginehook.exe"), "host");
    assert_eq!(role(1, &beat, "amdxc64.dll+0x10", "enginehook.exe"), "other");
    assert_eq!(wait_name(37), "WrAlertByThreadId");
    assert_eq!(wait_name(6), "UserRequest");
    assert_eq!(wait_name(99), "?");
    assert_eq!(state_name(5), "waiting");
}

#[test]
fn the_process_list_gives_each_thread_its_state() {
    let mut buffer = vec![0u8; 0x100 + 2 * 0x50 + 0x100];
    let put32 = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let put64 = |b: &mut Vec<u8>, at: usize, v: u64| b[at..at + 8].copy_from_slice(&v.to_le_bytes());
    // A first process (another pid) pointing at ours.
    put32(&mut buffer, 0, 0x100 + 2 * 0x50);
    put64(&mut buffer, 0x50, 99);
    let ours = 0x100 + 2 * 0x50;
    put64(&mut buffer, ours + 0x50, 42);
    put32(&mut buffer, ours + 4, 0);
    assert!(capture::threads_of(&buffer, 42).is_empty());
    // Ours first, with two threads.
    let mut buffer = vec![0u8; 0x100 + 2 * 0x50];
    put64(&mut buffer, 0x50, 42);
    put32(&mut buffer, 4, 2);
    for (n, (tid, cs, state, wait)) in [(11u64, 5u32, 5u32, 37u32), (12, 9, 2, 0)].into_iter().enumerate() {
        let r = 0x100 + n * 0x50;
        put64(&mut buffer, r + 0x30, tid);
        put32(&mut buffer, r + 0x40, cs);
        put32(&mut buffer, r + 0x44, state);
        put32(&mut buffer, r + 0x48, wait);
    }
    let found = capture::threads_of(&buffer, 42);
    assert_eq!(found, vec![
        (11, capture::Sched { state: 5, wait: 37, switches: 5 }),
        (12, capture::Sched { state: 2, wait: 0, switches: 9 }),
    ]);
}

#[test]
fn the_process_list_gives_the_hard_faults() {
    let mut buffer = vec![0u8; 0x200];
    buffer[0x50] = 99;
    buffer[..4].copy_from_slice(&0x100u32.to_le_bytes());
    buffer[0x100 + 0x50] = 42;
    buffer[0x100 + 0x10..0x100 + 0x14].copy_from_slice(&1234u32.to_le_bytes());
    assert_eq!(capture::hard_faults_of(&buffer, 42), Some(1234));
    assert_eq!(capture::hard_faults_of(&buffer, 7), None);
    assert!(Sampler::new().hard_faults().is_some(), "this process is in the list");
}

#[test]
fn a_stall_line_tells_its_causes_apart() {
    let mut causes = Causes { late: Duration::from_millis(3), pass: Duration::from_millis(251), faults: Some(8), held: None };
    assert_eq!(causes.line(2), "watchdog-late=3ms longest-pass=251ms hard-faults=8");
    causes.held = Some((Duration::from_millis(240), 7, "ntdll.dll+0x1 < amdxc64.dll+0x2 < title+0x3".into()));
    assert!(causes.line(2).ends_with(" kernel-call-thread=7 for 240ms: ntdll.dll+0x1 < amdxc64.dll+0x2"), "{}", causes.line(2));
}

#[test]
fn a_sleeping_thread_is_walked_into_its_function() {
    let (tid, done, join) = sleeper(400);
    let mut sampler = Sampler::new();
    let stack = sampler.stack(tid, 24);
    assert!(!done.load(Ordering::Acquire), "the thread was still asleep");
    assert!(stack.frames.len() >= 3, "walk too short: {stack:?}");
    assert!(stack.frames.iter().any(|pc| in_marker(*pc)), "no frame in stall_marker: {stack:?}");
    join.join().unwrap();
}

#[test]
fn the_small_sample_takes_the_asked_threads_first_and_once() {
    let (tid, done, join) = sleeper(400);
    let mut sampler = Sampler::new();
    let began = std::time::Instant::now();
    let few = sampler.sample_of(&[0, tid, tid, u32::MAX - 3], 64);
    let took = began.elapsed();
    assert_eq!(few.iter().map(|t| t.tid).collect::<Vec<_>>(), vec![tid], "not the id 0, not twice, not a thread that is gone");
    assert!(few[0].stack.frames.iter().any(|pc| in_marker(*pc)), "{:?}", few[0].stack);
    assert_eq!(few[0].sched.map(|s| s.state), Some(5), "the scheduler record is read after the stack");
    println!("small sample of one thread: {:.2} ms", took.as_secs_f64() * 1e3);
    let all = sampler.sample(8, &[tid]);
    assert_eq!(all[0].tid, tid, "a pass starts with the asked threads");
    assert_eq!(all.iter().filter(|t| t.tid == tid).count(), 1);
    assert!(all.len() > 1, "and goes on with the others");
    assert!(!done.load(Ordering::Acquire), "the thread was still asleep");
    join.join().unwrap();
}

#[test]
fn the_watchdog_reports_the_stalled_function() {
    let (tid, done, join) = sleeper(400);
    let config = StallConfig { max_samples: 3, ..StallConfig::default() };
    let stop = AtomicBool::new(false);
    let lines = Mutex::new(Vec::<String>::new());
    let mut out = Vec::<u8>::new();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let beat = || Heartbeat {
                presents: if done.load(Ordering::Acquire) { 2 } else { 1 },
                present_thread: tid,
                begin_thread: tid,
            };
            let emit = |line: &str| lines.lock().unwrap().push(line.to_string());
            watch(&config, &beat, &mut out, |_| None, &stop, &emit);
        });
        while !done.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(50));
        stop.store(true, Ordering::Release);
    });
    join.join().unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with(HEADER), "{text}");
    let rows: Vec<Vec<&str>> = text.lines().skip(1).map(|l| l.split('\t').collect()).collect();
    let tid_text = tid.to_string();
    let mine: Vec<&Vec<&str>> = rows.iter().filter(|r| r[0] == "sample" && r[5] == tid_text).collect();
    assert!(!mine.is_empty(), "no sample of the stalled thread:\n{text}");
    assert_eq!(mine[0][6], "frame");
    assert_eq!(mine[0][9], "waiting", "{:?}", mine[0]);
    // `std::thread::sleep` waits on a high-resolution timer (a handle
    // wait) or in `Sleep`, by Windows version.
    assert!(matches!(mine[0][10], "UserRequest" | "DelayExecution"), "{:?}", mine[0]);
    assert!(mine[0][13].contains("stall_marker"), "the stalled function is not named: {}", mine[0][13]);
    assert!(mine.iter().skip(1).all(|r| r[13] == "="), "later samples repeat the same stack as `=`");
    let early: Vec<&Vec<&str>> = rows.iter().filter(|r| r[0] == "early" && r[5] == tid_text).collect();
    // The frames after the stall never come here: the gap that follows gets its own.
    assert!(!early.is_empty() && early[0][1] == "1", "a small sample of the frame thread before the pass:\n{text}");
    assert!(early[0][13].contains("stall_marker"), "{}", early[0][13]);
    let (before, at): (f64, f64) = (early[0][4].parse().unwrap(), mine[0][4].parse().unwrap());
    assert!(before > 40.0 && before < at, "small sample at {before} ms, pass at {at} ms");
    assert!(rows.iter().all(|r| r[0] != "late"), "a stall is not a late frame:\n{text}");
    let end: Vec<&Vec<&str>> = rows.iter().filter(|r| r[0] == "end").collect();
    assert_eq!(end.len(), 1, "{text}");
    let ms: f64 = end[0][4].parse().unwrap();
    assert!(ms > 100.0, "duration {ms}");
    let lines = lines.lock().unwrap();
    assert!(lines.iter().any(|l| l.starts_with("stall #1 ") && l.contains(&format!("frame-thread={tid}")) && l.contains("watchdog-late=")), "{lines:?}");
    assert!(lines.iter().any(|l| l.starts_with("stall #1 before it, at ") && l.contains(&format!("[{tid} frame waiting"))), "{lines:?}");
}

#[test]
fn a_sample_note_joins_the_thread_note_in_one_field() {
    let mut thread = ThreadSample { tid: 7, name: "w".into(), ..Default::default() };
    let note_of = |row: &str| row.trim_end().split('\t').nth(12).unwrap_or_default().to_string();
    assert_eq!(note_of(&sample_row(1, 0, 0.0, 1.0, &thread, "other", "-", None, "f", "")), "-");
    assert_eq!(note_of(&sample_row(1, 0, 0.0, 1.0, &thread, "other", "-", None, "f", "pso in_flight=1")), "pso in_flight=1");
    thread.stack.held = Duration::from_millis(240);
    assert_eq!(note_of(&sample_row(1, 0, 0.0, 1.0, &thread, "other", "-", None, "f", "pso in_flight=1")), "held_ms=240 pso in_flight=1");
    thread.stack.held = Duration::from_millis(1);
    thread.stack.note = "no-teb";
    assert_eq!(note_of(&sample_row(1, 0, 0.0, 1.0, &thread, "other", "-", None, "f", "pso in_flight=1")), "no-teb pso in_flight=1");
    assert_eq!(note_of(&sample_row(1, 0, 0.0, 1.0, &thread, "other", "-", None, "f", "")), "no-teb");
}
