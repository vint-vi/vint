use super::*;

#[test]
fn a_ring_keeps_the_newest_first_and_says_that_older_ones_are_gone() {
    let ring: Ring<2, 4> = Ring::new();
    assert_eq!(ring.read(), (vec![], false));
    (1..=4).for_each(|n| ring.push([n, 10 * n]));
    assert_eq!(ring.read(), (vec![[4, 40], [3, 30], [2, 20], [1, 10]], false));
    ring.push([5, 50]);
    assert_eq!(ring.read(), (vec![[5, 50], [4, 40], [3, 30], [2, 20]], true));
    // One being written is left out.
    ring.slots[0].0.store(2 * 4 + 1, Ordering::Relaxed);
    assert_eq!(ring.read().0, [[4, 40], [3, 30], [2, 20]]);
}

#[test]
fn first_uses_are_told_by_pass_within_the_window() {
    let form = |form: u8| u64::from(form) << 32;
    let records = vec![[1, 2, 7, 9_900], [3, u64::MAX, 0, 9_800], [1, 2, 7 | form(LIMITED), 9_700], [5, 0, 7 | form(LIMITED | MASKED), 9_600], [6, 0, 7, 100]];
    let text = uses(&(records, true), 10_000, 3_000);
    assert_eq!(text[0], "pipelines used for the first time in the last 3000 ms: 4 in 2 passes");
    let ids = "front:0000000000000001+ps:0000000000000002";
    assert!(text[1].ends_with(&format!(": {ids} 100 ms ago, {ids} (limited variant) 300 ms ago, front:0000000000000005 (limited masked variant) 400 ms ago")), "{text:?}");
    assert_eq!(text[2], "first used in before-first-marker: cs:0000000000000003 200 ms ago");
    assert_eq!(text.len(), 3);
}

#[test]
fn a_burst_is_cut_and_counted() {
    let burst: Vec<[u64; 4]> = (0..USES as u64).map(|n| [n + 1, 0, 0, 9_000]).collect();
    let text = uses(&(burst, true), 10_000, 3_000);
    assert_eq!(text[0], "pipelines used for the first time in the last 3000 ms: 512 in 1 passes, and older ones no longer kept");
    assert!(text[1].ends_with(", and 504 more"), "{text:?}");
}

#[test]
fn compiles_that_ran_and_run_are_told() {
    let ended = [[0xab, 4096 | (Origin::Variant as u64) << 56, 312, 9_100], [0xcd, 1, 50, 100]];
    assert_eq!(
        compiles(&ended, "00000000000000ef:2048:1500", 10_000, 3_000),
        "driver compiles running now (key:shader bytes:ms so far): 00000000000000ef:2048:1500; ended in the last 3000 ms, those of 25 ms or more: 00000000000000ab (variant, 4096 bytes) took 312 ms, ended 900 ms ago"
    );
    assert!(compiles(&[], "", 10_000, 3_000).ends_with("so far): none; ended in the last 3000 ms, those of 25 ms or more: none"));
}
