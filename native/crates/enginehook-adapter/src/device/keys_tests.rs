use std::sync::Arc;
use std::thread;

use super::*;

fn key(index: u32) -> Key {
    Key {
        index,
        generation: index.wrapping_mul(7) + 1,
    }
}

const UP: Purpose = Purpose::Upload {
    persistent_map: true,
};

#[test]
fn insert_get_remove() {
    let keys = ResourceKeys::new();
    assert!(keys.is_empty());
    keys.insert_buffer(0x1000, key(1), UP, 0xABC0).unwrap();
    keys.insert(0x2000, key(2)).unwrap();
    assert_eq!(keys.len(), 2);
    let e = keys.entry(0x1000).unwrap();
    assert_eq!((e.key, e.purpose, e.mapped), (key(1), Some(UP), 0xABC0));
    assert_eq!(keys.entry(0x2000).unwrap().purpose, None);
    assert_eq!(keys.get(0x3000), None);
    assert_eq!(keys.remove(0x1000), Some(key(1)));
    assert_eq!(keys.get(0x1000), None);
    assert_eq!(keys.remove(0x1000), None);
    assert_eq!(keys.len(), 1);
}

#[test]
fn a_duplicate_pointer_is_refused_and_keeps_its_entry() {
    let keys = ResourceKeys::new();
    keys.insert(0x1000, key(1)).unwrap();
    assert_eq!(keys.insert(0x1000, key(2)), Err(POINTER_REUSED));
    assert_eq!(keys.get(0x1000), Some(key(1)));
}

#[test]
fn every_purpose_round_trips() {
    let keys = ResourceKeys::new();
    for (i, p) in [
        Purpose::GpuOnly,
        UP,
        Purpose::Upload {
            persistent_map: false,
        },
        Purpose::Readback,
        Purpose::CpuOnly,
    ]
    .into_iter()
    .enumerate()
    {
        keys.insert_buffer(0x1000 + i * 16, key(i as u32), p, 0).unwrap();
        assert_eq!(keys.entry(0x1000 + i * 16).unwrap().purpose, Some(p));
    }
}

#[test]
fn colliding_chains_survive_removals_and_slots_are_reused() {
    let keys = ResourceKeys::new();
    // Pointers that share a home slot (same value after the hash) are found
    // by scanning; build a long run by brute force.
    let table = keys.table();
    let target = table.home(0x10_0000);
    let mut run = vec![];
    let mut p = 0x10_0000usize;
    while run.len() < 6 {
        if table.home(p) == target {
            run.push(p);
        }
        p += 16;
    }
    for (i, &p) in run.iter().enumerate() {
        keys.insert(p, key(i as u32)).unwrap();
    }
    // Remove from the middle: the rest of the chain is still reachable.
    keys.remove(run[2]).unwrap();
    for (i, &p) in run.iter().enumerate() {
        assert_eq!(keys.get(p), (i != 2).then(|| key(i as u32)));
    }
    // The freed slot is reused; removing everything leaves an empty table.
    keys.insert(run[2], key(99)).unwrap();
    assert_eq!(keys.get(run[2]), Some(key(99)));
    for &p in &run {
        keys.remove(p).unwrap();
    }
    assert!(keys.is_empty());
    assert!(keys.table().slots.iter().all(|s| s.ptr.load(Ordering::Relaxed) == EMPTY));
}

#[test]
fn null_and_marker_pointers_never_match() {
    let keys = ResourceKeys::new();
    assert_eq!(keys.get(0), None);
    assert_eq!(keys.get(TOMBSTONE), None);
    assert_eq!(keys.remove(0), None);
}

#[test]
fn concurrent_create_lock_release_never_tears_an_entry() {
    let keys = Arc::new(ResourceKeys::new());
    let writers: Vec<_> = (0..4usize)
        .map(|t| {
            let keys = Arc::clone(&keys);
            thread::spawn(move || {
                for round in 0..20_000usize {
                    // Distinct pointers per thread, heavy reuse across rounds.
                    let ptr = 0x4000_0000 + (t * 64 + round % 64) * 16;
                    let k = key((t * 100_000 + round) as u32);
                    // mapped always equals a function of the key.
                    let mapped = k.index as usize * 0x10 + 0x10;
                    if keys.insert_buffer(ptr, k, UP, mapped).is_ok() {
                        let e = keys.entry(ptr).expect("own entry visible");
                        assert_eq!(e.key, k);
                        assert_eq!(keys.remove(ptr), Some(k));
                    }
                }
            })
        })
        .collect();
    let readers: Vec<_> = (0..4usize)
        .map(|_| {
            let keys = Arc::clone(&keys);
            thread::spawn(move || {
                for round in 0..200_000usize {
                    let ptr = 0x4000_0000 + (round % 256) * 16;
                    if let Some(e) = keys.entry(ptr) {
                        // A torn read would pair a key with another's mapping.
                        assert_eq!(e.mapped, e.key.index as usize * 0x10 + 0x10);
                        assert_eq!(e.purpose, Some(UP));
                    }
                }
            })
        })
        .collect();
    for h in writers.into_iter().chain(readers) {
        h.join().unwrap();
    }
    assert!(keys.is_empty());
}

#[test]
fn the_table_grows_past_its_first_size_and_keeps_every_entry() {
    let keys = ResourceKeys::with_bits(4, MAX_BITS);
    // Four times the first table's slots: three doublings.
    let n = 4 << 4;
    for i in 0..n {
        keys.insert(0x1_0000 + i * 16, key(i as u32)).unwrap();
    }
    assert_eq!(keys.table().bits, 4 + 3);
    assert_eq!(keys.len(), n);
    for i in 0..n {
        assert_eq!(keys.get(0x1_0000 + i * 16), Some(key(i as u32)));
    }
    // Removals and reinserts land in the grown table.
    assert_eq!(keys.remove(0x1_0000), Some(key(0)));
    assert_eq!(keys.get(0x1_0000), None);
    keys.insert(0x1_0000, key(7)).unwrap();
    assert_eq!(keys.get(0x1_0000), Some(key(7)));
}

#[test]
fn a_long_session_of_creates_and_releases_never_fills() {
    let keys = ResourceKeys::with_bits(4, MAX_BITS);
    // Many more creates than slots, a bounded live set: tombstones are reused
    // and the table stays at the size the live set needs.
    for round in 0..10_000usize {
        let p = 0x2_0000 + round * 16;
        keys.insert(p, key(round as u32)).unwrap();
        if round >= 5 {
            let old = p - 5 * 16;
            assert_eq!(keys.remove(old), Some(key((round - 5) as u32)));
        }
    }
    assert_eq!(keys.len(), 5);
    assert_eq!(keys.table().bits, 4);
}

#[test]
fn readers_see_every_live_entry_while_the_table_grows() {
    let keys = Arc::new(ResourceKeys::with_bits(4, MAX_BITS));
    // A fixed set inserted first must stay visible to every lookup while a
    // writer forces several doublings.
    for i in 0..4usize {
        keys.insert(0x7000_0000 + i * 16, key(i as u32)).unwrap();
    }
    let reader = {
        let keys = Arc::clone(&keys);
        thread::spawn(move || {
            for round in 0..200_000usize {
                let i = round % 4;
                assert_eq!(keys.get(0x7000_0000 + i * 16), Some(key(i as u32)));
            }
        })
    };
    for i in 0..4096usize {
        keys.insert(0x1000_0000 + i * 16, key(1000 + i as u32)).unwrap();
    }
    reader.join().unwrap();
    assert!(keys.table().bits >= 13);
}

#[test]
fn past_the_largest_table_the_map_refuses_by_name() {
    let keys = ResourceKeys::with_bits(4, 5);
    // 8 live fill the first table, 16 the one doubling allowed.
    for i in 0..16usize {
        keys.insert(0x1_0000 + i * 16, key(i as u32)).unwrap();
    }
    assert_eq!(keys.insert(0x9000_0000, key(1)), Err(KEYS_FULL));
    assert_eq!(keys.get(0x1_0000 + 16), Some(key(1)));
}
