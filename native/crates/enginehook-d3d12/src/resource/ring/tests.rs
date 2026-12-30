//! Pure ring checks over a fake fence (a plain integer).

use super::*;

#[test]
fn offsets_are_aligned_and_linear() {
    let mut r = Ring::new(4096);
    let a = r.alloc(100, 512).unwrap();
    let b = r.alloc(10, 16).unwrap();
    let c = r.alloc(512, 512).unwrap();
    assert_eq!(a.offset, 0);
    assert_eq!(b.offset, 112, "16-aligned right after the first");
    assert_eq!(c.offset, 512, "512-aligned");
    assert_eq!(r.used(), 1024);
}

#[test]
fn a_pending_allocation_is_never_reclaimed() {
    let mut r = Ring::new(1024);
    r.alloc(1024, 16).unwrap();
    r.reclaim(u64::MAX - 1);
    assert!(r.alloc(16, 16).is_none(), "untagged space stays reserved");
}

#[test]
fn space_returns_when_the_fence_reaches_the_tag() {
    let mut r = Ring::new(1024);
    let a = r.alloc(1024, 16).unwrap();
    assert!(r.alloc(1, 16).is_none(), "full");
    assert!(r.tag(a.seq, 5));
    r.reclaim(4);
    assert!(r.alloc(1, 16).is_none(), "fence 4 < tag 5");
    r.reclaim(5);
    assert!(r.alloc(1024, 16).is_some(), "fence reached the tag");
}

#[test]
fn reclaim_is_fifo() {
    let mut r = Ring::new(1024);
    let a = r.alloc(512, 16).unwrap();
    let b = r.alloc(512, 16).unwrap();
    r.tag(a.seq, 9);
    r.tag(b.seq, 3);
    r.reclaim(3);
    assert!(r.alloc(16, 16).is_none(), "b is done but a (older) is not");
    r.reclaim(9);
    assert!(r.is_empty());
}

#[test]
fn an_allocation_never_straddles_the_end() {
    let mut r = Ring::new(1024);
    let a = r.alloc(768, 16).unwrap();
    let _keep = r.alloc(16, 16).unwrap(); // pending: the ring stays live
    r.tag(a.seq, 1);
    r.reclaim(1);
    let b = r.alloc(512, 16).unwrap();
    assert_eq!(b.offset, 0, "wrapped to the next lap");
    assert_eq!(r.used(), 256 + 512, "the skipped tail is charged to the wrapper");
    assert!(r.alloc(512, 16).is_none(), "only 256 bytes left in the lap");
    assert_eq!(r.alloc(256, 16).unwrap().offset, 512);
}

#[test]
fn wrap_padding_frees_with_its_allocation() {
    let mut r = Ring::new(1024);
    let a = r.alloc(900, 16).unwrap();
    assert!(r.alloc(200, 16).is_none(), "a still live: the lap is full");
    r.tag(a.seq, 1);
    r.reclaim(1);
    let b = r.alloc(200, 16).unwrap();
    assert_eq!(b.offset, 0);
    r.tag(b.seq, 2);
    r.reclaim(2);
    assert!(r.is_empty());
    assert!(r.alloc(1024, 16).is_some());
}

#[test]
fn oversize_requests_are_refused_not_clamped() {
    let mut r = Ring::new(1024);
    assert!(r.alloc(1025, 16).is_none());
    assert!(r.is_empty());
}

#[test]
fn tag_after_reclaim_reports_unknown() {
    let mut r = Ring::new(1024);
    let a = r.alloc(16, 16).unwrap();
    r.tag(a.seq, 0);
    r.reclaim(0);
    assert!(!r.tag(a.seq, 7));
}

#[test]
fn a_released_lease_tags_zero_and_reclaims_at_once() {
    let mut r = Ring::new(1024);
    let a = r.alloc(1024, 16).unwrap();
    r.tag(a.seq, 0);
    r.reclaim(0);
    assert!(r.alloc(1024, 16).is_some());
}
