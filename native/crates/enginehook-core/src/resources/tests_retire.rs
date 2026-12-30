//! Retirement filing (module `retire`): `collect` visits only the entries a
//! clock may have released, and frees exactly what the rule frees, whatever
//! order the clocks move in.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Mutex;

use enginehook_contract::plan::{BufferFlags, BufferPlan, LoadLane};
use enginehook_contract::proof::DIRECT_ROUTE;

use super::retire::{Retiring, Verdict, verdict};
use super::*;

/// Every clock is the test's; an upload answers the fence the test set.
#[derive(Default)]
struct Clocks {
    created: AtomicU64,
    fence: AtomicU64,
    copy: AtomicU64,
    retired: Mutex<QueueUse>,
    destroyed: Mutex<Vec<u64>>,
}

impl Backend for Clocks {
    type Host = u64;

    fn create_view(&self, _: &u64, _: &Plan, _: u64) -> Result<(u64, Published), Refusal> {
        Err(Refusal::new("fake-view"))
    }

    fn create(&self, _: &Plan) -> Result<(u64, Published), Refusal> {
        let id = self.created.fetch_add(1, SeqCst);
        Ok((id, Published { resource: 0x1000 + id as usize, gpu_va: 0, mapped: 0 }))
    }
    fn upload(&self, _: &u64, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Ok(self.fence.load(SeqCst))
    }
    fn load(&self, _: &u64, _: &Plan, _: &Load) -> Result<Proof, Refusal> {
        Ok(Proof::copy(self.fence.load(SeqCst)))
    }
    fn completed(&self) -> Proof {
        Proof::copy(self.copy.load(SeqCst))
    }
    fn queue_issued(&self) -> QueueUse {
        QueueUse::NONE
    }
    fn queue_completed(&self) -> QueueUse {
        *self.retired.lock().unwrap()
    }
    fn queue_retired(&self) -> QueueUse {
        *self.retired.lock().unwrap()
    }
    fn measure(&self, _: &u64, _: &Plan) -> Measure {
        Measure::default()
    }
    fn destroy(&self, hosts: Vec<u64>) {
        self.destroyed.lock().unwrap().extend(hosts);
    }
}

fn gpu() -> Plan {
    Plan::Buffer(BufferPlan { size: 256, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly })
}

/// The direct upload route's clock: after the copy route's and one for each
/// DirectStorage queue.
const UPLOAD_DIRECT: usize = 1 + LoadLane::COUNT;
/// The first engine queue's clock.
const DIRECT: usize = UPLOAD_DIRECT + 1;

fn queues(values: [u64; QUEUE_CLOCKS]) -> QueueUse {
    QueueUse(values)
}

#[test]
fn the_verdict_names_each_content_clock_then_each_queue_then_a_shared_host() {
    let done = queues([5, 5, 5, 5, 5]);
    let proven = Proof { copy: 5, direct: 5, loads: [5; LoadLane::COUNT] };
    let judge = |copy: Proof, used: &QueueUse, sole| verdict(&copy, used, &proven, &done, sole);
    assert_eq!(judge(Proof::copy(6), &queues([9; 5]), true), Verdict::Clock { clock: 0, value: 6 });
    for lane in LoadLane::ALL {
        let load = Proof::copy(5).and(Proof::load(lane, 6));
        assert_eq!(judge(load, &queues([9; 5]), true), Verdict::Clock { clock: 1 + lane.index(), value: 6 });
    }
    let discard = Proof::copy(5).and(Proof::upload(6 | DIRECT_ROUTE));
    assert_eq!(judge(discard, &queues([9; 5]), true), Verdict::Clock { clock: UPLOAD_DIRECT, value: 6 });
    assert_eq!(judge(proven, &queues([5, 5, 7, 9, 0]), true), Verdict::Clock { clock: DIRECT + 2, value: 7 });
    assert_eq!(judge(proven, &done, false), Verdict::Shared);
    assert_eq!(verdict(&Proof::NONE, &QueueUse::NONE, &Proof::NONE, &QueueUse::NONE, true), Verdict::Done);
}

#[test]
fn a_filed_entry_is_handed_out_only_once_its_clock_reaches_its_value() {
    let mut r = Retiring::default();
    let candidates = |r: &mut Retiring, completed, retired: QueueUse| {
        let mut out = Vec::new();
        r.begin();
        r.candidates(&Proof::copy(completed), &retired, usize::MAX, &mut out);
        out
    };
    r.push(1);
    r.push(2);
    let first = candidates(&mut r, 0, QueueUse::NONE);
    assert_eq!(first, vec![1, 2], "fresh entries are judged at the next collect");
    r.file(1, Verdict::Clock { clock: 0, value: 10 });
    r.file(2, Verdict::Clock { clock: DIRECT + 1, value: 4 });
    assert_eq!(r.len(), 2);
    assert!(candidates(&mut r, 9, queues([0, 3, 0, 0, 0])).is_empty(), "no clock reached a filed value");
    let mut out = candidates(&mut r, 10, queues([0, 4, 0, 0, 0]));
    out.sort_unstable();
    assert_eq!(out, vec![1, 2]);
    assert_eq!(r.len(), 0, "candidates are out until filed again");
    r.file(1, Verdict::Shared);
    assert_eq!(candidates(&mut r, 0, QueueUse::NONE), vec![1], "a shared host is judged at every collect");
}

#[test]
fn a_run_is_bounded_and_judges_no_entry_twice() {
    let mut r = Retiring::default();
    let mut out = Vec::new();
    for index in 0..5 {
        r.push(index);
    }
    r.begin();
    r.candidates(&Proof::NONE, &QueueUse::NONE, 3, &mut out);
    assert_eq!(out, vec![0, 1, 2], "release order, no more than asked");
    r.file(0, Verdict::Shared);
    r.file(1, Verdict::Clock { clock: 0, value: 1 });
    r.candidates(&Proof::NONE, &QueueUse::NONE, 3, &mut out);
    assert_eq!(out, vec![3, 4], "neither the shared nor the waiting one comes back at these clocks");
    assert_eq!(r.len(), 2);
    r.begin();
    r.candidates(&Proof::copy(1), &QueueUse::NONE, 3, &mut out);
    assert_eq!(out, vec![0, 1]);
}

/// A burst far past one run, in one shard (one thread books it) with some
/// entries still held by a queue: one collect frees all the others, in release
/// order.
#[test]
fn one_collect_frees_a_burst_longer_than_a_run() {
    let book = ResourceBook::new(Clocks::default());
    let count = 10 * super::book::COLLECT_RUN as u64 + 7;
    let keys: Vec<_> = (0..count).map(|_| book.create(gpu()).unwrap().0).collect();
    let hosts: Vec<u64> = keys.iter().map(|&key| book.with(key, |h, _| *h).unwrap()).collect();
    *book.backend().retired.lock().unwrap() = queues([1, 0, 0, 0, 0]);
    for (i, &key) in keys.iter().enumerate() {
        // Every tenth one waits for a later submission.
        book.release(key, queues([1 + u64::from(i % 10 == 0), 0, 0, 0, 0])).unwrap();
    }
    let (late, done): (Vec<_>, Vec<_>) = hosts.iter().enumerate().partition(|(i, _)| i % 10 == 0);
    let ids = |v: Vec<(usize, &u64)>| v.into_iter().map(|(_, &h)| h).collect::<Vec<_>>();
    assert_eq!(book.collect(), done.len());
    assert_eq!(std::mem::take(&mut *book.backend().destroyed.lock().unwrap()), ids(done));
    assert_eq!(book.len(), late.len());
    *book.backend().retired.lock().unwrap() = queues([2, 0, 0, 0, 0]);
    assert_eq!(book.collect(), late.len());
    assert!(book.is_empty());
}

/// The entry was judged held back by the copy clock; when that clock passes
/// the queue clock it books has moved back (a list opened below it): it is
/// judged again and waits, then goes when the queue clock passes too.
#[test]
fn an_entry_released_by_one_clock_is_judged_again_on_every_clock() {
    let book = ResourceBook::new(Clocks::default());
    let (key, _) = book.create(gpu()).unwrap();
    book.backend().fence.store(3, SeqCst);
    book.upload(key, &[1], Dst::Buffer { offset: 0 }).unwrap();
    book.release(key, queues([4, 0, 0, 0, 0])).unwrap();
    *book.backend().retired.lock().unwrap() = queues([4, 0, 0, 0, 0]);
    assert_eq!(book.collect(), 0, "the copy clock holds it");
    book.backend().copy.store(3, SeqCst);
    *book.backend().retired.lock().unwrap() = queues([2, 0, 0, 0, 0]);
    assert_eq!(book.collect(), 0, "the direct queue's retired value went back below its use");
    *book.backend().retired.lock().unwrap() = queues([4, 0, 0, 0, 0]);
    assert_eq!(book.collect(), 1);
    assert_eq!(book.len(), 0);
}

/// A collect inside the upload window sees a shared host (filed as held);
/// the upload then books its fence on the retiring entry: the next collect
/// judges it again and waits for that fence.
#[test]
fn a_shared_host_is_judged_again_and_waits_for_a_copy_booked_after_filing() {
    use std::sync::Arc;
    let book = Arc::new(ResourceBook::new(Clocks::default()));
    let (key, _) = book.create(gpu()).unwrap();
    book.backend().fence.store(7, SeqCst);
    let inner = Arc::clone(&book);
    super::book::hook::set_after_upload(move || {
        inner.release(key, 0).unwrap();
        assert_eq!(inner.collect(), 0, "the upload still holds the host");
    });
    book.upload(key, &[1], Dst::Buffer { offset: 0 }).unwrap();
    assert_eq!(book.collect(), 0, "the copy booked after filing holds it");
    book.backend().copy.store(7, SeqCst);
    assert_eq!(book.collect(), 1);
    assert_eq!(*book.backend().destroyed.lock().unwrap(), vec![0]);
}

/// Many entries with mixed uses, clocks moving both ways: every collect frees
/// exactly the entries the rule frees at that collect's clocks.
#[test]
fn collect_frees_exactly_what_the_rule_frees_at_each_collect() {
    let book = ResourceBook::new(Clocks::default());
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move |bound: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % bound
    };
    // (host id, copy value, queue use), still retiring.
    let mut retiring: Vec<(u64, u64, QueueUse)> = Vec::new();
    for round in 0..60 {
        for _ in 0..40 {
            let (key, _) = book.create(gpu()).unwrap();
            let host = book.with(key, |h, _| *h).unwrap();
            let copy = next(4) * next(30);
            if copy != 0 {
                book.backend().fence.store(copy, SeqCst);
                book.upload(key, &[1], Dst::Buffer { offset: 0 }).unwrap();
            }
            let mut used = [0; QUEUE_CLOCKS];
            for value in &mut used {
                *value = next(3) * next(30);
            }
            book.release(key, queues(used)).unwrap();
            retiring.push((host, copy, queues(used)));
        }
        let completed = next(30) + round / 2;
        let mut done = [0; QUEUE_CLOCKS];
        for value in &mut done {
            *value = next(30) + round / 2;
        }
        book.backend().copy.store(completed, SeqCst);
        *book.backend().retired.lock().unwrap() = queues(done);
        let mut expected: Vec<u64> = retiring
            .iter()
            .filter(|(_, copy, used)| *copy <= completed && used.passed(&queues(done)))
            .map(|(host, ..)| *host)
            .collect();
        retiring.retain(|(host, ..)| !expected.contains(host));
        let freed = book.collect();
        let mut got = std::mem::take(&mut *book.backend().destroyed.lock().unwrap());
        got.sort_unstable();
        expected.sort_unstable();
        assert_eq!(freed, expected.len(), "round {round}");
        assert_eq!(got, expected, "round {round}");
    }
    assert_eq!(book.len(), retiring.len());
}
