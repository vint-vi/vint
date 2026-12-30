//! Each rule and refusal of the timeline on the smallest case. Random
//! programs are in `tests_model`.

use enginehook_contract::plan::LoadLane;

use super::*;

const D: QueueId = QueueId::Direct;
const A: QueueId = QueueId::Compute(0);
const B: QueueId = QueueId::Compute(1);

/// A host that notes its calls and completes nothing unless told.
#[derive(Default)]
struct Notes {
    calls: Vec<String>,
    completed: Vec<Point>,
}

impl Host for Notes {
    type Work = &'static str;

    fn wait(&mut self, queue: QueueId, point: Point) -> Result<(), Refused> {
        let point = match point {
            Point::Queue(of, value) => format!("{of}#{value}"),
            Point::Storage(lane, value) => format!("{}#{value}", lane.name()),
        };
        self.calls.push(format!("{queue} waits {point}"));
        Ok(())
    }

    fn run(&mut self, queue: QueueId, work: &'static str) -> Result<(), Refused> {
        self.calls.push(format!("{queue} runs {work}"));
        Ok(())
    }

    fn signal(&mut self, queue: QueueId, value: u64) -> Result<(), Refused> {
        self.calls.push(format!("{queue} signals {value}"));
        Ok(())
    }

    fn completed(&mut self, point: Point) -> Result<u64, Refused> {
        let of = stamp::clock_of(point).unwrap().0;
        Ok(self.completed.iter().filter_map(|p| stamp::clock_of(*p)).filter(|(clock, _)| *clock == of).map(|(_, v)| v).max().unwrap_or(0))
    }
}

fn work(name: &'static str, waits: &[(u8, u64)], writes: &[(u8, u64)]) -> Item<&'static str> {
    Item { waits: waits.to_vec(), update: 0, work: Some(name), gpu: true, writes: writes.to_vec(), ends: false, outside: false }
}

fn bare(waits: &[(u8, u64)], writes: &[(u8, u64)]) -> Item<&'static str> {
    Item { work: None, gpu: false, ..work("", waits, writes) }
}

fn ends(item: Item<&'static str>) -> Item<&'static str> {
    Item { ends: true, ..item }
}

/// Pushes and pumps; the calls it led to.
fn hand(timeline: &mut Timeline<&'static str>, host: &mut Notes, queue: QueueId, item: Item<&'static str>) -> Vec<String> {
    timeline.push(queue, item).unwrap();
    assert_eq!(timeline.pump(host), Ok(None));
    std::mem::take(&mut host.calls)
}

#[test]
fn a_wait_before_its_write_is_held_and_goes_with_the_write() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    assert!(hand(&mut t, &mut h, A, work("a", &[(7, 3)], &[])).is_empty());
    assert!(t.holds(A).unwrap());
    // Another queue goes on, and a lower value does not let it go.
    assert_eq!(hand(&mut t, &mut h, D, work("d", &[], &[(7, 2)])), ["direct runs d", "direct signals 1"]);
    assert_eq!(
        hand(&mut t, &mut h, D, work("e", &[], &[(7, 3)])),
        ["direct runs e", "direct signals 2", "compute0 waits direct#2", "compute0 runs a"]
    );
    assert!(!t.holds(A).unwrap());
}

#[test]
fn an_execute_ends_at_a_value_known_before_it_is_handed() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    assert_eq!(t.next_end(A), Ok(ROOM));
    assert_eq!(t.push(A, work("a", &[(1, 1)], &[(2, 1)])), Ok(Some(1)));
    assert_eq!(t.push(A, ends(work("b", &[], &[(3, 1)]))), Ok(Some(ROOM)));
    assert_eq!(t.push(A, ends(bare(&[], &[]))), Ok(Some(2 * ROOM)));
    assert_eq!((t.promised(A), t.next_end(A), t.issued(A)), (Ok(2 * ROOM), Ok(3 * ROOM), Ok(0)));
    hand(&mut t, &mut h, D, work("d", &[], &[(1, 1)]));
    assert_eq!(t.issued(A), Ok(2 * ROOM));
}

#[test]
fn a_need_met_completed_or_its_own_takes_no_wait() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    hand(&mut t, &mut h, D, work("d", &[], &[(1, 1), (2, 1)]));
    // Its own queue.
    assert_eq!(hand(&mut t, &mut h, D, work("own", &[(1, 1)], &[])), ["direct runs own"]);
    // One wait for two labels of one point, then none for either.
    assert_eq!(hand(&mut t, &mut h, A, work("a", &[(1, 1), (2, 1)], &[])), ["compute0 waits direct#1", "compute0 runs a"]);
    assert_eq!((t.meets(A, 1, 1, &mut h), t.meets(B, 1, 1, &mut h)), (Ok(Met::Behind), Ok(Met::Open)));
    assert_eq!((t.meets(A, 3, 1, &mut h), t.meets(A, 3, 0, &mut h)), (Ok(Met::Unwritten), Ok(Met::Behind)));
    assert_eq!((t.reached(1, 1, &mut h), t.reached(3, 1, &mut h), t.reached(3, 0, &mut h)), (Ok(false), Ok(false), Ok(true)));
    assert_eq!(hand(&mut t, &mut h, A, work("b", &[(2, 1)], &[])), ["compute0 runs b"]);
    // Completed.
    h.completed.push(Point::Queue(D, 1));
    assert_eq!((t.meets(B, 1, 1, &mut h), t.reached(1, 1, &mut h)), (Ok(Met::Completed), Ok(true)));
    assert_eq!(hand(&mut t, &mut h, B, work("c", &[(1, 1)], &[])), ["compute1 runs c"]);
}

#[test]
fn a_queue_runs_after_what_the_writer_ran_after() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    hand(&mut t, &mut h, D, work("d", &[], &[(1, 1)]));
    hand(&mut t, &mut h, A, work("a", &[(1, 1)], &[(2, 1)]));
    assert_eq!(hand(&mut t, &mut h, B, work("b", &[(2, 1)], &[])), ["compute1 waits compute0#1", "compute1 runs b"]);
    assert_eq!(hand(&mut t, &mut h, B, work("c", &[(1, 1)], &[])), ["compute1 runs c"]);
}

/// The title's first async list holds no command: it takes the fork label and
/// writes the next one. The direct queue need not wait for it.
#[test]
fn a_write_with_no_work_is_waited_for_at_what_it_stands_for() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    hand(&mut t, &mut h, D, ends(work("fork", &[], &[(1, 1)])));
    assert_eq!(
        hand(&mut t, &mut h, A, ends(bare(&[(1, 1)], &[(2, 1)]))),
        [format!("compute0 waits direct#{ROOM}"), format!("compute0 signals {ROOM}")]
    );
    assert_eq!(hand(&mut t, &mut h, D, work("join", &[(2, 1)], &[])), ["direct runs join"]);
    // A third queue waits for the fork, not for the queue without work.
    assert_eq!(hand(&mut t, &mut h, B, work("b", &[(2, 1)], &[])), [format!("compute1 waits direct#{ROOM}"), "compute1 runs b".into()]);
    // With earlier work of that queue nobody waited for, that is waited for.
    hand(&mut t, &mut h, A, ends(work("real", &[], &[])));
    assert!(hand(&mut t, &mut h, A, bare(&[], &[(2, 2)])).is_empty());
    assert_eq!(hand(&mut t, &mut h, D, work("join", &[(2, 2)], &[])), [format!("direct waits compute0#{}", 2 * ROOM), "direct runs join".into()]);
}

/// Consecutive frames write one label from different queues; the newer is
/// handed first and the older takes nothing back.
#[test]
fn an_older_write_of_another_queue_does_not_lower_a_label() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    hand(&mut t, &mut h, A, work("n", &[(9, 1)], &[(1, 4)]));
    hand(&mut t, &mut h, B, work("n+1", &[], &[(1, 5)]));
    hand(&mut t, &mut h, D, work("free", &[], &[(9, 1)]));
    assert_eq!(hand(&mut t, &mut h, D, work("w", &[(1, 5)], &[])), ["direct waits compute1#1", "direct runs w"]);
    // The first write handed that reaches 4 is the newer one: already met.
    assert_eq!(hand(&mut t, &mut h, D, work("v", &[(1, 4)], &[])), ["direct runs v"]);
}

#[test]
fn a_wait_older_than_the_kept_writes_takes_the_oldest_kept() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    for value in 1..=KEPT as u64 + 2 {
        hand(&mut t, &mut h, D, work("d", &[], &[(1, value)]));
    }
    assert_eq!(hand(&mut t, &mut h, A, work("a", &[(1, 1)], &[])), ["compute0 waits direct#3", "compute0 runs a"]);
}

#[test]
fn only_a_visible_upload_is_waited_for() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    t.upload_issued(Point::Queue(QueueId::Copy, 4), false, None).unwrap();
    assert_eq!(hand(&mut t, &mut h, A, work("a", &[], &[])), ["compute0 runs a"]);
    t.upload_issued(Point::Queue(QueueId::Copy, 5), true, None).unwrap();
    t.upload_issued(Point::Storage(LoadLane::Buffers, 2), true, None).unwrap();
    assert_eq!(
        hand(&mut t, &mut h, A, work("b", &[], &[])),
        [format!("compute0 waits copy#5"), format!("compute0 waits {}#2", LoadLane::Buffers.name()), "compute0 runs b".into()]
    );
    assert_eq!(hand(&mut t, &mut h, A, work("c", &[], &[])), ["compute0 runs c"]);
    let low = t.upload_issued(Point::Queue(QueueId::Copy, 3), true, None).unwrap_err();
    assert_eq!(low.name, CLOCK_REGRESS);
    assert_eq!(t.upload_issued(Point::Queue(D, 9), true, None).unwrap_err().name, QUEUE);
}

/// The direct route's uploads go on the direct queue: that queue is handed no
/// wait for them, the others are, and a label it writes with no work of its
/// own behind it stands for the upload too.
#[test]
fn an_upload_on_an_engine_queue_is_waited_for_by_the_others_alone() {
    let upload = |value| Point::Queue(QueueId::UploadDirect, value);
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    t.upload_issued(upload(1), true, Some(D)).unwrap();
    assert_eq!(hand(&mut t, &mut h, D, work("d", &[], &[])), ["direct runs d"]);
    assert_eq!(hand(&mut t, &mut h, A, work("a", &[], &[])), ["compute0 waits upload-direct#1", "compute0 runs a"]);

    let (mut t, mut h) = (Timeline::new(), Notes::default());
    t.upload_issued(upload(1), false, Some(D)).unwrap();
    assert!(hand(&mut t, &mut h, D, bare(&[], &[(1, 1)])).is_empty(), "nothing to signal");
    assert_eq!(hand(&mut t, &mut h, A, work("a", &[(1, 1)], &[])), ["compute0 waits upload-direct#1", "compute0 runs a"]);
    assert_eq!(t.upload_issued(upload(2), true, Some(QueueId::Copy)).unwrap_err().name, QUEUE);
}

#[test]
fn an_update_wait_is_held_until_the_cpu_signalled_it() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    assert!(hand(&mut t, &mut h, D, Item { update: 2, ..work("d", &[], &[]) }).is_empty());
    assert_eq!(t.held()[0].end, End::Update);
    t.update_signalled(1);
    assert_eq!(t.pump(&mut h), Ok(None));
    assert!(h.calls.is_empty());
    t.update_signalled(2);
    assert_eq!(t.pump(&mut h), Ok(None));
    assert_eq!(h.calls, ["direct runs d"]);
}

#[test]
fn nothing_of_a_queue_passes_its_outside_item() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    t.push(D, work("copy", &[], &[])).unwrap();
    t.push(D, Item { gpu: false, outside: true, ..work("present", &[], &[]) }).unwrap();
    t.push(D, work("next", &[], &[(1, 1)])).unwrap();
    t.push(A, work("a", &[(1, 1)], &[])).unwrap();
    // The other queues do not wait for the present.
    t.push(B, work("b", &[], &[])).unwrap();
    assert_eq!(t.pump(&mut h), Ok(Some("present")));
    // Another thread pumps while the caller presents.
    assert_eq!(t.pump(&mut h), Ok(None));
    assert_eq!(h.calls, ["direct runs copy", "compute1 runs b"]);
    assert_eq!(t.held()[0].end, End::Moving(D));
    t.outside_done();
    assert_eq!(t.pump(&mut h), Ok(None));
    assert_eq!(h.calls[2..], ["direct runs next", "direct signals 1", "compute0 waits direct#1", "compute0 runs a"]);
}

#[test]
fn a_cycle_of_the_title_is_told_and_a_missing_writer_too() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    hand(&mut t, &mut h, D, work("d", &[(1, 1)], &[(2, 1)]));
    // So far a write of label 1 may still come.
    assert!(!t.locked(D));
    assert_eq!(t.held()[0].end, End::NotSubmitted);
    hand(&mut t, &mut h, A, work("a", &[(2, 1)], &[(1, 1)]));
    hand(&mut t, &mut h, B, work("b", &[(2, 1)], &[]));
    assert!(t.locked(D) && t.locked(A) && t.locked(B) && h.calls.is_empty());
    let text = t.held_text();
    assert!(text.contains("timeline-held: direct holds 1 items on the CPU: number 1 wants label1>=1, never written"), "{text}");
    assert!(text.contains("end: direct again, the title's queues wait for one another"), "{text}");
    let kept = t.kept(|work| work.map_or("nothing", |name| name).to_owned());
    assert_eq!(kept.iter().map(|k| (k.queue, k.items)).collect::<Vec<_>>(), [(D, 1), (A, 1), (B, 1)]);
    let of_a = KeptItem { value: 1, work: "a".into(), wants: vec![Wanted::Label(2, 1)], writes: vec![(1, 1)] };
    assert_eq!((kept[1].ends_at, &kept[1].first), (1, &vec![of_a]));
    // A queue that is not held can still end it, with nothing lost.
    hand(&mut t, &mut h, QueueId::Compute(2), work("c", &[], &[(1, 1)]));
    assert!(t.held().is_empty() && t.held_text().is_empty());
}

/// The lock need not be at a head: the write another queue wants sits behind
/// an item that waits for its own queue.
#[test]
fn a_lock_behind_a_head_is_told() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    hand(&mut t, &mut h, D, Item { update: 1, ..work("d", &[], &[]) });
    hand(&mut t, &mut h, D, work("self", &[(1, 1)], &[(1, 1), (2, 1)]));
    hand(&mut t, &mut h, A, work("a", &[(2, 1)], &[]));
    assert!(t.locked(A) && !t.locked(D));
    let chain = &t.held()[1];
    assert_eq!((chain.end, chain.links[1].ahead), (End::Cycle(D), 1));
}

#[test]
fn every_wrong_shape_is_refused_by_name() {
    let mut t: Timeline<&'static str> = Timeline::new();
    let mut name = |queue, item| t.push(queue, item).unwrap_err().name;
    assert_eq!(name(D, work("", &[(128, 1)], &[])), LABEL_RANGE);
    assert_eq!(name(D, work("", &[], &[(200, 1)])), LABEL_RANGE);
    assert_eq!(name(QueueId::Copy, work("", &[], &[])), QUEUE);
    assert_eq!(name(QueueId::Compute(4), work("", &[], &[])), QUEUE);
    assert_eq!(name(D, Item { outside: true, ..work("", &[], &[]) }), OUTSIDE_SHAPE);
    let present = |writes: &[(u8, u64)]| Item { gpu: false, outside: true, ..work("", &[], writes) };
    assert_eq!(name(D, present(&[(1, 1)])), OUTSIDE_SHAPE);
    assert_eq!(name(A, present(&[])), OUTSIDE_SHAPE);
    assert_eq!(name(D, ends(present(&[]))), OUTSIDE_SHAPE);
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    hand(&mut t, &mut h, D, work("d", &[], &[(1, 5)]));
    hand(&mut t, &mut h, D, work("same", &[], &[(1, 5)]));
    t.push(D, work("low", &[], &[(1, 4)])).unwrap();
    assert_eq!(t.pump(&mut h).unwrap_err().name, LABEL_REGRESS);
    let mut t = Timeline::new();
    let refused = (0..ROOM).find_map(|value| t.push(D, work("s", &[], &[(1, value + 1)])).err());
    assert_eq!(refused.unwrap().name, EXECUTE_SEGMENTS);
}

/// I1 is checked where the wait is handed: a need above the issued value,
/// which no sequence of calls can make, is refused.
#[test]
fn a_wait_for_a_value_not_issued_is_refused() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    hand(&mut t, &mut h, D, work("d", &[], &[(1, 1)]));
    t.queues[0].issued = 0;
    t.push(A, work("a", &[(1, 1)], &[])).unwrap();
    assert_eq!(t.pump(&mut h).unwrap_err().name, WAIT_UNISSUED);
}

#[test]
fn label_lists_are_reused() {
    let (mut t, mut h) = (Timeline::new(), Notes::default());
    hand(&mut t, &mut h, D, work("d", &[], &[(1, 1), (2, 1)]));
    let list = t.list();
    assert!(list.is_empty() && list.capacity() >= 2);
}
