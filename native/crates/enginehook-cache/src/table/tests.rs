use super::*;

pub(super) fn k(n: u32) -> Key {
    Key::new(n % 50, u64::from(n) * 4096, 100 + n % 7, 1).unwrap()
}

pub(super) fn e(n: u32) -> Entry {
    Entry { pack: 0, offset: u64::from(n) * 11, stored_len: n + 1, raw_len: n * 2 + 1, kind: 4, checksum: u64::from(n) ^ 0xABCD }
}

/// A final manifest of the first `n` entries.
pub(super) fn build_image(n: u32) -> Vec<u8> {
    let mut all: Vec<_> = (0..n).map(|i| (k(i), e(i))).collect();
    Table::encode(&Table::empty(), &mut all, 12345, true, 0)
}

fn build(n: u32, final_: bool) -> Table {
    let mut all: Vec<_> = (0..n).map(|i| (k(i), e(i))).collect();
    Table::parse(&Table::encode(&Table::empty(), &mut all, 12345, final_, 0)).unwrap()
}

#[test]
fn round_trip_lookup_hits_misses_first_and_last() {
    let t = build(5000, true);
    assert_eq!((t.len(), t.data_len(), t.is_final()), (5000, 12345, true));
    for i in 0..5000 {
        assert_eq!(t.get(k(i)), Some(e(i)), "key {i}");
    }
    assert_eq!(t.get(k(5000)), None);
    assert_eq!(t.get(k(1_000_000)), None);
    // First and last records in sort order are found.
    let items: Vec<_> = t.iter().collect();
    let (first, last) = (items[0], items[items.len() - 1]);
    assert_eq!(t.get(first.0), Some(first.1));
    assert_eq!(t.get(last.0), Some(last.1));
    assert!(items.windows(2).all(|w| mix(w[0].0) <= mix(w[1].0)));
    assert!(!build(3, false).is_final());
}

#[test]
fn empty_and_tiny_tables() {
    assert_eq!(Table::empty().get(k(1)), None);
    let one = build(1, true);
    assert_eq!(one.get(k(0)), Some(e(0)));
    assert_eq!(one.get(k(1)), None);
    let zero = build(0, true);
    assert!(zero.len() == 0 && zero.get(k(0)).is_none());
}

#[test]
fn merging_fresh_entries_keeps_the_order() {
    let base = build(1000, false);
    let mut fresh: Vec<_> = (1000..1500).map(|i| (k(i), e(i))).collect();
    let merged = Table::parse(&Table::encode(&base, &mut fresh, 99, true, 0)).unwrap();
    assert_eq!(merged.len(), 1500);
    for i in 0..1500 {
        assert_eq!(merged.get(k(i)), Some(e(i)));
    }
}

#[test]
fn damage_is_refused_by_name() {
    let mut all: Vec<_> = (0..10).map(|i| (k(i), e(i))).collect();
    let good = Table::encode(&Table::empty(), &mut all, 1, true, 0);
    for at in [0usize, 9, 20, 40, 70, 200, good.len() - 1] {
        let mut bad = good.clone();
        bad[at] ^= 1;
        assert_eq!(Table::parse(&bad).err(), Some(CACHE_STORE_CORRUPT), "byte {at}");
    }
    assert_eq!(Table::parse(&good[..good.len() - 3]).err(), Some(CACHE_STORE_CORRUPT));
    assert_eq!(Table::parse(&[]).err(), Some(CACHE_STORE_CORRUPT));
}

/// Lookup cost over 1.3M keys; printed, asserted loosely (no I/O at all).
#[test]
fn lookup_speed_for_1_3m_keys() {
    const N: u32 = 1_300_000;
    let mut all: Vec<_> = (0..N).map(|i| (k(i), e(i))).collect();
    let t = Table::parse(&Table::encode(&Table::empty(), &mut all, 1, true, 0)).unwrap();
    let start = std::time::Instant::now();
    let mut hits = 0u32;
    for i in (0..N).step_by(3) {
        hits += u32::from(t.get(k(i)).is_some());
    }
    for i in N..N + 400_000 {
        hits += u32::from(t.get(k(i)).is_some());
    }
    let took = start.elapsed();
    let lookups = N.div_ceil(3) + 400_000;
    println!("{lookups} lookups over {N} keys: {:?} total, {} ns each", took, took.as_nanos() / u128::from(lookups));
    assert_eq!(hits, N.div_ceil(3));
    assert!(took.as_millis() / u128::from(lookups) < 1);
}

/// What stays in RAM is the record less its mix and padding, and what is
/// written from it again is the file, byte for byte, over several read chunks.
#[test]
fn a_loaded_manifest_is_smaller_than_its_file_and_writes_it_back() {
    let n = (READ_RECORDS * 2 + 5) as u32;
    let mut all: Vec<_> = (0..n).map(|i| (k(i), e(i))).collect();
    let image = Table::encode(&Table::empty(), &mut all, 77, true, 3);
    let t = Table::parse(&image).unwrap();
    assert_eq!((HELD, t.held.len(), t.held.capacity()), (41, n as usize * HELD, n as usize * HELD));
    assert!(Table::encode(&t, &mut Vec::new(), 77, true, 3) == image);
}

/// The mix is not kept, so a record filed under another key's is refused.
#[test]
fn a_record_under_a_wrong_mix_is_refused() {
    let mut all: Vec<_> = (0..10).map(|i| (k(i), e(i))).collect();
    let mut image = Table::encode(&Table::empty(), &mut all, 1, true, 0);
    image[HEADER_LEN + 3 * REC] ^= 1;
    let body = checksum(&image[HEADER_LEN..]);
    image[32..40].copy_from_slice(&body.to_le_bytes());
    let head = checksum(&image[..56]);
    image[56..64].copy_from_slice(&head.to_le_bytes());
    assert_eq!(Table::parse(&image).err(), Some(CACHE_STORE_CORRUPT));
}

/// A file that ends before the length it was opened with is a failed read.
#[test]
fn a_short_read_is_an_io_refusal() {
    let mut all: Vec<_> = (0..10).map(|i| (k(i), e(i))).collect();
    let image = Table::encode(&Table::empty(), &mut all, 1, true, 0);
    assert_eq!(Table::read(&image[..image.len() - 9], image.len() as u64).err(), Some(CACHE_IO));
}
