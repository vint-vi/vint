use super::*;
use crate::measure::gpu_time::marker::{PassRanking, PassSpan};
use crate::measure::gpu_time::program::{Cursor, StatsOp};
use crate::measure::gpu_time::Work;

#[test]
fn counts_fall_in_power_of_two_buckets() {
    assert_eq!(bucket(0), 0);
    assert_eq!(bucket(1), 1);
    assert_eq!((bucket(2), bucket(3)), (2, 2));
    assert_eq!((bucket(4), bucket(7)), (3, 3));
    assert_eq!(bucket(255), 8);
    assert_eq!((bucket(256), bucket(u64::MAX)), (9, 9));
}

#[test]
fn statistics_keep_the_declared_field_order_and_sum() {
    let raw: [u64; STATS_FIELDS] = std::array::from_fn(|i| i as u64 + 1);
    let s = Stats::from_raw(&raw);
    assert_eq!((s.ia_vertices, s.vs, s.ps, s.cs, s.as_, s.ms, s.ms_primitives), (1, 3, 8, 11, 12, 13, 14));
    let mut sum = s;
    sum.add(&s);
    assert_eq!(sum.ms, 26);
    assert_eq!(per_us(1_000, 2_000), 500.0);
    assert_eq!(per_us(5, 0), 0.0);
}

#[test]
fn histogram_averages_only_the_timed_calls() {
    let mut h = Histogram::default();
    h.add(1, Some(2_000));
    h.add(1, None);
    h.add(300, Some(10_000));
    assert_eq!(h.total(), 3);
    assert_eq!((h.count[1], h.timed[1], h.ns[1]), (2, 1, 2_000));
    assert_eq!(h.text(1), "1:2.0/2.00us,256+:1.0/10.00us");
    assert_eq!(Histogram::default().text(1), "none");
}

#[test]
fn overlap_is_the_intersection_of_the_merged_unions() {
    let mut d = vec![(10, 20), (0, 5), (15, 30)];
    let mut c = vec![(4, 12), (25, 40), (28, 29)];
    let (nd, nc) = (merge(&mut d), merge(&mut c));
    assert_eq!(&d[..nd], &[(0, 5), (10, 30)]);
    assert_eq!(&c[..nc], &[(4, 12), (25, 40)]);
    assert_eq!((covered(&d[..nd]), covered(&c[..nc])), (25, 23));
    // 4..5, 10..12, 25..30.
    assert_eq!(intersect(&d[..nd], &c[..nc]), 1 + 2 + 5);
    assert_eq!(intersect(&d[..nd], &[]), 0);
}

#[test]
fn barrier_sources_are_classed_by_access_before() {
    assert_eq!(FROM_NAMES[from_class(0)], "common");
    assert_eq!(FROM_NAMES[from_class(0x10)], "uav");
    assert_eq!(FROM_NAMES[from_class(0x400)], "copy-dest");
    assert_eq!(FROM_NAMES[from_class(0x80)], "srv");
    assert_eq!(FROM_NAMES[from_class(0x8000_0000)], "no-access");
    assert_eq!(FROM_NAMES[from_class(0x90)], "other");
}

fn take(c: &mut Cursor) -> Vec<StatsOp> {
    c.take_stats().into_iter().filter(|op| *op != StatsOp::None).collect()
}

#[test]
fn every_pass_of_a_direct_list_gets_one_balanced_query() {
    let mut c = Cursor::for_list(false);
    c.block = Some((0, 1));
    c.stats_on = true;
    c.ordinal = 3;
    c.work(Work::Draw);
    assert_eq!(take(&mut c), vec![StatsOp::Begin(0)]);
    c.marker(crate::measure::gpu_time::marker::Marker::at(0, 0xAB));
    assert_eq!(take(&mut c), vec![StatsOp::End(0), StatsOp::Begin(1)]);
    c.end();
    assert_eq!(take(&mut c), vec![StatsOp::End(1)]);
    assert_eq!(c.stats_used, 2);
    assert_eq!((c.passes[0].stats, c.passes[1].stats), (Some(0), Some(1)));
    assert_eq!(c.passes[0].list, 3);
}

#[test]
fn queries_run_out_without_unbalancing_the_list() {
    let mut c = Cursor::for_list(false);
    c.block = Some((0, 1));
    c.stats_on = true;
    for i in 0..u32::from(STATS_PER_BLOCK) + 4 {
        c.marker(crate::measure::gpu_time::marker::Marker::at(0, i));
        let ops = take(&mut c);
        let begins = ops.iter().filter(|op| matches!(op, StatsOp::Begin(_))).count();
        let ends = ops.iter().filter(|op| matches!(op, StatsOp::End(_))).count();
        assert!(begins <= 1 && ends <= 1);
    }
    c.end();
    assert_eq!(c.stats_used, STATS_PER_BLOCK);
    assert!(c.passes.iter().rev().take(4).all(|p| p.stats.is_none()));
    // A compute list never asks for a query.
    let mut k = Cursor::for_list(true);
    k.block = Some((0, 1));
    k.work(Work::Dispatch);
    assert!(take(&mut k).is_empty());
}

fn pass(value: Option<u32>, list: u8) -> PassSpan {
    PassSpan {
        compute_list: false,
        marker: value.map(|v| crate::measure::gpu_time::marker::Marker::at(0, v)),
        written: value.is_some(),
        begin: 0,
        end: 1,
        first_run: 0,
        runs: 0,
        stats: Some(0),
        list,
    }
}

#[test]
fn passes_before_a_marker_split_by_list_and_carry_their_statistics() {
    let mut r = PassRanking::default();
    let s = Stats { ms: 2_000, ps: 500, c_primitives: 40, ..Default::default() };
    for (value, list) in [(None, 2), (None, 2), (None, 5), (Some(7), 2), (Some(7), 9)] {
        r.add(&pass(value, list), 1_000, 0, std::iter::empty());
        r.add_stats(&pass(value, list), 1_000, &s);
    }
    let rows = r.rows();
    let names: Vec<&str> = rows.iter().map(|r| r.marker.as_str()).collect();
    assert_eq!(names, vec!["0x00000007", "none#2", "none#5"]);
    let none2 = &rows[1].totals;
    assert_eq!((none2.stats.ms, none2.stats_ns, none2.stats_spans), (4_000, 2_000, 2));
    let q = Queues { frames: 2, stats_frames: 2, direct_busy_ns: 4_000_000, overlap: Some((4_000_000, 2_000_000, 1_000_000)), ..Default::default() };
    let line = work_line(&q, &rows, 2, 1_000_000_000);
    assert!(line.starts_with("gpu-work frames=2 "));
    assert!(line.contains(" both_busy_ms=0.500 "));
    assert!(line.contains(" os_3d_pct=na "));
    assert!(line.contains(" ms_per_us=2000.0 "));
    assert!(line.ends_with("top=0x00000007=0.001ms,ms2000.0,ps500.0,cs0.0,vs0.0,0i,40t none#2=0.001ms,ms2000.0,ps500.0,cs0.0,vs0.0,0i,40t"));
    let row = tsv_row(1, 1, &rows[0], 2, 2, &|_| String::new());
    assert_eq!(row.matches('\t').count(), TSV_HEADER.matches('\t').count());
}

#[test]
fn statistics_frames_are_counted_like_their_sampling() {
    assert!(stats_frame(0));
    assert_eq!(stats_frame(1), STATS_EVERY == 1);
    assert_eq!(stats_frames(0, 0), 0);
    let n = 10 * STATS_EVERY;
    assert_eq!(stats_frames(0, n), (0..n).filter(|&p| stats_frame(p)).count() as u64);
    assert_eq!(stats_frames(3, n + 3), (3..n + 3).filter(|&p| stats_frame(p)).count() as u64);
}
