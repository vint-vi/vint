use super::*;

#[test]
fn a_frame_counts_once_for_each_kind() {
    let slot = Slot::new();
    slot.start(0x1000, LARGE);
    for (what, frame) in [(Use::Clear, 5), (Use::Target, 5), (Use::Target, 5), (Use::Target, 6), (Use::Read, 9)] {
        slot.used(what, frame);
    }
    let mut row = String::new();
    slot.row("live", 9, &mut row);
    let head = format!("live\t0x1000\t{LARGE}\t9\t3\t5\t9");
    assert_eq!(row, format!("{head}\t2\t0\t1\t1\t0\t0\t0\t0\t0\t1\t0\t1\t1\t0\t0\t0\t0\t0\n"));
    slot.start(0x2000, LARGE);
    assert_eq!((slot.any.load(Relaxed), slot.first.load(Relaxed)), (0, 0));
}

#[test]
fn places_are_found_replaced_and_forgotten() {
    let places: Places<64> = Places::new();
    assert!(!places.maybe(0x7FF0_1000) && places.get(0x7FF0_1000).is_none());
    assert!(places.put(0x7FF0_1000, View::Object, 3) && places.put(0x7FF0_1020, View::Read, 3) && places.put(0x7FF0_1040, View::Unordered, 511));
    assert!(places.maybe(0x7FF0_1020));
    assert_eq!(places.get(0x7FF0_1040), Some((511, View::Unordered as u64)));
    assert!(places.put(0x7FF0_1020, View::Unordered, 4));
    assert_eq!(places.get(0x7FF0_1020), Some((4, View::Unordered as u64)));
    places.clear(3);
    assert!(places.get(0x7FF0_1000).is_none());
    places.remove(0x7FF0_1020);
    assert!(places.get(0x7FF0_1020).is_none() && places.get(0x7FF0_1040).is_some());
    // A place given back is used again.
    assert!(places.put(0x7FF0_1000, View::Read, 1) && places.get(0x7FF0_1000).is_some());
}

/// The module's own tables: one test, so nothing else moves them.
#[test]
#[cfg(feature = "telemetry")]
fn a_view_leads_to_its_resource_until_it_is_gone() {
    let slot = |at: usize| KNOWN.get(at as u64);
    made(0x5000_0000, LARGE - 1);
    assert!(slot(0x5000_0000).is_none());
    made(0x5000_0000, LARGE);
    viewed(0x6000_0000, 0x5000_0000, View::Unordered);
    copied(0x6000_0000, 0x6100_0000, 2, 32);
    let (index, view) = slot(0x6100_0000).unwrap();
    assert_eq!((slot(0x5000_0000).unwrap().0, view), (index, View::Unordered as u64));
    used(0x5000_0000, Use::CopyTo);
    tabled(0x6100_0000);
    tabled(0x6100_0020);
    let count = |what: Use| TABLE[index].frames[what as usize].load(Relaxed);
    assert_eq!((count(Use::CopyTo), count(Use::Unordered), count(Use::Read)), (1, 1, 0));
    // The descriptor is written again for something else.
    viewed(0x6100_0000, 0, View::Read);
    assert!(slot(0x6100_0000).is_none() && slot(0x6000_0000).is_some());
    gone(0x5000_0000);
    assert!(slot(0x5000_0000).is_none() && slot(0x6000_0000).is_none());
    assert!(CHANGES.lock().unwrap().contains("gone\t0x50000000\t"));
}
