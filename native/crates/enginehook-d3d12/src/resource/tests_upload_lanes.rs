//! Lane bookkeeping with fake lists (no device): one list per value per
//! lane, parking across a raise, splits, take and retirement, the bound,
//! and the value every record lands in under a concurrent submit.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;

/// A list that keeps the values recorded into it.
struct FakeList {
    id: u32,
    open: bool,
    records: Vec<u64>,
}

impl LaneList for FakeList {
    type Handle = (u32, Vec<u64>);

    fn close(&mut self) -> Result<(), Refusal> {
        assert!(self.open, "a list is closed once");
        self.open = false;
        Ok(())
    }

    fn handle(&self) -> Self::Handle {
        assert!(!self.open, "the submit executes closed lists only");
        (self.id, self.records.clone())
    }
}

#[derive(Default)]
struct FakeMake {
    lists: AtomicU32,
    allocators: AtomicU32,
    resets: AtomicU32,
}

impl MakeAllocator<u32> for FakeMake {
    fn allocator(&self, _engine: Engine) -> Result<u32, Refusal> {
        Ok(self.allocators.fetch_add(1, Ordering::Relaxed) + 1)
    }

    fn reset(&self, _allocator: &u32) -> Result<(), Refusal> {
        self.resets.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

impl Make<FakeList, u32> for FakeMake {
    fn list(&self, _engine: Engine, _on: &u32, spare: Option<FakeList>) -> Result<FakeList, Refusal> {
        let id = spare.map_or_else(|| self.lists.fetch_add(1, Ordering::Relaxed) + 1, |l| l.id);
        Ok(FakeList { id, open: true, records: Vec::new() })
    }
}

type FakeLane = Lane<FakeList, u32>;

/// Records one entry of `value` naming `key` (0: none) on `lane`'s copy
/// stream.
fn record(lane: &mut FakeLane, make: &FakeMake, order: &Order, key: usize, value: u64) -> Result<u64, Refusal> {
    record_on(lane, make, order, key, value, Engine::Copy)
}

fn record_on(lane: &mut FakeLane, make: &FakeMake, order: &Order, key: usize, value: u64, engine: Engine) -> Result<u64, Refusal> {
    let mut section = order.enter([key, 0]);
    let (_, ticket) = lane.list_for(make, order, &mut section, value, engine, || 0)?;
    lane.work.last_mut().unwrap().streams[engine.index()].parts.last_mut().unwrap().list.records.push(value);
    section.mark(value, ticket, engine);
    Ok(ticket)
}

type Out = Vec<(u64, u64, (u32, Vec<u64>), bool)>;

fn take_both(lane: &mut FakeLane, upto: u64) -> [Out; 2] {
    let mut out = [Vec::new(), Vec::new()];
    lane.take(upto, None, &mut out).unwrap();
    out
}

/// The copy lists taken (no direct record in these tests).
fn take(lane: &mut FakeLane, upto: u64) -> Out {
    let [copy, direct] = take_both(lane, upto);
    assert!(direct.is_empty(), "no direct record");
    copy
}

#[test]
fn records_of_one_value_share_one_list_taken_closed() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    let first = record(&mut lane, &make, &order, 64, 1).unwrap();
    let second = record(&mut lane, &make, &order, 128, 1).unwrap();
    assert_eq!(first, second, "one segment");
    let out = take(&mut lane, 1);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].2.1, [1, 1]);
    assert!(lane.values().is_empty());
    assert_eq!(lane.retired(), 1, "kept until the fence passes");
}

#[test]
fn a_record_after_a_raise_parks_the_previous_value() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    record(&mut lane, &make, &order, 64, 1).unwrap();
    // A submit raised the value to 2 and has not visited this lane yet.
    record(&mut lane, &make, &order, 64, 2).unwrap();
    assert_eq!(lane.values(), [1, 2]);
    let out = take(&mut lane, 1);
    assert_eq!(out.len(), 1, "the submit of 1 takes only value 1");
    assert_eq!(out[0].2.1, [1]);
    assert_eq!(lane.values(), [2]);
    assert_eq!(make.allocators.load(Ordering::Relaxed), 1, "closed, so the next value shares its allocator");
    let out = take(&mut lane, 2);
    assert_eq!(out[0].2.1, [2]);
}

#[test]
fn a_split_orders_the_lanes_by_resource_record_order() {
    let (make, order) = (FakeMake::default(), Order::default());
    let (mut a, mut b) = (FakeLane::default(), FakeLane::default());
    let a1 = record(&mut a, &make, &order, 64, 1).unwrap();
    let b1 = record(&mut b, &make, &order, 128, 1).unwrap();
    // `a` records the resource `b` recorded last: a new segment after `b`.
    let a2 = record(&mut a, &make, &order, 128, 1).unwrap();
    assert!(a1 < b1 && b1 < a2);
    let mut all = take(&mut a, 1);
    all.extend(take(&mut b, 1));
    all.sort_by_key(|p| p.1);
    assert_eq!(all.iter().map(|p| p.1).collect::<Vec<_>>(), [a1, b1, a2]);
    assert_eq!(make.allocators.load(Ordering::Relaxed), 2, "the split reuses its lane's allocator");
}

/// The held lane: each record leaves on its own, runs at the value it is sent
/// at, and its list comes back only when the fence passes that one.
#[test]
fn a_held_record_leaves_alone_and_retires_at_the_value_it_is_sent_at() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    record(&mut lane, &make, &order, 64, 2).unwrap();
    record(&mut lane, &make, &order, 64, 4).unwrap();
    let mut out = [Vec::new(), Vec::new()];
    lane.take(2, Some(7), &mut out).unwrap();
    assert_eq!(out[0].iter().map(|p| p.0).collect::<Vec<_>>(), [7]);
    assert_eq!(lane.values(), [4], "the next one stays");
    let mut section = order.enter([0, 0]);
    lane.list_for(&make, &order, &mut section, 5, Engine::Copy, || 6).unwrap();
    assert_eq!(lane.retired(), 1, "the fence passed the value it was given, not the one it runs at");
    lane.list_for(&make, &order, &mut section, 8, Engine::Copy, || 7).unwrap();
    assert_eq!(lane.retired(), 0);
}

#[test]
fn a_value_below_the_lane_value_is_late() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    record(&mut lane, &make, &order, 0, 2).unwrap();
    assert_eq!(record(&mut lane, &make, &order, 0, 1).unwrap_err(), ORDER_LATE);
}

#[test]
fn lists_and_their_allocator_return_once_the_fence_passes() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    record(&mut lane, &make, &order, 0, 1).unwrap();
    take(&mut lane, 1);
    // Value 1 not complete: a new list on the same allocator, not reset.
    let mut section = order.enter([0, 0]);
    lane.list_for(&make, &order, &mut section, 2, Engine::Copy, || 0).unwrap();
    assert_eq!((make.allocators.load(Ordering::Relaxed), make.resets.load(Ordering::Relaxed)), (1, 0));
    take(&mut lane, 2);
    // Both complete: recycled.
    lane.list_for(&make, &order, &mut section, 3, Engine::Copy, || 2).unwrap();
    assert_eq!((make.allocators.load(Ordering::Relaxed), make.resets.load(Ordering::Relaxed)), (1, 1));
    assert_eq!(make.lists.load(Ordering::Relaxed), 2);
    assert_eq!(lane.retired(), 0);
}

#[test]
fn the_bound_is_due_at_batch_bytes() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    record(&mut lane, &make, &order, 0, 1).unwrap();
    assert!(!lane.note(BATCH_BYTES - 1, None));
    assert!(lane.note(1, None));
}

/// The timeline's protocol with fake lists: recorders read the value under
/// their lane and section; a submitter raises the value, then takes every
/// lane. Every record lands in the submit of the value it read: none lost,
/// none in a later or earlier submit.
#[test]
fn a_record_lands_in_the_submit_of_the_value_it_read() {
    let make = Arc::new(FakeMake::default());
    let order = Arc::new(Order::default());
    let lanes: Arc<Vec<Mutex<FakeLane>>> = Arc::new((0..4).map(|_| Mutex::new(FakeLane::default())).collect());
    let open = Arc::new(AtomicU64::new(1));
    let returned = Arc::new(AtomicU64::new(0));
    let recorders: Vec<_> = (0..4)
        .map(|t| {
            let (make, order, lanes, open, returned) =
                (Arc::clone(&make), Arc::clone(&order), Arc::clone(&lanes), Arc::clone(&open), Arc::clone(&returned));
            std::thread::spawn(move || {
                for i in 0..3_000usize {
                    let mut lane = lanes[(t + i) % 4].lock().unwrap();
                    let key = (i % 5 + 1) * 64;
                    let mut section = order.enter([key, 0]);
                    let value = open.load(Ordering::SeqCst);
                    let (_, ticket) = lane.list_for(&*make, &order, &mut section, value, Engine::Copy, || 0).unwrap();
                    lane.work.last_mut().unwrap().streams[0].parts.last_mut().unwrap().list.records.push(value);
                    section.mark(value, ticket, Engine::Copy);
                    returned.fetch_add(1, Ordering::Relaxed);
                }
            })
        })
        .collect();
    let mut taken = 0usize;
    let mut submit = |lanes: &Vec<Mutex<FakeLane>>| {
        let w = open.load(Ordering::SeqCst);
        open.store(w + 1, Ordering::SeqCst);
        for lane in lanes {
            let mut lane = lane.lock().unwrap();
            for (_, _, (_, records), _) in take(&mut lane, w) {
                assert!(records.iter().all(|&v| v == w), "submit {w} took {records:?}");
                taken += records.len();
            }
            // Retire at once: the fake GPU completed every submit.
            lane.reap(w);
        }
    };
    while recorders.iter().any(|r| !r.is_finished()) {
        submit(&lanes);
    }
    for r in recorders {
        r.join().unwrap();
    }
    submit(&lanes);
    assert_eq!(taken as u64, returned.load(Ordering::Relaxed), "no record lost");
    assert_eq!(taken, 4 * 3_000);
}

#[test]
fn a_value_keeps_one_allocator_and_list_per_engine() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    // The RT discard (direct), then buffers and a COMMON texture (copy).
    let d = record_on(&mut lane, &make, &order, 64, 1, Engine::Direct).unwrap();
    let c1 = record_on(&mut lane, &make, &order, 64, 1, Engine::Copy).unwrap();
    let c2 = record_on(&mut lane, &make, &order, 128, 1, Engine::Copy).unwrap();
    assert_eq!(c1, c2, "one copy segment");
    assert_ne!(d, c1);
    assert_eq!(make.allocators.load(Ordering::Relaxed), 2, "one allocator per engine used");
    let [copy, direct] = take_both(&mut lane, 1);
    assert_eq!((copy.len(), direct.len()), (1, 1));
    assert_eq!(copy[0].2.1, [1, 1]);
    assert_eq!(direct[0].2.1, [1]);
    // A copy-only value later recycles only the copy allocator.
    lane.reap(1);
    record(&mut lane, &make, &order, 0, 2).unwrap();
    assert_eq!(make.allocators.load(Ordering::Relaxed), 2, "recycled");
    assert_eq!(make.resets.load(Ordering::Relaxed), 1, "the direct allocator stays as it is");
}

#[test]
fn a_direct_record_after_a_copy_record_of_one_resource_stops_by_name() {
    let (make, order) = (FakeMake::default(), Order::default());
    let (mut a, mut b) = (FakeLane::default(), FakeLane::default());
    record_on(&mut a, &make, &order, 64, 1, Engine::Copy).unwrap();
    assert_eq!(record_on(&mut b, &make, &order, 64, 1, Engine::Direct).unwrap_err(), DIRECT_AFTER_COPY);
    assert!(record_on(&mut b, &make, &order, 64, 2, Engine::Direct).is_ok(), "the next value is ordered by the queues");
}

#[test]
fn a_raise_parks_both_engines_closed() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    record_on(&mut lane, &make, &order, 64, 1, Engine::Direct).unwrap();
    record_on(&mut lane, &make, &order, 128, 1, Engine::Copy).unwrap();
    record_on(&mut lane, &make, &order, 64, 2, Engine::Copy).unwrap();
    // `handle` asserts every taken list is closed.
    let [copy, direct] = take_both(&mut lane, 1);
    assert_eq!((copy.len(), direct.len()), (1, 1));
    assert_eq!(lane.values(), [2]);
}

#[test]
fn a_submit_above_a_parked_value_takes_both_with_their_values() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    record(&mut lane, &make, &order, 64, 1).unwrap();
    // A join raised the open value from 1 to 3 without a submit.
    record(&mut lane, &make, &order, 128, 3).unwrap();
    let out = take(&mut lane, 3);
    assert_eq!(out.iter().map(|p| p.0).collect::<Vec<_>>(), [1, 3], "each list keeps the value it was recorded at");
    assert!(lane.values().is_empty());
}

/// The copy queue takes no barrier, so a second copy into one resource at
/// one value starts an execute call of its own, on the same lane as on
/// another; the next value needs none.
#[test]
fn a_resource_copied_again_at_one_value_starts_an_execute_call() {
    let (make, order) = (FakeMake::default(), Order::default());
    let (mut a, mut b) = (FakeLane::default(), FakeLane::default());
    let first = record(&mut a, &make, &order, 64, 1).unwrap();
    record(&mut b, &make, &order, 128, 1).unwrap();
    let again = record(&mut a, &make, &order, 64, 1).unwrap();
    assert!(first < again, "not the segment of the first copy");
    let other = record(&mut b, &make, &order, 64, 1).unwrap();
    assert!(again < other);
    let mut all = take(&mut a, 1);
    all.extend(take(&mut b, 1));
    all.sort_by_key(|p| p.1);
    assert_eq!(all.iter().map(|p| p.3).collect::<Vec<_>>(), [false, false, true, true]);
    record(&mut a, &make, &order, 64, 2).unwrap();
    assert_eq!(take(&mut a, 2).iter().map(|p| p.3).collect::<Vec<_>>(), [false], "the fence orders values");
}

#[test]
fn one_cut_serves_every_resource_recorded_before_it() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    for key in [64, 128, 192] {
        record(&mut lane, &make, &order, key, 1).unwrap();
    }
    let cut = record(&mut lane, &make, &order, 64, 1).unwrap();
    assert_eq!(record(&mut lane, &make, &order, 128, 1).unwrap(), cut, "already in a later call");
    assert_eq!(record(&mut lane, &make, &order, 192, 1).unwrap(), cut);
    assert_eq!(take(&mut lane, 1).len(), 2);
}

#[test]
fn two_reads_of_one_resource_share_a_call_and_a_write_after_them_does_not() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    let mut on = |key: usize, read: bool| {
        let mut section = order.enter_reading([key, 0], [read, false], [Region::WHOLE; 2]);
        let (_, ticket) = lane.list_for(&make, &order, &mut section, 1, Engine::Copy, || 0).unwrap();
        section.mark(1, ticket, Engine::Copy);
        ticket
    };
    let read = on(64, true);
    assert_eq!(on(64, true), read);
    let write = on(64, false);
    assert!(write > read);
    assert!(on(64, true) > write, "a read of what the call before wrote");
}

/// Lanes recording at random over few resources: executed in ticket order
/// and cut into calls, no call holds two records of one resource.
#[test]
fn no_execute_call_holds_two_writes_of_one_resource() {
    let (make, order) = (Arc::new(FakeMake::default()), Arc::new(Order::default()));
    let lanes: Vec<_> = (0..4)
        .map(|t| {
            let (make, order) = (Arc::clone(&make), Arc::clone(&order));
            std::thread::spawn(move || {
                let mut lane = FakeLane::default();
                for i in 0..500usize {
                    let key = ((i * 7 + t * 3) % 11 + 1) * 64;
                    let mut section = order.enter([key, 0]);
                    let (_, ticket) = lane.list_for(&*make, &order, &mut section, 1, Engine::Copy, || 0).unwrap();
                    lane.work.last_mut().unwrap().streams[0].parts.last_mut().unwrap().list.records.push(key as u64);
                    section.mark(1, ticket, Engine::Copy);
                }
                take(&mut lane, 1)
            })
        })
        .collect();
    let taken: Out = lanes.into_iter().flat_map(|lane| lane.join().unwrap()).collect();
    let groups = super::super::upload_queues::by_value([taken, Vec::new()]);
    let group = &groups[0];
    let mut records = 0;
    for call in super::super::upload_queues::calls(group.copy.len(), &group.cuts) {
        let mut keys: Vec<u64> = group.copy[call].iter().flat_map(|(_, r)| r.iter().copied()).collect();
        records += keys.len();
        keys.sort_unstable();
        assert!(keys.windows(2).all(|k| k[0] != k[1]), "one resource twice in a call: {keys:?}");
    }
    assert_eq!(records, 4 * 500);
}

/// Records `region` of `key` at `value` on `lane`'s copy stream, as the
/// uploader does.
fn touch(lane: &mut FakeLane, make: &FakeMake, order: &Order, key: usize, region: Region, read: bool, value: u64) -> u64 {
    let mut section = order.enter_reading([key, 0], [read, false], [region, Region::WHOLE]);
    let (_, ticket) = lane.list_for(make, order, &mut section, value, Engine::Copy, || 0).unwrap();
    section.mark(value, ticket, Engine::Copy);
    ticket
}

/// The title's steady frame: two textures of 7 mips the CPU writes mip by
/// mip. One call for all of them; writing them again at the same value takes
/// one more, not one per mip.
#[test]
fn the_mips_of_a_chain_share_a_call_and_a_second_round_takes_one_more() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    for _round in 0..2 {
        for key in [64, 128] {
            for mip in 0..7 {
                touch(&mut lane, &make, &order, key, Region::subresources(7, mip, 1), false, 1);
            }
        }
    }
    assert_eq!(take(&mut lane, 1).iter().map(|p| p.3).collect::<Vec<_>>(), [false, true]);
}

#[test]
fn a_mip_copy_reads_beside_an_upload_and_after_one_it_needs() {
    let (make, order, mut lane) = (FakeMake::default(), Order::default(), FakeLane::default());
    let upload = touch(&mut lane, &make, &order, 64, Region::subresources(10, 0, 2), false, 1);
    let kept = touch(&mut lane, &make, &order, 64, Region::mips(4, 6, 1), true, 1);
    assert_eq!(kept, upload, "other mips");
    assert!(touch(&mut lane, &make, &order, 64, Region::mips(1, 9, 1), true, 1) > upload, "it reads what the upload wrote");
}

/// Four lanes recording random parts, reads and writes, of few resources
/// (more parts than are remembered): no call holds two records that meet, one
/// of them writing, and records that meet execute in record order.
#[test]
fn no_execute_call_holds_two_records_that_meet() {
    type Entry = (usize, Region, bool, u64);
    let (make, order) = (Arc::new(FakeMake::default()), Arc::new(Order::default()));
    let (seq, log) = (Arc::new(AtomicU64::new(0)), Arc::new(Mutex::new(Vec::<Entry>::new())));
    let lanes: Vec<_> = (0..4u64)
        .map(|t| {
            let (make, order, seq, log) = (Arc::clone(&make), Arc::clone(&order), Arc::clone(&seq), Arc::clone(&log));
            std::thread::spawn(move || {
                let mut lane = FakeLane::default();
                let mut state = 0x2545_F491_4F6C_DD1D ^ (t + 1);
                let mut rand = move |n: u64| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    state % n
                };
                for _ in 0..500 {
                    let key = (rand(6) as usize + 1) * 64;
                    let region = match rand(3) {
                        0 => Region::bytes(rand(20) * 100, 60 + rand(80)),
                        1 => Region::bytes(rand(20) * 100, 10),
                        _ => Region::subresources(5, rand(20) as u32, 1 + rand(6) as u32),
                    };
                    let read = rand(3) == 0;
                    let mut section = order.enter_reading([key, 0], [read, false], [region, Region::WHOLE]);
                    let (_, ticket) = lane.list_for(&*make, &order, &mut section, 1, Engine::Copy, || 0).unwrap();
                    let at = {
                        let mut log = log.lock().unwrap();
                        log.push((key, region, read, seq.fetch_add(1, Ordering::SeqCst)));
                        log.len() as u64 - 1
                    };
                    lane.work.last_mut().unwrap().streams[0].parts.last_mut().unwrap().list.records.push(at);
                    section.mark(1, ticket, Engine::Copy);
                }
                take(&mut lane, 1)
            })
        })
        .collect();
    let taken: Out = lanes.into_iter().flat_map(|lane| lane.join().unwrap()).collect();
    let log = log.lock().unwrap();
    let groups = super::super::upload_queues::by_value([taken, Vec::new()]);
    let group = &groups[0];
    let calls: Vec<Vec<Entry>> = super::super::upload_queues::calls(group.copy.len(), &group.cuts)
        .into_iter()
        .map(|call| group.copy[call].iter().flat_map(|(_, r)| r.iter().map(|&i| log[i as usize])).collect())
        .collect();
    assert_eq!(calls.iter().map(Vec::len).sum::<usize>(), 4 * 500);
    let meet = |a: &Entry, b: &Entry| a.0 == b.0 && !(a.2 && b.2) && a.1.meets(&b.1);
    for (i, call) in calls.iter().enumerate() {
        for (n, a) in call.iter().enumerate() {
            assert!(!call[n + 1..].iter().any(|b| meet(a, b)), "two records of a call meet: {a:?}");
            for b in calls[i + 1..].iter().flatten() {
                assert!(!meet(a, b) || a.3 < b.3, "out of record order: {a:?} {b:?}");
            }
        }
    }
}
