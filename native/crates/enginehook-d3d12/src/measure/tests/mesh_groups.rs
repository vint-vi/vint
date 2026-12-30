//! The group-count log: bounds, sums, the reader and the removal report.

use super::*;
use crate::error::Result;

struct Done;
impl FenceTimeline for Done {
    fn submit(&self, _: &crate::fence::Submit<'_, '_>, _: &mut dyn FnMut(u64)) -> Result<u64> {
        unreachable!("the log submits nothing")
    }
    fn completed(&self) -> Result<u64> {
        Ok(u64::MAX - 1)
    }
    fn wait_for(&self, _: u64, _: u32) -> Result<()> {
        Ok(())
    }
}

fn pool(record: usize, bound: u32) -> Execute {
    Execute { producer: Producer::Pool, phase: 67, record, bound, change: Change::Unseen }
}

#[test]
fn a_bound_rounds_each_instance_up_to_whole_entries() {
    assert_eq!(pool_bound(0, 200), 0);
    assert_eq!(pool_bound(3, 1), 192);
    assert_eq!(pool_bound(3, 64), 192);
    assert_eq!(pool_bound(3, 65), 384);
    assert_eq!(pool_bound(1024, 64), 65_536);
    // Past 32 bits it stays a number over the limit, not "unknown".
    assert_eq!(pool_bound(65_535, 32_767), 65_535 * 32_768);
    assert_eq!(pool_bound(u32::MAX, 32_767), UNKNOWN - 1);
}

#[test]
fn an_execute_survives_packing() {
    for producer in Producer::ALL {
        let e = Execute { producer, phase: 0xFF, record: 0x1230, bound: UNKNOWN, change: Change::Depth };
        assert_eq!(Execute::unpacked(e.record, e.packed()), e);
    }
}

#[test]
fn the_sums_keep_the_largest_and_count_what_is_over() {
    let mut s = Sums::default();
    s.add(5, pool(0x10, 70_000), Some(100), true);
    s.add(5, pool(0x20, 90), Some(65_536), true);
    s.add(5, pool(0x30, UNKNOWN), None, true);
    // The second read may see a record handed out again: it raises nothing.
    s.add(5, pool(0x40, 90), Some(80_000), false);
    assert_eq!((s.executes, s.unknown), (3, 1));
    assert_eq!((s.groups_over, s.bound_over, s.past_bound), (1, 1, 1));
    assert_eq!(s.groups.map(|m| (m.value, m.execute.record)), Some((65_536, 0x20)));
    assert_eq!(s.bound.map(|m| m.value), Some(70_000));
}

#[test]
fn the_rows_have_the_culling_columns() {
    let mut p = Period { frames: 60, lost: 2, ..Period::default() };
    p.sums[Producer::Pool as usize].add(1, pool(0x10, 4096), Some(2826), true);
    let text = rows(&p, 7);
    let columns = crate::measure::gpu_time::cull::TSV_HEADER.trim_end().split('\t').count();
    assert!(text.lines().all(|l| l.split('\t').count() == columns), "{text}");
    assert!(text.contains("7\tfinal-groups\tpool\t60\t1\t\t\t\t2826\t0\t67\n"), "{text}");
    assert!(text.contains("7\tgroup-bound\tpool\t60\t1\t\t\t\t4096\t0\t67\n"), "{text}");
    assert!(text.contains("7\tbound-bin\tpool/unseen/1025-65535\t60\t1\t"), "{text}");
    assert!(text.contains("7\tlost\tmesh-executes\t60\t2\t"), "{text}");
}

#[test]
fn empty_records_are_counted_once_and_apart_from_the_skipped_ones() {
    let mut p = Period { frames: 60, skipped: 7, ..Period::default() };
    let s = &mut p.sums[Producer::Pool as usize];
    let depth = Execute { change: Change::Depth, ..pool(0x10, 64) };
    s.add(1, depth, Some(0), true);
    s.add(1, depth, Some(3), true);
    // The second read of a frame and a record nobody can read count nothing.
    s.add(1, depth, Some(0), false);
    s.add(1, depth, None, true);
    let mut total = Period::default();
    merge(&mut total, &p);
    merge(&mut total, &p);
    let text = rows(&total, 7);
    assert!(text.contains("7\tempty-issued\tpool/depth\t120\t4\t\t\t\t\t2\t\n"), "{text}");
    assert!(text.contains("7\tempty-skipped\tpool\t120\t14\t\t\t\t\t\t\n"), "{text}");
    let columns = crate::measure::gpu_time::cull::TSV_HEADER.trim_end().split('\t').count();
    assert!(text.lines().all(|l| l.split('\t').count() == columns), "{text}");
}

/// A record that is empty at the first read and not at the second is told
/// apart from one that stays empty.
#[test]
fn a_record_filled_after_the_first_read_is_named() {
    let records = [[0u32, 1, 1, 0], [0, 1, 1, 0], [5, 1, 1, 0]].map(|r| r.map(AtomicU32::new));
    let frame = Frame::new();
    for (entry, record) in frame.entries.iter().zip(&records) {
        let e = pool(record.as_ptr() as usize, 64);
        entry.0.store(e.record, Ordering::Relaxed);
        entry.1.store(e.packed(), Ordering::Relaxed);
    }
    frame.entries[2].1.fetch_or(4 << TAG, Ordering::Relaxed);
    frame.used.store(3, Ordering::Release);
    let mut p = Period::default();
    read_log(&mut p, &frame, 0, true);
    assert_eq!((p.tagged[4], p.tagged.iter().sum::<u64>()), (5, 5));
    records[0][0].store(9, Ordering::Relaxed);
    read_log(&mut p, &frame, 0, false);
    let s = &p.sums[Producer::Pool as usize];
    assert_eq!((s.read.iter().sum::<u64>(), s.empty.iter().sum::<u64>(), s.refilled), (3, 2, 1));
}

/// The whole path on this process's memory: executes of a frame are read once
/// its fence passed, and the removal report names the worst records.
#[test]
fn a_presented_frame_is_read_and_reported() {
    let records: Vec<[u32; 4]> = vec![[70_001, 1, 1, 0], [12, 1, 1, 0], [9, 0, 1, 0]];
    let at = |i: usize| records[i].as_ptr() as usize;
    note(pool(at(0), 131_072));
    note(pool(at(1), 64));
    note(pool(at(2), 64));
    note(Execute { producer: Producer::Ring, phase: 65, record: 0, bound: 320, change: Change::Unseen });
    let key = Key { pixel: 1, ..Key::default() };
    executed(0x10, key);
    note(pool(0, 40));
    executed(0x10, key);
    // An execute nobody noted moves the comparison on.
    executed(0x10, Key { pixel: 2, ..key });
    note(pool(0, UNKNOWN));
    executed(0x10, key);
    let timeline: Arc<dyn FenceTimeline> = Arc::new(Done);
    present(&timeline, 41);
    let mut total = Period::default();
    for _ in 0..200 {
        merge(&mut total, &take());
        if total.frames > 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let sums = total.sums[Producer::Pool as usize];
    assert_eq!((sums.executes, sums.groups_over, sums.bound_over), (5, 1, 1));
    assert_eq!(sums.groups.map(|m| m.value), Some(70_001));
    assert_eq!(sums.bins[Change::None as usize][bin(40)], 1);
    assert_eq!(sums.bins[Change::Pixel as usize][bin(UNKNOWN)], 1);
    assert_eq!(total.sums[Producer::Ring as usize].bins[Change::Other as usize][bin(320)], 1);
    assert_eq!(total.sums[Producer::Ring as usize].bound.map(|m| m.value), Some(320));

    let mut text = String::new();
    report(&mut text);
    let worst = text.lines().find(|l| l.contains("mesh-groups   ")).expect("a record line");
    assert!(worst.contains("x=70001 bound=131072 OVER-LIMIT"), "{text}");
    assert!(text.contains("ring phase=65 record=0x0 x=unknown bound=320"), "{text}");
    assert!(text.contains("run largest count=70001"), "{text}");
    assert!(text.contains("frame=0 fence=41 executes=6"), "{text}");
}

#[test]
fn the_bins_split_at_their_largest_bound() {
    let names = [0, 1, 16, 17, 64, 65, 128, 129, 1024, 1025, 65_535, 65_536, UNKNOWN].map(|b| bin_name(bin(b)));
    let expected = ["0", "1-16", "1-16", "17-32", "33-64", "65-128", "65-128", "129-256", "513-1024", "1025-65535", "1025-65535", "65536+", "unknown"];
    assert_eq!(names, expected);
}
