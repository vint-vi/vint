//! The figures' lines and when a warning is written; no device.

use super::*;
use crate::residency::MemorySegment;

fn video(budget: u64, usage: u64, shared: u64) -> VideoMemory {
    VideoMemory {
        local: MemorySegment { budget, usage, ..Default::default() },
        shared: MemorySegment { budget: 16 * GIB, usage: shared, ..Default::default() },
    }
}

fn plenty() -> System {
    System {
        ram: 32 * GIB,
        ram_free: 8 * GIB,
        commit_limit: 58 * GIB,
        commit_left: 20 * GIB,
        working_set: 12 * GIB,
        private: 26 * GIB,
        handles: 5123,
    }
}

#[test]
fn the_line_keeps_card_ram_and_commit_apart() {
    let flow = Flow {
        seconds: 60.0,
        read: 60 * 45 << 20,
        paged_in: 60 << 20,
        paged_out: 0,
        waiting: 14,
        held_percent: 25,
    };
    assert_eq!(
        line(&video(15 * GIB, 13 * GIB, 2 * GIB), Told { limit: 13 * GIB + GIB / 2, used: 13 * GIB, free: GIB / 4 }, &plenty(), Some(&flow), [2, 2 * GIB, GIB, GIB / 2, GIB + GIB / 4]),
        "memory: VRAM 13.0 of 15.0 GiB (title's limit 13.5, room 0.50, free in texture blocks 0.25), shared 2.0; \
         RAM process 12.0, free 8.0 of 32.0 GiB; commit process 26.0, left 20.0 of 58.0 GiB; \
         last 60 s: game read 45.0 MiB/s, PC paged in 1.0 out 0.0 MiB/s, loads waiting 14, title without room 25%; \
         handles 5123; card window #2 1.00 of 2.00 GiB (game 0.50, most 1.25)"
    );
}

#[test]
fn the_holders_are_named_largest_first() {
    assert_eq!(
        holders_text(vec![("descriptor regions", 267 << 20), ("title heaps", 2124 << 20)], 76_582),
        "RAM by name, MiB committed: title heaps 2124, descriptor regions 267, and in the driver 76582 pipelines"
    );
}

#[test]
fn a_stop_names_the_age_of_the_card_figures() {
    let text = report_text(15 * GIB, 13 * GIB, 2 * GIB, Some(420), &plenty());
    assert!(text.starts_with("memory: VRAM 13.0 of 15.0 GiB, shared 2.0 (read 420 ms ago); RAM process 12.0"), "{text}");
    assert!(text.ends_with("left 20.0 of 58.0 GiB"), "{text}");
    assert!(report_text(0, 0, 0, None, &plenty()).starts_with("memory: VRAM not read yet; RAM"));
}

#[test]
fn each_limit_has_its_own_cause() {
    let named = |v: VideoMemory, s: System| CAUSES.into_iter().filter(|c| c.holds(&v, &s, None)).collect::<Vec<_>>();
    let fine = video(15 * GIB, 15 * GIB, 2 * GIB);
    assert_eq!(named(fine, plenty()), []);
    assert_eq!(named(video(15 * GIB, 15 * GIB + 1, 2 * GIB), plenty()), [Cause::Card]);
    assert_eq!(named(video(15 * GIB, 14 * GIB, SHARED_HIGH + 1), plenty()), [Cause::Shared]);
    assert_eq!(named(fine, System { commit_left: COMMIT_LOW - 1, ..plenty() }), [Cause::Commit]);
    assert_eq!(named(fine, System { ram_free: RAM_LOW - 1, ..plenty() }), [Cause::Ram]);
    let window = Window { id: 2, limit: 2 * GIB, committed: 2 * GIB - 1, own: GIB, evicted: 0 };
    assert!(Cause::Window.holds(&fine, &plenty(), Some(&window)));
    assert!(!Cause::Window.holds(&fine, &plenty(), Some(&Window { committed: GIB, ..window })));
    // Figures nobody answered are no warning.
    assert_eq!(named(VideoMemory::default(), System::default()), []);
}

/// The numbers of a machine with 32 GiB whose page file is 12 GiB.
#[test]
fn a_short_commit_says_who_holds_it() {
    let s = System { commit_limit: 44 * GIB, commit_left: 3 * GIB, ..plenty() };
    let text = Cause::Commit.text(&video(14 * GIB, 12 * GIB, 2 * GIB), &s);
    assert!(text.starts_with("Windows has promised programs 41.0 of the 44.0 GiB it can (RAM 32.0 + page file 12.0), and at"), "{text}");
    assert!(text.contains("The game holds 26.0, about 14.0 of it for the graphics card; Windows and other programs hold 15.0. What helps"), "{text}");
}

#[test]
fn a_cause_is_named_when_it_starts_and_not_again_too_soon() {
    let mut warned = Warned::default();
    let on = [false, false, true, false, false];
    let off = [false; 5];
    assert_eq!(warned.news(1_000, on), [Cause::Commit]);
    assert_eq!(warned.news(2_000, on), [], "it goes on: nothing new");
    assert_eq!(warned.news(AGAIN_MS * 9, on), [], "however long it goes on");
    let back = AGAIN_MS * 10;
    assert_eq!(warned.news(back, off), []);
    assert_eq!(warned.news(back + 1, on), [Cause::Commit]);
    assert_eq!(warned.news(back + 2, off), []);
    assert_eq!(warned.news(back + 3, on), [], "it flickers: one line");
    assert_eq!(warned.news(back + 1 + AGAIN_MS, on), [Cause::Commit], "still there after the pause");
}

#[test]
fn the_flow_is_what_changed_and_survives_the_page_counters_wrap() {
    let before = Reading { process_read: 100, page_in: u32::MAX, page_out: 5, ..Default::default() };
    let now = Reading { process_read: 400, page_in: 1, page_out: 7, ..Default::default() };
    let f = flow(&before, &now, 2_000);
    assert_eq!((f.seconds, f.read, f.paged_in, f.paged_out), (2.0, 300, 2 * os_memory::PAGE, 2 * os_memory::PAGE));
}

/// The system answers on this machine, and the figures agree with themselves.
#[test]
fn the_system_answers() {
    let s = system();
    assert!(s.ram_free <= s.ram && s.commit_left <= s.commit_limit && s.ram <= s.commit_limit, "{s:?}");
    assert!(s.working_set > 0 && s.private > 0 && s.handles > 0, "{s:?}");
}

/// Ignored micro-benchmark: one second's reading, and the disk totals of one line.
#[test]
#[ignore = "benchmark"]
fn bench_reading() {
    let start = std::time::Instant::now();
    for _ in 0..1_000 {
        std::hint::black_box(system());
    }
    eprintln!("memory_watch::system: {:.2} us", start.elapsed().as_nanos() as f64 / 1e6);
    let start = std::time::Instant::now();
    for _ in 0..1_000 {
        std::hint::black_box(os_memory::read());
    }
    eprintln!("os_memory::read: {:.2} us", start.elapsed().as_nanos() as f64 / 1e6);
}

#[test]
fn a_window_nobody_read_is_left_out() {
    let mut out = String::new();
    window_text(&mut out, [0; 5]);
    assert_eq!(out, "");
}
