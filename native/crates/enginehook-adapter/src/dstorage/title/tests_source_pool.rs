use super::*;

const MIB: usize = 1 << 20;

#[test]
fn a_buffer_holds_the_whole_read_in_its_class() {
    let pool = SourcePool::new();
    for (len, room) in [(1, 16 << 10), (16 << 10, 16 << 10), ((16 << 10) + 1, 32 << 10), (3 * MIB, 4 * MIB), (16 * MIB, 16 * MIB)] {
        let source = pool.take(len);
        assert!(source.capacity() >= room, "{len}");
        assert_eq!(source.class.map(class_bytes), Some(room), "{len}");
    }
    let large = pool.take(16 * MIB + 1);
    assert!(large.class.is_none() && large.capacity() > 16 * MIB);
}

#[test]
fn a_buffer_given_back_serves_the_next_read_of_its_class() {
    let pool = SourcePool::new();
    let source = pool.take(700 << 10);
    let at = source.as_ptr();
    pool.give(source);
    assert_eq!(pool.held_bytes().0, MIB);
    assert_eq!(pool.take(900 << 10).as_ptr(), at);
    assert_eq!(pool.held_bytes().0, 0);
}

#[test]
fn a_buffer_past_the_largest_class_is_never_kept() {
    let pool = SourcePool::new();
    pool.give(pool.take(40 * MIB));
    assert_eq!(pool.held_bytes(), (0, 0));
}

/// The defect this pool replaces: buffers of 17 rings of 63 slots, each
/// grown to its largest read, stayed for the life of the process.
#[test]
fn what_stays_after_a_burst_is_bounded() {
    let pool = SourcePool::new();
    let burst: Vec<Source> = (0..17 * 63).map(|i| pool.take(((i % 8) + 1) * MIB / 2)).collect();
    for source in burst {
        pool.give(source);
        assert!(pool.held_bytes().0 <= MAX_IDLE_BYTES);
    }
    assert!(pool.held_bytes().0 > MAX_IDLE_BYTES / 2, "the pool still serves the next reads");
}

/// A burst of small reads does not keep the large class out.
#[test]
fn the_fullest_class_makes_room() {
    let pool = SourcePool::new();
    let small: Vec<Source> = (0..MAX_IDLE_BYTES / (64 << 10)).map(|_| pool.take(64 << 10)).collect();
    small.into_iter().for_each(|s| pool.give(s));
    assert_eq!(pool.held_bytes().0, MAX_IDLE_BYTES);
    let large = pool.take(4 * MIB);
    let at = large.as_ptr();
    pool.give(large);
    assert_eq!(pool.held_bytes().0, MAX_IDLE_BYTES);
    assert_eq!(pool.take(4 * MIB).as_ptr(), at);
}
