//! The sums and rows of the culling counts.

use super::*;

fn ring(counts: &[u32]) -> Vec<u32> {
    let mut words = vec![0; RECORDS * RECORD_BYTES / 4];
    for (record, &count) in words.chunks_exact_mut(RECORD_BYTES / 4).zip(counts) {
        record[..3].copy_from_slice(&[count, 1, 1]);
    }
    words
}

#[test]
fn survivors_are_the_first_words_of_the_flush_batches() {
    let mut words = ring(&[5, 7, 100]);
    assert_eq!(counts(&words, 2).map(|c| c.survivors), Some(12), "a record past the batches is stale");
    assert_eq!(counts(&words, 5000).map(|c| c.survivors), Some(112));
    let last = words.len() - RECORD_BYTES / 4;
    words[last] = UNWRITTEN;
    assert_eq!(counts(&words, 2), None, "the copy did not arrive");
    assert_eq!(counts(&[], 1), None);
}

#[test]
fn group_counts_are_binned_with_the_empty_records() {
    let words = ring(&[0, 0, 1, 2, 3, 4, 63, 64, 65_535, 9]);
    let counts = counts(&words, 9).unwrap();
    assert_eq!(counts.groups, [2, 1, 2, 1, 0, 0, 1, 2], "the tenth record is past the batches");
    assert_eq!(counts.groups.iter().sum::<u64>(), 9);
}

#[test]
fn a_sample_is_read_long_after_its_frame() {
    assert!(sampled(EVERY * 3) && !sampled(EVERY * 3 + 1));
    assert!(!readable(32, 32 + AGE - 1) && readable(32, 32 + AGE));
    assert!(!ring_is_current(Place { phase: 67, flush: 0 }) && ring_is_current(Place { phase: 67, flush: 1 }));
}

#[test]
fn a_period_sums_by_phase_view_and_variant() {
    let mut p = Period::default();
    let flush = |phase, batches, meshlets| Flush { phase, batches, meshlets };
    let counts = |records: &[u32]| counts(&ring(records), records.len() as u32);
    p.flush(32, flush(67, 2, 64), counts(&[20, 0]));
    p.flush(32, flush(67, 3, 128), counts(&[0, 29, 1]));
    p.flush(64, flush(22, 1, 16), counts(&[16]));
    p.flush(64, flush(22, 1, 16), None);
    p.total(0, 1000);
    p.total(0, ALLOC_CAP);
    p.total(0, ALLOC_CAP + 1);
    p.total(VIEWS, 1);
    p.pyramid(65, true, 60);
    p.pyramid(66, false, 0);
    p.value("lod-scale", 1.0);
    p.value("lod-scale", 2.0);
    p.value("lod-scale", f32::NAN);
    let rows = p.rows(4, 60);
    let groups: Vec<_> = rows.lines().filter(|row| row.contains("\tgroups\t67/")).collect();
    assert_eq!(groups.len(), BINS.len());
    assert_eq!(groups[0], "4\tgroups\t67/0\t2\t2\t\t\t\t\t\t");
    assert_eq!(groups[5], "4\tgroups\t67/16-31\t2\t2\t\t\t\t\t\t");
    assert_eq!(
        rows.lines().filter(|row| !row.contains("\tgroups\t")).collect::<Vec<_>>(),
        [
            "4\tflush\t22\t2\t1\t1\t16\t16\t16\t\t",
            "4\tflush\t67\t2\t2\t5\t192\t50\t128\t\t",
            "4\talloc\t0\t3\t3\t\t525289\t\t262145\t1\t",
            "4\tpyramid\t65/occluders\t60\t60\t\t\t\t\t\t",
            "4\tvalue\tlod-scale\t60\t2\t\t\t\t2.0000\t\t1.5000",
            "4\tlost\tflush\t2\t1\t\t\t\t\t\t",
        ]
    );
    let columns = TSV_HEADER.trim_end().split('\t').count();
    assert!(rows.lines().all(|row| row.split('\t').count() == columns));
    assert!(Period::default().rows(1, 60).is_empty());
}

#[test]
fn the_zoom_factor_is_one_from_45_degrees_up() {
    assert_eq!(fov_factor(60.0), 1.0);
    assert!((fov_factor(45.0) - 1.0).abs() < 1e-5);
    assert!((fov_factor(22.5) - 2.0824).abs() < 1e-3);
}
