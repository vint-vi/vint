#[test]
fn a_scope_and_a_wake_up_can_always_be_written() {
    let _work = super::work("test/work", 1);
    let _wait = super::waiting(super::On::Thread, "test/wait", 2);
    super::released(2);
    super::fence_signal("direct", 3, 4);
    super::queue_wait("direct", 3, 4);
    let _fence = super::fence_waiting("test/fence", 3, 4);
    super::gpu("direct", 0, 1);
    #[cfg(not(feature = "enabled"))]
    {
        assert_eq!(size_of::<super::Scope>(), 0);
        assert_eq!(super::import("SetEvent", 77), 77);
    }
}

/// Keeps the calling thread on processor `on`, or on the one it is on, and
/// answers which: the clock readings of one processor always go forward, those
/// of two may be seconds apart on a virtual machine.
#[cfg(all(feature = "enabled", windows))]
fn stay_on(on: Option<u32>) -> u32 {
    use windows_sys::Win32::System::Threading::{GetCurrentProcessorNumber, GetCurrentThread, SetThreadAffinityMask};
    // SAFETY: the calling thread's pseudo handle; the calls take no pointer.
    unsafe {
        let on = on.unwrap_or_else(|| GetCurrentProcessorNumber());
        assert_ne!(SetThreadAffinityMask(GetCurrentThread(), 1 << on), 0);
        on
    }
}

/// Made-up timelines; one tick is a microsecond, a millisecond 1000.
#[cfg(feature = "enabled")]
mod chain {
    use super::super::chain::{Busy, Cause, Event, Frame, Kind, NO_CPU, Segment, Thread, remainder, union, walk};
    use super::super::text::{Hitch, Look, Machine};
    use super::super::is_late;
    use enginehook_contract::late::usual;

    const MAIN: u32 = 1;
    const RENDER: u32 = 2;
    const JOB: u32 = 3;
    const FRAME: Frame = Frame { frame: 9, begin: 100_000, end: 140_000, tid: RENDER };

    fn event(kind: Kind, name: &'static str, object: u64, start: u64, end: u64) -> Event {
        Event { kind, name, object, value: 0, start, end, cycles: 0, cpu: NO_CPU }
    }

    /// A thread whose CPU readings say it ran whenever no event is recorded.
    fn thread(tid: u32, mut events: Vec<Event>) -> Thread {
        for at in [90_000, 150_000] {
            events.push(event(Kind::Mark, "", 0, at, at));
        }
        events.sort_by_key(|e| e.end);
        for i in 0..events.len() {
            let to = events[i].end;
            let asleep = union(events.iter().filter(|e| e.kind.is_wait() && e.end <= to).map(|e| (e.start, e.end)).collect());
            if !matches!(events[i].kind, Kind::Signal | Kind::FenceSignal) {
                events[i].cycles = to - asleep;
            }
        }
        Thread { tid, events, lapped: 0 }
    }

    fn causes(segments: &[Segment]) -> Vec<(u32, Cause, u64)> {
        segments.iter().map(|s| (s.tid, s.cause, s.ticks())).collect()
    }

    /// The segments follow each other over the whole frame.
    fn check(segments: &[Segment], frame: &Frame) {
        assert_eq!(segments.first().map(|s| s.begin), Some(frame.begin));
        assert_eq!(segments.last().map(|s| s.end), Some(frame.end));
        assert!(segments.windows(2).all(|w| w[0].end == w[1].begin), "{segments:?}");
        assert_eq!(segments.iter().map(Segment::ticks).sum::<u64>(), frame.end - frame.begin);
    }

    fn run(threads: &[Thread], gpu: &[Busy]) -> Vec<Segment> {
        let segments = walk(threads, &FRAME, gpu);
        check(&segments, &FRAME);
        segments
    }

    #[test]
    fn a_wait_leads_to_the_thread_that_ended_it() {
        // Render waited for main, main waited for a job that built a pipeline.
        let threads = [
            thread(RENDER, vec![event(Kind::Wait, "w", 7, 101_000, 135_000)]),
            thread(MAIN, vec![event(Kind::Wait, "w", 8, 102_000, 130_000), event(Kind::Signal, "", 7, 134_990, 134_990)]),
            thread(JOB, vec![event(Kind::Span, "pipeline/driver-graphics", 0xabc, 105_000, 129_000), event(Kind::Signal, "", 8, 129_900, 129_900)]),
        ];
        let segments = run(&threads, &[]);
        assert_eq!(
            causes(&segments),
            [
                (JOB, Cause::Code, 5_000),
                (JOB, Cause::Named("pipeline/driver-graphics"), 24_000),
                (JOB, Cause::Code, 900),
                (MAIN, Cause::Waking, 100),
                (MAIN, Cause::Code, 4_990),
                (RENDER, Cause::Waking, 10),
                (RENDER, Cause::Code, 5_000),
            ]
        );
        assert_eq!(segments[1].object, 0xabc);
        assert_eq!(remainder(&segments), 0);
    }

    #[test]
    fn a_wait_nobody_ended_is_the_remainder() {
        let threads = [thread(RENDER, vec![event(Kind::Wait, "WaitForSingleObject", 7, 110_000, 128_000)]), thread(MAIN, vec![])];
        let segments = run(&threads, &[]);
        assert_eq!(
            causes(&segments),
            [(RENDER, Cause::Code, 10_000), (RENDER, Cause::NoReleaser("WaitForSingleObject"), 18_000), (RENDER, Cause::Code, 12_000)]
        );
        assert_eq!(remainder(&segments), 18_000);
        // The report says it in words and in numbers, with what ran meanwhile.
        let busy = [threads[0].clone(), thread(JOB, vec![event(Kind::Span, "telemetry/memory-pass", 0, 112_000, 127_000)])];
        let hitch = hitch(&segments, &busy, Machine::default());
        assert_eq!(hitch.unexplained(), 18.0);
        let text = hitch.block();
        assert!(text.contains("40.00 ms (median 16.00), explained 22.00, UNEXPLAINED 18.00 ms (45%)"), "{text}");
        assert!(text.contains("meanwhile job/3 work telemetry/memory-pass 15.00 ms"), "{text}");
        assert!(hitch.line().contains("unexplained=18.0ms"));
        assert_eq!(hitch.row().split('\t').nth(4), Some("18.000"));
        assert_eq!(hitch.row().matches('\t').count(), super::super::text::HEADER.matches('\t').count());
    }

    #[test]
    fn time_off_the_cpu_with_no_wait_is_the_remainder() {
        // The CPU readings around the frame miss 12 ms.
        let mut render = thread(RENDER, vec![]);
        render.events.last_mut().unwrap().cycles -= 12_000;
        let segments = run(&[render], &[]);
        assert_eq!(causes(&segments), [(RENDER, Cause::NotRunning, 12_000), (RENDER, Cause::Code, 28_000)]);
        assert_eq!(remainder(&segments), 12_000);
    }

    #[test]
    fn named_work_off_the_cpu_is_told_from_work_that_ran() {
        let mut render = thread(RENDER, vec![event(Kind::Span, "present/time", 0, 105_000, 125_000)]);
        for e in render.events.iter_mut().filter(|e| e.end >= 125_000) {
            e.cycles -= 15_000;
        }
        let segments = run(&[render], &[]);
        assert_eq!(
            causes(&segments),
            [
                (RENDER, Cause::Code, 5_000),
                (RENDER, Cause::Blocked("present/time"), 15_000),
                (RENDER, Cause::Named("present/time"), 5_000),
                (RENDER, Cause::Code, 15_000),
            ]
        );
        assert_eq!(remainder(&segments), 0);
    }

    #[test]
    fn a_stretch_without_cpu_readings_is_not_called_code() {
        let bare = Thread { tid: RENDER, events: vec![], lapped: 0 };
        assert_eq!(causes(&run(&[bare], &[])), [(RENDER, Cause::Unchecked, 40_000)]);
        assert_eq!(causes(&run(&[], &[])), [(RENDER, Cause::NoEvents, 40_000)]);
    }

    #[test]
    fn overwritten_events_are_said_to_be_missing() {
        let mut render = thread(RENDER, vec![]);
        render.lapped = 125_000;
        let segments = run(&[render], &[]);
        assert_eq!(causes(&segments), [(RENDER, Cause::Lapped, 25_000), (RENDER, Cause::Code, 15_000)]);
    }

    #[test]
    fn a_fence_wait_is_split_at_the_submission_and_by_what_the_gpu_ran() {
        let wait = Event { value: 5, ..event(Kind::Fence, "f", 7, 100_500, 139_000) };
        let submit = |value, at| Event { value, ..event(Kind::FenceSignal, "", 7, at, at) };
        let threads = [
            thread(RENDER, vec![wait]),
            thread(MAIN, vec![event(Kind::Wait, "w", 9, 101_000, 104_000), submit(4, 101_000), submit(5, 110_000), submit(6, 138_000)]),
        ];
        let gpu = [
            Busy { lane: "compute", begin: 115_000, end: 125_000 },
            Busy { lane: "direct", begin: 90_000, end: 120_000 },
            Busy { lane: "direct", begin: 133_000, end: 139_500 },
        ];
        let segments = run(&threads, &gpu);
        assert_eq!(
            causes(&segments),
            [
                (MAIN, Cause::Code, 1_000),
                (MAIN, Cause::NoReleaser("w"), 3_000),
                (MAIN, Cause::Code, 6_000),
                (RENDER, Cause::Gpu("direct"), 10_000),
                (RENDER, Cause::Gpu("compute"), 5_000),
                (RENDER, Cause::GpuIdle("f"), 8_000),
                (RENDER, Cause::Gpu("direct"), 6_000),
                (RENDER, Cause::Code, 1_000),
            ]
        );
        assert_eq!(remainder(&segments), 11_000);
        assert_eq!(remainder(&run(&threads[..1], &gpu)), 38_500, "nobody submitted the signal");
    }

    #[test]
    fn a_lock_leads_to_its_holder_and_a_wait_for_several_to_the_last() {
        let lock = Event { value: u64::from(JOB), ..event(Kind::Lock, "l", 7, 120_000, 130_000) };
        let threads = [
            thread(RENDER, vec![lock, event(Kind::Wait, "w", 8, 134_000, 138_000), event(Kind::Wait, "w", 9, 134_000, 138_000)]),
            thread(MAIN, vec![event(Kind::Signal, "", 8, 135_000, 135_000), event(Kind::Signal, "", 9, 137_000, 137_000)]),
            // The holder let go and went to sleep before render ran again.
            thread(JOB, vec![event(Kind::Sleep, "", 0, 129_500, 145_000)]),
        ];
        let segments = run(&threads, &[]);
        assert_eq!(causes(&segments)[..], [(MAIN, Cause::Code, 37_000), (RENDER, Cause::Waking, 1_000), (RENDER, Cause::Code, 2_000)]);
        let frame = Frame { end: 131_000, ..FRAME };
        let segments = walk(&threads, &frame, &[]);
        check(&segments, &frame);
        assert_eq!(causes(&segments), [(JOB, Cause::Code, 29_500), (RENDER, Cause::Waking, 500), (RENDER, Cause::Code, 1_000)]);
    }

    #[test]
    fn a_wait_of_ours_without_a_releaser_opens_to_the_one_inside() {
        let threads = [
            thread(RENDER, vec![event(Kind::Wait, "outer", 1, 110_000, 130_000), event(Kind::Wait, "inner", 2, 112_000, 130_000)]),
            thread(MAIN, vec![event(Kind::Signal, "", 2, 130_000, 130_000)]),
        ];
        assert_eq!(causes(&run(&threads, &[])), [(MAIN, Cause::Code, 30_000), (RENDER, Cause::Code, 10_000)]);
    }

    #[test]
    fn threads_that_lead_to_each_other_end_the_walk() {
        let lock = |by: u32| Event { value: u64::from(by), ..event(Kind::Lock, "l", 7, 100_000, 140_000) };
        let threads = [thread(RENDER, vec![lock(MAIN)]), thread(MAIN, vec![lock(RENDER)])];
        assert!(matches!(causes(&run(&threads, &[]))[..], [(_, Cause::Circle, 40_000)]));
    }

    #[test]
    fn known_waits_and_a_time_out_have_their_own_causes() {
        let threads = [thread(
            RENDER,
            vec![
                event(Kind::Pace, "pace", 0, 100_000, 103_000),
                event(Kind::Disk, "disk", 0, 104_000, 110_000),
                event(Kind::TimedOut, "w", 7, 110_000, 115_000),
                event(Kind::Display, "present", 0, 130_000, 140_000),
            ],
        )];
        let segments = run(&threads, &[]);
        assert_eq!(remainder(&segments), 5_000);
        assert_eq!(causes(&segments)[0], (RENDER, Cause::Pace("pace"), 3_000));
        assert_eq!(causes(&segments)[2..4], [(RENDER, Cause::Disk("disk"), 6_000), (RENDER, Cause::TimedOut("w"), 5_000)]);
    }

    fn hitch<'a>(segments: &'a [Segment], threads: &'a [Thread], machine: Machine) -> Hitch<'a> {
        Hitch {
            frame: FRAME,
            t_s: 1.0,
            median: 16_000,
            ticks_per_ms: 1000.0,
            segments,
            threads,
            gpu: &[],
            gpu_from: FRAME.begin,
            role: &|tid| ["?", "main", "render", "job"][tid as usize],
            looks: &[],
            waiters: &[],
            machine,
        }
    }

    #[test]
    fn a_report_lists_pipelines_locks_looks_and_the_machine() {
        let lock = Event { value: u64::from(JOB), ..event(Kind::Lock, "library", 7, 120_000, 130_000) };
        let threads = [
            thread(RENDER, vec![lock]),
            thread(JOB, vec![event(Kind::Span, "pipeline/variant-load", 0x55, 115_000, 129_000), event(Kind::Held, "library", 0, 119_000, 129_500)]),
        ];
        let segments = run(&threads, &[]);
        let looks = [Look { at: 126_000, tid: RENDER, chain: "a < b".into() }, Look { at: 150_000, tid: RENDER, chain: "later".into() }];
        let other = super::super::text::Other { name: "scan.exe".into(), pid: 4, cpu_ms: 90.0, read_mib: 12.0, written_mib: 0.0 };
        let machine = Machine {
            page_faults: Some(812),
            hard_faults: Some(3),
            window_ms: 250.0,
            resident: Some((9000.0, 12.5)),
            video: Some((8000.0, 30.0, 15000.0)),
            switches: vec![(RENDER, 41)],
            others: vec![other],
        };
        let waiters = [(70, 0xb48, "lock < job".to_owned())];
        let text = Hitch { looks: &looks, waiters: &waiters, ..hitch(&segments, &threads, machine) }.block();
        assert!(text.contains("   70 [0xb48] lock < job"), "{text}");
        for part in [
            "pipeline work: 1 pieces, 14.00 ms",
            "job/3 pipeline/variant-load [0x55]",
            "job/3 holds lock library",
            "lock library 10.00 ms [0x7] held by job/3",
            "switches 41 in 250 ms",
            "26.00 render/2 a < b",
            "page faults 812 in the frame, 3 from disk in the 250 ms around it; resident 9000 MiB (+12.5); video 8000 of 15000 MiB (+30.0)",
            "scan.exe/4 CPU 90 ms, read 12.0 MiB",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        assert!(!text.contains("later"));
    }

    #[test]
    fn a_report_tells_a_direct_queue_that_waited_for_compute_from_a_busy_one() {
        let mut signal = event(Kind::FenceSignal, "direct", 0x9, FRAME.begin - 20_000, FRAME.begin - 20_000);
        signal.value = 41;
        let mut wait = event(Kind::Fence, "fence", 0x9, FRAME.begin - 250, FRAME.begin + 18_000);
        wait.value = 41;
        let threads = [thread(2, vec![wait]), thread(1, vec![signal])];
        let run = |lane, from: i64, to: i64| Busy { lane, begin: FRAME.begin.saturating_add_signed(from), end: FRAME.begin.saturating_add_signed(to) };
        let gpu = [run("direct", -9_000, 1_000), run("compute", -1_000, 9_500), run("direct", 9_510, 18_000)];
        let from = FRAME.begin - 30_000;
        let text = Hitch { gpu: &gpu, gpu_from: from, ..hitch(&[], &threads, Machine::default()) }.block();
        for part in [
            "18.25 ms  render/2 [0x9] value 41; signal 41 submitted at -20.00 by main/1 on direct",
            "GPU from -30.00 on, busy in all and in the frame: compute 10.50 / 9.50 ms; direct 18.49 / 9.49 ms;",
            "1.00     8.51 ms  direct idle, compute ran 8.50 ms of it; it went on 0.010 ms after a compute execute of 10.50 ms",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        // Busy all along: no idle stretch is listed.
        let busy = [run("direct", -9_000, 18_000)];
        assert!(!Hitch { gpu: &busy, gpu_from: from, ..hitch(&[], &threads, Machine::default()) }.block().contains("direct idle"));
    }

    #[test]
    fn events_are_written_once_and_only_the_wake_ups_waited_for() {
        let threads = [
            thread(RENDER, vec![event(Kind::Wait, "w", 7, 101_000, 102_000)]),
            thread(MAIN, vec![event(Kind::Signal, "", 7, 101_900, 101_900), event(Kind::Signal, "", 99, 103_000, 103_000)]),
        ];
        let report = hitch(&[], &threads, Machine::default());
        assert_eq!(report.events(100_000, 140_000).lines().count(), 2);
        assert_eq!(report.events(101_950, 140_000).lines().count(), 1);
        let on_five = [thread(MAIN, vec![Event { cpu: 5, ..event(Kind::Wait, "w", 7, 101_000, 102_000) }])];
        let row = |threads| hitch(&[], threads, Machine::default()).events(100_000, 140_000);
        assert!(row(&on_five).ends_with("\t5\n"));
        assert!(row(&threads[..1]).ends_with("\t\n"), "not read: empty");
    }

    /// The threads' processors disagree on the time: what the walk then says of
    /// a wait may be wrong, but it still ends and adds up to the frame.
    #[test]
    fn stamps_that_disagree_still_add_up_to_the_frame() {
        let mut seed = 7u64;
        let mut next = |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % below
        };
        const KINDS: [Kind; 7] = [Kind::Wait, Kind::Signal, Kind::Lock, Kind::Fence, Kind::FenceSignal, Kind::Span, Kind::TimedOut];
        for _ in 0..2_000 {
            let threads: Vec<Thread> = [MAIN, RENDER, JOB]
                .map(|tid| {
                    // Each thread's readings are off by up to a whole frame.
                    let off = next(80_000);
                    let mut events: Vec<Event> = (0..12)
                        .map(|_| {
                            let kind = KINDS[next(7) as usize];
                            let start = 60_000 + off + next(40_000);
                            let end = if matches!(kind, Kind::Signal | Kind::FenceSignal) { start } else { start + next(30_000) };
                            Event { value: next(4), cycles: next(3) * next(50_000), ..event(kind, "x", next(3), start, end) }
                        })
                        .collect();
                    events.sort_by_key(|e| e.end);
                    Thread { tid, events, lapped: 0 }
                })
                .into();
            run(&threads, &[]);
        }
    }

    #[test]
    fn a_wake_up_stamped_outside_the_wait_is_not_taken_for_its_end() {
        // The other thread's processor is 20 ms behind.
        let threads = [
            thread(RENDER, vec![event(Kind::Wait, "w", 7, 110_000, 128_000)]),
            thread(MAIN, vec![event(Kind::Signal, "", 7, 107_990, 107_990)]),
        ];
        let segments = run(&threads, &[]);
        assert_eq!(remainder(&segments), 18_000, "told as unexplained");
    }

    #[test]
    fn a_frame_is_late_against_a_limit_and_against_its_neighbours() {
        let usual = usual(&mut [8_000; 60]);
        assert!(!is_late(12_000, usual, 1000.0) && is_late(12_001, usual, 1000.0));
        assert!(is_late(25_001, 0, 1000.0) && !is_late(24_000, 0, 1000.0));
        assert!(is_late(26_000, 24_000, 1000.0));
    }
}

#[cfg(feature = "enabled")]
mod rings {
    use super::super::chain::{Event, Kind};
    use super::super::ring;

    fn at(end: u64) -> Event {
        Event { kind: Kind::Wait, name: "w", object: 3, value: 4, start: end - 1, end, cycles: 5, cpu: 15 }
    }

    #[test]
    fn a_ring_answers_what_was_put_in_and_says_when_it_lapped() {
        let ring = ring::Ring::new();
        for n in 1..=10 {
            ring.push(77, &at(n * 10));
        }
        let (events, lapped) = ring.read(50);
        assert_eq!(events.len(), 6);
        assert_eq!((events[0], lapped), ((77, at(50)), 0));
        for n in 11..=ring::ENTRIES as u64 + 5 {
            ring.push(78, &at(n * 10));
        }
        let (events, lapped) = ring.read(0);
        assert_eq!(events.len(), ring::ENTRIES);
        assert_eq!(lapped, 60, "the first five are gone");
    }

    #[test]
    fn an_event_that_ends_before_it_starts_is_not_kept() {
        let own = crate::perf::thread_id();
        let object = 0x0dd_c10c;
        ring::keep(Event { object, start: 1 << 40, end: (1 << 40) - 1, ..at(10) });
        ring::keep(Event { object, start: 1 << 40, end: 1 << 41, ..at(10) });
        let threads = ring::threads(0);
        let mine = &threads.iter().find(|t| t.tid == own).unwrap().events;
        let kept: Vec<u64> = mine.iter().filter(|e| e.object == object).map(|e| e.end).collect();
        assert_eq!(kept, [1 << 41]);
    }

    #[test]
    fn a_reader_never_sees_a_half_written_event() {
        let ring = ring::Ring::new();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for n in 1..200_000u64 {
                    ring.push(1, &Event { kind: Kind::Span, name: "x", object: n, value: n, start: n, end: n, cycles: n, cpu: n as u8 });
                }
                done.store(true, std::sync::atomic::Ordering::Release);
            });
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                for (_, e) in ring.read(0).0 {
                    assert!([e.value, e.start, e.end, e.cycles].iter().all(|v| *v == e.object));
                }
            }
        });
    }

    #[cfg(windows)]
    #[test]
    fn a_contended_lock_names_the_thread_that_held_it() {
        use crate::lock::{LockStats, TimedMutex};
        static STATS: LockStats = LockStats::new("test/hitch-lock");
        static LOCK: TimedMutex<u32> = TimedMutex::new(&STATS, 0);
        let own = crate::perf::thread_id();
        let on = super::stay_on(None);
        let since = crate::stamp();
        let guard = LOCK.lock().unwrap();
        let waiter = std::thread::spawn(move || {
            super::stay_on(Some(on));
            *LOCK.lock().unwrap() += 1;
            crate::perf::thread_id()
        });
        std::thread::sleep(std::time::Duration::from_millis(30));
        drop(guard);
        let tid = waiter.join().unwrap();
        let threads = ring::threads(since);
        let waited = threads.iter().find(|t| t.tid == tid).unwrap().events.iter().find(|e| e.kind == Kind::Lock).unwrap();
        assert_eq!((waited.name, waited.value), ("test/hitch-lock", u64::from(own)));
        assert!(waited.cycles != 0);
    }
}

#[cfg(all(feature = "enabled", windows, target_arch = "x86_64"))]
mod windows {
    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::{GetLastError, SetLastError, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject};

    use super::super::chain::{Cause, Frame, Kind, walk};
    use super::super::{import, ring, system};

    type One = unsafe extern "system" fn(*mut c_void, u32) -> u32;
    type Many = unsafe extern "system" fn(u32, *const *mut c_void, i32, u32) -> u32;
    type Set = unsafe extern "system" fn(*mut c_void) -> i32;

    #[test]
    fn a_wrapped_wait_answers_the_same_and_leads_to_its_wake_up() {
        // SAFETY: each wrapper has the signature of the function it stands for.
        let (one, many, set) = unsafe {
            (
                std::mem::transmute::<usize, One>(import("WaitForSingleObject", WaitForSingleObject as *const () as usize)),
                std::mem::transmute::<usize, Many>(import("WaitForMultipleObjects", WaitForMultipleObjects as *const () as usize)),
                std::mem::transmute::<usize, Set>(import("SetEvent", SetEvent as *const () as usize)),
            )
        };
        assert_ne!(one as usize, WaitForSingleObject as *const () as usize);
        assert_eq!(import("CreateEventW", 5), 5, "a function with no wrapper");
        // SAFETY: two events of this test, used while they live.
        unsafe {
            let on = super::stay_on(None);
            let new = || CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) as usize;
            let (a, b) = (new(), new());
            ring::mark(crate::stamp());
            let begin = crate::stamp();
            SetLastError(1234);
            assert_eq!(one(a as _, 20), WAIT_TIMEOUT);
            assert_eq!(GetLastError(), 1234, "the answer's last error is untouched");
            let other = std::thread::spawn(move || {
                super::stay_on(Some(on));
                std::thread::sleep(std::time::Duration::from_millis(30));
                set(b as _);
                crate::perf::thread_id()
            });
            assert_eq!(many(2, [a as *mut c_void, b as _].as_ptr(), 0, 5000), 1);
            let end = crate::stamp();
            ring::mark(crate::stamp());
            let by = other.join().unwrap();
            let own = crate::perf::thread_id();
            let threads = ring::threads(begin.saturating_sub(1_000_000_000));
            let mine = &threads.iter().find(|t| t.tid == own).unwrap().events;
            assert!(mine.iter().any(|e| e.kind == Kind::TimedOut && e.object == a as u64));
            assert!(mine.iter().any(|e| e.kind == Kind::Wait && e.object == b as u64));
            let segments = walk(&threads, &Frame { frame: 1, begin, end, tid: own }, &[]);
            assert!(segments.iter().any(|s| s.tid == by), "{segments:?}");
            assert!(segments.iter().any(|s| s.cause == Cause::Waking && s.object == b as u64), "{segments:?}");
        }
    }

    #[test]
    fn the_process_list_is_read_and_two_readings_compare() {
        let mut buffer = Vec::new();
        let first = system::read(&mut buffer).unwrap();
        let own = first.processes.iter().find(|p| p.pid == std::process::id()).unwrap();
        assert!(own.name.ends_with(".exe"), "{}", own.name);
        assert!(first.switches.iter().any(|(tid, _)| *tid == crate::perf::thread_id()));
        let mut second = first.clone();
        second.at += 100_000;
        let mine = second.processes.iter_mut().find(|p| p.pid == std::process::id()).unwrap();
        mine.hard_faults += 7;
        let other = second.processes.iter_mut().find(|p| p.pid != std::process::id()).unwrap();
        other.read += 5 << 20;
        let machine = system::between(&first, &second, 1000.0);
        assert_eq!((machine.hard_faults, machine.window_ms), (Some(7), 100.0));
        assert_eq!(machine.others.len(), 1);
        assert_eq!(machine.others[0].read_mib, 5.0);
        assert!(system::memory().unwrap().1 > 0);
    }

    #[test]
    fn a_report_does_not_name_what_the_user_runs() {
        assert_eq!(system::shown("MSMPENG.EXE"), "MSMPENG.EXE");
        assert_eq!(system::shown("private-chat.exe"), "program");
        assert_eq!(system::shown(""), "program");
    }

    #[test]
    fn a_late_frame_reaches_the_files() {
        let dir = std::env::temp_dir().join(format!("hitch-report-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        super::super::start(&dir, |_| None, |_| {}).unwrap();
        super::stay_on(None);
        let mut last = crate::stamp();
        for frame in 1..=30u64 {
            let ms = if frame == 20 { 80 } else { 4 };
            {
                let _work = super::super::work("test/slow-work", 0x77);
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            let now = crate::stamp();
            super::super::presented(frame, now, Some(crate::clock::elapsed(last, now)), [(0, 0); 9]);
            last = now;
        }
        // The writer waits at most two seconds for the frames after a late one.
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !read("hitches.txt").contains("=== frame 20 ") && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let text = read("hitches.txt");
        println!("{text}");
        let block = text.split("=== ").find(|b| b.starts_with("frame 20 ")).expect("the late frame has a block");
        assert!(block.contains("in test/slow-work, blocked there"), "{block}");
        assert!(block.contains("UNEXPLAINED") && !block.contains("page faults not known"), "{block}");
        assert!(read("hitches.tsv").lines().any(|l| l.starts_with("20\t")));
        assert!(read("hitch-events.tsv").contains("test/slow-work"));
    }

    /// The cost figures of the recording: `--ignored --nocapture`.
    #[test]
    #[ignore = "a timing, run by hand"]
    fn cost_of_the_recording() {
        let time = |what: &str, mut f: Box<dyn FnMut()>| {
            const N: u32 = 200_000;
            let start = std::time::Instant::now();
            (0..N).for_each(|_| f());
            println!("{what}: {:.0} ns", start.elapsed().as_nanos() as f64 / f64::from(N));
        };
        // SAFETY: the wrappers have these signatures; the objects live here.
        unsafe {
            let event = CreateEventW(std::ptr::null(), 1, 1, std::ptr::null()) as usize;
            let one: One = std::mem::transmute(import("WaitForSingleObject", WaitForSingleObject as *const () as usize));
            let set: Set = std::mem::transmute(import("SetEvent", SetEvent as *const () as usize));
            time("WaitForSingleObject, set event", Box::new(move || _ = WaitForSingleObject(event as _, 0)));
            time("the same, wrapped", Box::new(move || _ = one(event as _, 0)));
            time("SetEvent", Box::new(move || _ = SetEvent(event as _)));
            time("the same, wrapped", Box::new(move || _ = set(event as _)));
            let mut lock: windows_sys::Win32::System::Threading::SRWLOCK = std::mem::zeroed();
            let at = &raw mut lock as usize;
            use windows_sys::Win32::System::Threading::{AcquireSRWLockExclusive, ReleaseSRWLockExclusive, SRWLOCK};
            let take: unsafe extern "system" fn(*mut SRWLOCK) = std::mem::transmute(import("AcquireSRWLockExclusive", 1));
            time("AcquireSRWLockExclusive, free lock", Box::new(move || { AcquireSRWLockExclusive(at as _); ReleaseSRWLockExclusive(at as _) }));
            time("the same, wrapped", Box::new(move || { take(at as _); ReleaseSRWLockExclusive(at as _) }));
        }
        time("a kept event (with the thread's CPU time)", Box::new(|| ring::long(Kind::Span, "x", 0, 0, 1, 2)));
        time("the present's mark and memory reading", Box::new(|| { ring::mark(1); std::hint::black_box(system::memory()); }));
        let mut buffer = Vec::new();
        system::read(&mut buffer);
        let start = std::time::Instant::now();
        (0..20).for_each(|_| _ = std::hint::black_box(system::read(&mut buffer)));
        println!("one reading of the process list (reporter thread): {:.2} ms", start.elapsed().as_secs_f64() * 50.0);
    }
}
