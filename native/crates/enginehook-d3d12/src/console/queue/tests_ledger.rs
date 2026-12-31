use std::sync::Arc;

use enginehook_contract::plan::LoadLane;
use enginehook_core::point::{Point, QueueId};
use enginehook_core::timeline::{Kept, KeptItem, Wanted};
use windows::Win32::Graphics::Direct3D12::{ID3D12Fence, D3D12_FENCE_FLAG_NONE};

use super::super::clock::QueueClock;
use super::super::engine_timeline::HeldNow;
use super::super::timeline_report::{render, QueueView, View};
use super::*;

fn issue(value: u64, order: u64, waits: &[Point], writes: &[(u8, u64)]) -> Issue {
    let mut issue = Issue::EMPTY;
    (issue.value, issue.order, issue.at_ms) = (value, order, 1_000);
    issue.add_list(0x10);
    waits.iter().for_each(|&w| issue.add_wait(w));
    writes.iter().for_each(|&(l, v)| issue.writes.add(l, v));
    issue
}

fn queue(queue: QueueId, issued: u64, completed: u64, still_ms: u64, issues: Vec<Issue>) -> QueueView {
    QueueView { queue, issued, completed, removed: false, read_ms_ago: 0, still_ms, issues }
}

fn made(queues: Vec<QueueView>) -> View {
    View { now_ms: 7_000, queues, storage: [4, 0, 2], held: Some(Vec::new()) }
}

fn point(queue: QueueId, value: u64) -> Point {
    Point::Queue(queue, value)
}

#[test]
fn an_issue_keeps_the_highest_value_of_a_fence_and_counts_what_does_not_fit() {
    let mut issue = Issue::EMPTY;
    for value in [5, 9, 7] {
        issue.add_wait(point(QueueId::Direct, value));
        issue.writes.add(2, value);
    }
    assert_eq!(issue.waits(), [point(QueueId::Direct, 9)]);
    assert_eq!(issue.writes.entries().collect::<Vec<_>>(), [(2, 9)]);
    for other in 0..40u8 {
        issue.add_wait(point(QueueId::Compute(other), 1));
        issue.writes.add(other.wrapping_add(10), 1);
        issue.add_list(usize::from(other));
    }
    assert_eq!((issue.waits().len(), issue.waits_dropped), (WAITS, 25));
    assert_eq!((issue.writes.entries().count(), issue.writes.dropped), (WRITES, 9));
    assert_eq!((issue.lists, issue.lists_kept().len()), (40, LISTS));
}

#[test]
fn a_stand_on_completed_waits_is_the_queues_own_work() {
    let text = render(&made(vec![
        queue(QueueId::Compute(1), 8, 7, 6_000, vec![issue(8, 2, &[point(QueueId::Direct, 2)], &[])]),
        queue(QueueId::Direct, 2, 2, 0, vec![issue(2, 1, &[], &[(3, 41)])]),
    ]));
    assert!(text.contains("queue compute1 issued=8 completed=7 still-ms=6000"), "{text}");
    assert!(text.contains("direct>=2:completed(at 2)"), "{text}");
    assert!(text.contains("every wait of this issue completed: its own work on compute1"), "{text}");
    assert!(text.contains("lists=1[0x10]"), "{text}");
    assert!(!text.contains("direct stands"), "{text}");
}

#[test]
fn the_chain_follows_the_queues_and_names_a_cycle() {
    let text = render(&made(vec![
        queue(QueueId::Compute(0), 5, 4, 6_000, vec![issue(5, 2, &[point(QueueId::Direct, 3)], &[(3, 42)])]),
        queue(QueueId::Direct, 3, 2, 6_000, vec![issue(3, 1, &[point(QueueId::Compute(0), 5)], &[])]),
    ]));
    assert!(text.contains("compute0>=5:NOT-completed(at 4)"), "{text}");
    assert!(text.contains("writes=[label3=42]"), "{text}");
    assert!(text.contains("end: direct again, the queues wait for one another"), "{text}");
}

#[test]
fn the_chain_names_what_nobody_handed_in() {
    let end = |waits: &[Point]| {
        render(&made(vec![
            queue(QueueId::Direct, 3, 2, 6_000, vec![issue(3, 1, waits, &[])]),
            queue(QueueId::Copy, 6, 6, 0, vec![]),
        ]))
    };
    assert!(end(&[point(QueueId::Copy, 9)]).contains("copy was never handed a Signal of 9"));
    let disk = Point::Storage(LoadLane::Textures, 5);
    assert!(end(&[disk]).contains("waits the disk, DirectStorage textures value 5"));
    let bc = Point::Storage(LoadLane::TextureBc, 3);
    assert!(end(&[bc]).contains("waits the disk, DirectStorage textures-bc value 3"));
}

/// The title's order in labels stands beside the waits it became.
#[test]
fn an_issue_tells_the_labels_it_waited_for() {
    let mut waited = issue(5, 1, &[point(QueueId::Direct, 3)], &[(4, 9)]);
    waited.asked.add(3, 42);
    let text = render(&made(vec![queue(QueueId::Compute(0), 5, 5, 0, vec![waited])]));
    assert!(text.contains("waits=[direct>=3:NOT-completed(at ?)] labels-waited=[label3=42] writes=[label4=9]"), "{text}");
}

/// What the timeline holds on the CPU comes before the clocks.
#[test]
fn the_held_work_comes_first() {
    let mut view = made(vec![
        queue(QueueId::Compute(0), 512, 256, 0, vec![issue(512, 1, &[], &[])]),
        queue(QueueId::Direct, 256, 256, 0, vec![]),
    ]);
    let item = |value, wants, writes| KeptItem { value, work: "3 lists".into(), wants, writes };
    let first = vec![item(768, vec![Wanted::Label(3, 42)], vec![(4, 9)]), item(0, vec![], vec![])];
    let kept = Kept { queue: QueueId::Compute(0), items: 5, ends_at: 1536, first };
    view.held = Some(vec![HeldNow { chains: "timeline-held: chain\n".into(), queues: vec![(kept, Some(2_100))] }]);
    let text = render(&view);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines, [
        "timeline-held: chain",
        "timeline-held: item compute0#768 HELD on the CPU: 3 lists, waits for label3>=42, writes=[label4=9]",
        "timeline-held: item compute0 HELD on the CPU: 3 lists, waits only for those in front, writes=[]",
        "timeline-held: item compute0: 3 more HELD behind these",
        "timeline-held: queue compute0 issued=512 completed=256 still-ms=0 held on the CPU: 5 items up to 1536, the first has waited 2100 ms for label3>=42",
        "timeline-held: queue direct issued=256 completed=256 still-ms=0 held on the CPU: nothing",
        "timeline-held: issue compute0#512 handed in, NOT finished, 6000 ms ago lists=1[0x10] waits=[] labels-waited=[] writes=[]",
    ]);
    // Not the same as nothing held.
    view.held = None;
    assert!(render(&view).contains("held on the CPU: not told, another thread is submitting"));
}

/// The queue that stopped long ago keeps its issues in the list however many
/// the others hand in after it, and each one says whether it finished.
#[test]
fn the_stopped_queue_is_listed_and_every_issue_says_if_it_finished() {
    let stopped = (1..=20).map(|v| issue(v, v, &[], &[])).collect();
    let busy = (1..=100).map(|v| issue(v, 100 + v, &[], &[])).collect();
    let mut view = made(vec![
        queue(QueueId::Compute(1), 20, 5, 6_000, stopped),
        queue(QueueId::Direct, 100, 99, 0, busy),
    ]);
    (view.queues[0].removed, view.queues[0].read_ms_ago) = (true, 730);
    let text = render(&view);
    let told = |queue: &str| text.lines().filter(|l| l.starts_with(&format!("timeline-held: issue {queue}#"))).count();
    // Two finished and eight not of the one, the newest 64 of all of the other.
    assert_eq!((told("compute1"), told("direct")), (10, 64), "{text}");
    for line in ["issue compute1#5 finished 6000 ms ago", "issue compute1#6 handed in, NOT finished,", "issue direct#99 finished", "issue direct#100 handed in, NOT finished,"] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(!text.contains("compute1#3 "), "{text}");
    assert!(text.contains("queue compute1 issued=20 completed=5 (device removed: read 730 ms ago) still-ms=6000"), "{text}");
}

/// A real clock behind an unsignalled fence: the report once after the bound,
/// with the wait, and silence once it moved.
#[test]
fn a_clock_that_stands_is_told_once() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let queue = crate::queue::DirectQueue::create(&device).unwrap();
    let clock = QueueClock::new(queue.create_fence(&device).unwrap(), QueueId::Direct);
    // SAFETY: a live device.
    let gate: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    // SAFETY: a live queue and fence; the CPU signals the fence below.
    unsafe { queue.raw().Wait(&gate, 1) }.unwrap();
    waited(queue.raw(), point(QueueId::Copy, 1));
    clock.signal(1).unwrap();
    let clocks = [Arc::clone(clock.tracked())];
    assert!(look(&clocks, &[], 10).is_none());
    assert!(look(&clocks, &[], 10 + HELD_MS - 1).is_none());
    // A report taken between two looks does not restart the count.
    let _ = view(&clocks, &[], 10 + HELD_MS - 1);
    let text = look(&clocks, &[], 10 + HELD_MS).expect("a report");
    assert!(text.contains("direct stands"), "{text}");
    assert!(text.contains("direct#1"), "{text}");
    assert!(text.contains("copy>=1:NOT-completed"), "{text}");
    assert!(look(&clocks, &[], 10 + 2 * HELD_MS).is_none());
    // SAFETY: a live fence.
    unsafe { gate.Signal(1) }.unwrap();
    clock.wait_for(1, 5_000).unwrap();
    assert!(look(&clocks, &[], 10 + 3 * HELD_MS).is_none());
}

/// What the ledger adds to one submission, for the contract:
/// `--release -- --ignored --nocapture`.
#[test]
#[ignore = "a measure, not a check"]
fn the_cost_of_one_issue() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let queue = crate::queue::DirectQueue::create(&device).unwrap();
    let fence = queue.create_fence(&device).unwrap().raw().clone();
    let tracked = Tracked::new(QueueId::Direct, fence);
    const ROUNDS: u64 = 1_000_000;
    let start = std::time::Instant::now();
    for value in 1..=ROUNDS {
        for wait in 0..3 {
            waited(queue.raw(), point(QueueId::Compute(wait), value));
        }
        wrote(queue.raw(), 7, value);
        wrote(queue.raw(), 8, value);
        tracked.issue(queue.raw(), value);
    }
    println!("{} ns per issue (3 waits, 2 writes)", start.elapsed().as_nanos() / u128::from(ROUNDS));
}
