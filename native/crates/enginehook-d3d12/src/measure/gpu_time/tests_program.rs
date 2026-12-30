use super::*;

fn attached() -> Cursor {
    let mut c = Cursor::new();
    c.block = Some((0, 1));
    c.detail = true;
    c
}

fn name(p: usize) -> String {
    match p {
        1 | 2 => "Vertex:0a Pixel:0b".to_owned(),
        3 => "Compute:0c".to_owned(),
        _ => "none".to_owned(),
    }
}

#[test]
fn a_run_spans_the_calls_of_one_pipeline_and_shares_boundaries() {
    let mut c = attached();
    c.pipeline(1);
    assert_eq!(c.work(Work::Draw), Some(0));
    assert_eq!(c.work(Work::Draw), None);
    c.pipeline(3);
    assert_eq!(c.work(Work::Dispatch), Some(1));
    c.pipeline(1);
    assert_eq!(c.work(Work::Draw), Some(2));
    assert_eq!(c.end(), Some(3));
    let r: Vec<_> = c.runs.iter().map(|r| (r.pipeline, r.calls, r.begin, r.end)).collect();
    assert_eq!(r, vec![(1, 2, 0, 1), (3, 1, 1, 2), (1, 1, 2, 3)]);
    assert_eq!(c.used(), 4);
}

#[test]
fn a_work_kind_change_on_the_same_pipeline_splits() {
    let mut c = attached();
    c.pipeline(1);
    assert_eq!(c.work(Work::Draw), Some(0));
    assert_eq!(c.work(Work::Indirect), Some(1));
}

#[test]
fn a_list_without_a_block_counts_untimed_calls() {
    let mut c = Cursor::new();
    c.detail = true;
    c.pipeline(1);
    assert!(c.wants_block());
    assert_eq!(c.work(Work::Draw), None);
    assert_eq!(c.untimed, 1);
}

#[test]
fn a_full_block_counts_overflow_and_never_misattributes() {
    let mut c = attached();
    for i in 0..usize::from(PER_BLOCK) {
        c.pipeline(i + 1);
        c.work(Work::Draw);
    }
    // Room for one more stamp at most; the last call that did not fit left
    // the open run's call count untouched.
    let calls: u32 = c.open.map(|r| r.calls).unwrap();
    assert_eq!(calls, 1);
    assert!(c.overflow > 0);
    let last = c.end().unwrap();
    assert!(last < PER_BLOCK);
    assert_eq!(c.used(), last + 1);
    assert!(c.runs.iter().all(|r| r.begin < r.end && r.end < PER_BLOCK));
}

#[test]
fn a_gap_ends_the_run_and_the_next_begins_fresh() {
    let mut c = attached();
    c.pipeline(1);
    c.work(Work::Draw);
    assert_eq!(c.end(), Some(1));
    assert_eq!(c.end(), None);
    assert_eq!(c.work(Work::Draw), Some(2));
    c.end();
    assert_eq!((c.runs[1].begin, c.runs[1].end), (2, 3));
    c.reset();
    assert!(c.wants_block());
    assert!(c.runs.is_empty());
}

#[test]
fn rows_merge_host_pipelines_of_one_program_and_rank_by_time() {
    let mut c = attached();
    c.pipeline(1);
    c.work(Work::Draw);
    c.work(Work::Draw);
    c.pipeline(2);
    c.work(Work::Draw);
    c.pipeline(3);
    c.work(Work::Dispatch);
    c.end();
    let mut r = Ranking::default();
    r.add(&c.runs[0], 4_000_000);
    r.add(&c.runs[1], 8_000_000);
    r.add(&c.runs[2], 5_000_000);
    r.add(&c.runs[0], 1_000_000);
    let rows = r.rows(name);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, "Vertex:0a Pixel:0b");
    assert_eq!(rows[0].totals, Totals { ns: 13_000_000, runs: 3, calls: 5, max_ns: 8_000_000 });
    assert_eq!(rows[0].kind(), "graphics");
    assert_eq!(rows[1].kind(), "compute");
    assert_eq!(r.total_ns(), 18_000_000);
    assert_eq!(r.calls(), 6);
}

#[test]
fn lines_report_rates_per_second_frame_and_call() {
    let row = Row { id: "Vertex:0a Pixel:0b".to_owned(), totals: Totals { ns: 30_000_000, runs: 3, calls: 60, max_ns: 12_000_000 } };
    assert_eq!(
        program_line(1, &row, 1_000_000_000, 10),
        "gpu-program rank=1 id=Vertex:0a+Pixel:0b kind=graphics calls=60 calls_per_s=60 ms_per_s=30.000 ms_per_frame=3.0000 us_per_call=500.00 max_us=12000.0"
    );
    assert_eq!(
        tsv_row(2, 1, &row, 1_000_000_000, 10),
        "2\t1\tVertex:0a+Pixel:0b\tgraphics\t60.0\t30.000\t3.0000\t500.00\t12000.0\n"
    );
    let mut r = Ranking::default();
    r.overflow = 4;
    let t = total_line(&r, 0, 2_000_000_000, 0);
    assert!(t.starts_with("gpu-program-total ms_per_s=0.00 ms_per_frame=0.000 calls=0 calls_per_s=0 programs=0 overflow=4 untimed=0 untimed_heap=0"));
    assert_eq!(ms_per_frame(1, 0), 0.0);
    assert_eq!(us_per_call(1, 0), 0.0);
    r.clear();
    assert_eq!(r.overflow, 0);
}

#[test]
fn total_line_reports_total_calls_not_a_rate() {
    let mut c = attached();
    c.pipeline(1);
    c.work(Work::Draw);
    c.end();
    let mut r = Ranking::default();
    r.add(&c.runs[0], 1_000);
    // One call in ten seconds: the count stays 1, the rate rounds to 0.
    let t = total_line(&r, 1, 10_000_000_000, 1);
    assert!(t.contains(" calls=1 calls_per_s=0 "), "{t}");
    let row = &r.rows(name)[0];
    let l = program_line(1, row, 10_000_000_000, 1);
    assert!(l.contains(" calls=1 calls_per_s=0 "), "{l}");
    assert!(l.contains("us_per_call=1.00"), "{l}");
}

#[test]
fn untimed_calls_are_counted_by_reason() {
    let mut full = Cursor::new();
    full.detail = true;
    full.refused = true;
    full.pipeline(1);
    full.work(Work::Draw);
    full.pipeline(2);
    full.work(Work::Draw);
    let mut none = Cursor::new();
    none.detail = true;
    none.refused = true;
    none.no_heap = true;
    none.work(Work::Dispatch);
    let mut r = Ranking::default();
    r.add_untimed(&full);
    r.add_untimed(&none);
    assert_eq!((r.untimed, r.untimed_heap), (2, 1));
    none.reset();
    assert!(!none.no_heap);
}

#[test]
fn every_call_is_timed_or_counted() {
    let mut c = attached();
    let n = 3 * u32::from(PER_BLOCK);
    for i in 0..n {
        c.pipeline(i as usize % 7);
        c.work(Work::Draw);
    }
    c.end();
    let timed: u32 = c.runs.iter().map(|r| r.calls).sum();
    assert_eq!(timed + c.overflow + c.untimed, n);
}

#[test]
fn a_generation_outside_the_detail_frames_stamps_only_its_passes() {
    let mut c = Cursor::new();
    c.block = Some((0, 1));
    for i in 0..1000 {
        c.pipeline(i % 5);
        let at = c.work(if i % 3 == 0 { Work::Dispatch } else { Work::Draw });
        // Only the first call opens the pass.
        assert_eq!(at, (i == 0).then_some(0));
    }
    assert_eq!(c.end(), Some(1));
    assert_eq!(c.used(), 2);
    assert!(c.runs.iter().all(|r| !r.timed()));
    let calls: u32 = c.runs.iter().map(|r| r.calls).sum();
    assert_eq!(calls, 1000);
    assert_eq!((c.overflow, c.untimed), (0, 0));
    assert_eq!(c.passes[0].runs as usize, c.runs.len());
}

#[test]
fn detail_frames_are_one_in_the_sample() {
    assert!(detail_frame(0) && detail_frame(DETAIL_EVERY) && !detail_frame(1));
    assert_eq!(detail_frames(0, DETAIL_EVERY), 1);
    assert_eq!(detail_frames(1, DETAIL_EVERY + 1), 1);
    assert_eq!(detail_frames(1, DETAIL_EVERY), 0);
    assert_eq!(detail_frames(0, 3 * DETAIL_EVERY), 3);
}

#[test]
fn the_sampled_ranking_scales_to_every_frame() {
    let mut r = Ranking::default();
    let run = Run { pipeline: 1, work: Work::Draw, calls: 3, begin: 0, end: 1, phase: 0 };
    r.add(&run, 1_000);
    r.scale(120, 2);
    assert_eq!((r.total_ns(), r.calls()), (60_000, 180));
    r.scale(120, 0);
    assert_eq!(r.total_ns(), 60_000);
}


#[test]
fn an_accel_build_after_a_dispatch_is_a_row_of_its_own() {
    let mut c = attached();
    c.pipeline(3);
    assert_eq!(c.work(Work::Dispatch), Some(0));
    assert_eq!(c.work(Work::Dispatch), None);
    // The build ends the dispatch run and shares its boundary.
    assert_eq!(c.other(ACCEL_BUILD), Some(1));
    assert_eq!(c.other(ACCEL_BUILD), None);
    assert_eq!(c.other(COPY), Some(2));
    // The bound pipeline is untouched: the next dispatch is a new run of it.
    assert_eq!(c.work(Work::Dispatch), Some(3));
    assert_eq!(c.end(), Some(4));
    let mut r = Ranking::default();
    for (run, ns) in c.runs.iter().zip([300_000, 900_000, 50_000, 100_000]) {
        r.add(run, ns);
    }
    let rows = r.rows(|p| pseudo_name(p).map_or_else(|| name(p), str::to_owned));
    let ids: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.totals.ns, r.kind())).collect();
    assert_eq!(
        ids,
        vec![("accel-build", 900_000, "other"), ("Compute:0c", 400_000, "compute"), ("copy", 50_000, "other")]
    );
    assert_eq!(rows[0].totals.calls, 2);
}
