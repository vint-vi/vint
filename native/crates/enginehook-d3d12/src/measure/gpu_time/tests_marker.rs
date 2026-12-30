use super::*;
use crate::measure::gpu_time::program::{Cursor, PER_BLOCK};

fn attached(compute_list: bool) -> Cursor {
    let mut c = Cursor::for_list(compute_list);
    c.block = Some((0, 1));
    c.detail = true;
    c
}

fn m(value: u32) -> Marker {
    Marker { cell: 3, value }
}

fn run(pipeline: usize, work: Work, calls: u32, ns: u64) -> RunTime {
    RunTime { pipeline, work, calls, ns: Some(ns) }
}

fn span(compute_list: bool, value: Option<u32>, written: bool) -> PassSpan {
    PassSpan { compute_list, marker: value.map(m), written, begin: 0, end: 1, first_run: 0, runs: 0, stats: None, list: 0 }
}

#[test]
fn a_marker_cell_is_its_offset_in_the_frames_eighteen() {
    assert_eq!(Marker::at(0, 7), Marker { cell: 0, value: 7 });
    assert_eq!(Marker::at(4 * 17, 7).cell, 17);
    // The second frame's first cell.
    assert_eq!(Marker::at(4 * 18, 7).cell, 0);
}

#[test]
fn a_marker_write_ends_the_open_run_and_pass_at_one_timestamp() {
    let mut c = attached(false);
    c.pipeline(1);
    assert_eq!(c.work(Work::Draw), Some(0));
    assert_eq!(c.marker(m(0xAA)), Some(1));
    // A clear or barrier would sit here: the next run starts at its call.
    assert_eq!(c.work(Work::Draw), Some(2));
    assert_eq!(c.work(Work::Draw), None);
    assert_eq!(c.end(), Some(3));
    let passes: Vec<_> = c.passes.iter().map(|p| (p.marker.map(|m| m.value), p.written, p.begin, p.end, p.first_run, p.runs)).collect();
    assert_eq!(passes, vec![(None, false, 0, 1, 0, 1), (Some(0xAA), true, 1, 3, 1, 1)]);
    let runs: Vec<_> = c.runs.iter().map(|r| (r.calls, r.begin, r.end)).collect();
    assert_eq!(runs, vec![(1, 0, 1), (2, 2, 3)]);
}

#[test]
fn a_marker_without_work_still_times_its_pass() {
    let mut c = attached(true);
    assert_eq!(c.marker(m(1)), Some(0));
    assert_eq!(c.marker(m(2)), Some(1));
    assert_eq!(c.end(), Some(2));
    assert_eq!(c.passes.len(), 2);
    assert!(c.passes.iter().all(|p| p.compute_list && p.written && p.runs == 0));
}

#[test]
fn a_marker_without_a_block_is_only_remembered() {
    let mut c = Cursor::for_list(false);
    assert_eq!(c.marker(m(5)), None);
    assert_eq!(c.pass_overflow, 0);
    c.block = Some((0, 1));
    c.pipeline(1);
    assert_eq!(c.work(Work::Dispatch), Some(0));
    assert_eq!(c.end(), Some(1));
    // The pass opened with the run carries the remembered marker.
    assert_eq!(c.passes[0].marker, Some(m(5)));
    assert!(!c.passes[0].written);
}

#[test]
fn a_label_cut_continues_the_marker_unwritten() {
    let mut c = attached(false);
    c.marker(m(9));
    c.pipeline(1);
    c.work(Work::Draw);
    assert!(c.end().is_some());
    c.work(Work::Draw);
    c.end();
    let p: Vec<_> = c.passes.iter().map(|p| (p.marker.map(|m| m.value), p.written)).collect();
    assert_eq!(p, vec![(Some(9), true), (Some(9), false)]);
}

#[test]
fn a_full_block_counts_marker_overflow_and_ends_the_open_pass() {
    let mut c = attached(false);
    while c.used() + 2 <= PER_BLOCK {
        c.marker(m(u32::from(c.used())));
    }
    let before = c.passes.len();
    // The open pass still ends on its kept room; nothing new opens.
    assert!(c.marker(m(0xFFFF)).is_some());
    assert_eq!(c.passes.len(), before + 1);
    assert_eq!(c.pass_overflow, 1);
    assert_eq!(c.marker(m(0xFFFE)), None);
    assert_eq!(c.pass_overflow, 2);
    assert!(c.used() <= PER_BLOCK);
}

#[test]
fn passes_sum_per_queue_and_value_with_their_calls() {
    let mut r = PassRanking::default();
    let runs = [run(1, Work::Draw, 10, 300), run(2, Work::Dispatch, 2, 100), run(1, Work::Indirect, 1, 50)];
    r.add(&span(false, Some(0xAA), true), 1_000, 1, runs.iter().copied());
    r.add(&span(false, Some(0xAA), true), 500, 2, [run(1, Work::Draw, 5, 200)].into_iter());
    r.add(&span(true, Some(0xAA), true), 700, 2, std::iter::empty());
    let rows = r.rows();
    assert_eq!(rows.len(), 2);
    let d = &rows[0];
    assert_eq!((d.compute_list, d.marker.as_str()), (false, "0x000000aa"));
    let t = &d.totals;
    assert_eq!((t.ns, t.program_ns, t.calls, t.spans, t.max_ns), (1_500, 650, 2, 2, 1_000));
    assert_eq!((t.draws, t.dispatches, t.indirect), (15, 2, 1));
    assert_eq!(t.outside_ns(), 850);
    assert_eq!(t.frames.count(), 2);
    assert_eq!(t.inside.get(&1), Some(&550));
    assert_eq!(r.queue_ns(false), 1_500);
    assert_eq!(r.queue_ns(true), 700);
    assert_eq!(r.total_ns(), 2_200);
}

#[test]
fn a_torn_run_counts_its_calls_but_not_its_time() {
    let mut r = PassRanking::default();
    let torn = RunTime { pipeline: 1, work: Work::Draw, calls: 4, ns: None };
    r.add(&span(false, None, false), 100, 0, [torn].into_iter());
    let t = &r.rows()[0].totals;
    assert_eq!((t.draws, t.program_ns), (4, 0));
}

#[test]
fn values_seen_once_fold_into_one_varying_row_per_queue() {
    let mut r = PassRanking::default();
    for frame in 0..3u32 {
        r.add(&span(false, Some(1000 + frame), true), 10, u64::from(frame), std::iter::empty());
    }
    r.add(&span(false, None, false), 5, 0, std::iter::empty());
    r.add(&span(false, Some(7), true), 1, 0, std::iter::empty());
    r.add(&span(false, Some(7), true), 1, 1, std::iter::empty());
    let rows: Vec<_> = r.rows().into_iter().map(|row| (row.marker, row.totals.ns)).collect();
    assert_eq!(rows, vec![("varying".to_owned(), 30), ("none".to_owned(), 5), ("0x00000007".to_owned(), 2)]);
}

#[test]
fn keys_past_the_limit_are_dropped_but_still_summed() {
    let mut r = PassRanking::default();
    for value in 0..KEYS as u32 {
        r.add(&span(false, Some(value), true), 1, 0, std::iter::empty());
    }
    r.add(&span(false, Some(u32::MAX), true), 40, 0, std::iter::empty());
    assert_eq!((r.dropped, r.dropped_ns, r.keys()), (1, 40, KEYS));
    assert_eq!(r.total_ns(), KEYS as u64 + 40);
    // A known key still sums past the limit.
    r.add(&span(false, Some(0), true), 1, 0, std::iter::empty());
    assert_eq!(r.dropped, 1);
}

#[test]
fn the_report_line_ranks_per_presented_frame() {
    let mut r = PassRanking::default();
    let runs = [run(1, Work::Draw, 20, 1_000_000)];
    r.add(&span(false, Some(0xAB), true), 4_000_000, 0, runs.iter().copied());
    r.add(&span(false, Some(0xAB), true), 4_000_000, 1, runs.iter().copied());
    r.add(&span(true, Some(0xCD), true), 1_000_000, 0, [run(3, Work::Dispatch, 6, 500_000)].into_iter());
    r.add(&span(true, Some(0xCD), true), 1_000_000, 1, std::iter::empty());
    let c = Coverage { direct_busy_ns: 10_000_000, compute_busy_ns: 4_000_000, presented: 2, stats_frames: 2 };
    let rows = r.rows();
    let line = report_line(&r, &rows, 12, &c, 1_000_000_000);
    assert!(line.starts_with("gpu-engine-pass ms_per_frame=5.000 direct_ms_per_frame=4.000 compute_ms_per_frame=1.000 "), "{line}");
    assert!(line.contains(" cover_direct=80.0 cover_compute=50.0 "), "{line}");
    assert!(line.ends_with("top=D:0x000000ab=4.000ms,20d,0c,0i C:0x000000cd=1.000ms,0d,3c,0i"), "{line}");
    assert!(report_line(&PassRanking::default(), &[], 12, &c, 1).ends_with("top=none"));
    let one = report_line(&r, &rows, 1, &c, 1_000_000_000);
    assert!(!one.contains("C:0x"), "{one}");
}

#[test]
fn a_tsv_row_names_the_programs_inside() {
    let mut r = PassRanking::default();
    let runs = [run(1, Work::Draw, 2, 3_000_000), run(2, Work::Draw, 2, 1_000_000), run(3, Work::Dispatch, 1, 500_000)];
    // Twice: a value written once in the period is folded into `varying`.
    r.add(&span(false, Some(0xAB), true), 5_000_000, 0, runs.iter().copied());
    r.add(&span(false, Some(0xAB), true), 5_000_000, 1, runs.iter().copied());
    let name = |p: usize| match p {
        1 | 2 => "Vertex:0a Pixel:0b".to_owned(),
        _ => "Compute:0c".to_owned(),
    };
    let row = tsv_row(4, 1, &r.rows()[0], 1_000_000_000, 1, &name);
    let cols: Vec<_> = row.trim_end_matches('\n').split('\t').collect();
    assert_eq!(cols.len(), TSV_HEADER.trim_end().split('\t').count());
    assert_eq!(&cols[..4], &["4", "1", "0x000000ab", "direct"]);
    assert_eq!(&cols[15..], &["Vertex:0a+Pixel:0b", "8.0000", "Compute:0c", "1.0000", "", ""]);
}
