use super::*;

fn rt(width: u32, format: i32) -> Targets {
    let mut t = Targets { count: 1, ..Default::default() };
    t.colors[0] = Target { width, height: width / 2, format };
    t
}

fn attached() -> Cursor {
    let mut c = Cursor::new(false);
    c.block = Some((0, 1));
    c
}

#[test]
fn consecutive_spans_share_their_boundary_timestamp() {
    let mut c = attached();
    assert_eq!(c.targets(rt(3840, 10)), Some(0));
    assert_eq!(c.work(Work::Draw), None);
    assert_eq!(c.work(Work::Draw), None);
    assert_eq!(c.targets(rt(1920, 28)), Some(1));
    assert_eq!(c.work(Work::Draw), None);
    assert_eq!(c.end(), Some(2));
    assert_eq!(c.spans.len(), 2);
    assert_eq!((c.spans[0].begin, c.spans[0].end, c.spans[0].draws), (0, 1, 2));
    assert_eq!(c.spans[0].key.targets, rt(3840, 10));
    assert_eq!((c.spans[1].begin, c.spans[1].end, c.spans[1].draws), (1, 2, 1));
    assert_eq!(c.used(), 3);
}

#[test]
fn a_bind_with_no_work_since_retargets_the_open_span() {
    let mut c = attached();
    assert_eq!(c.targets(rt(64, 10)), Some(0));
    assert_eq!(c.targets(rt(128, 10)), None);
    c.work(Work::Draw);
    c.end();
    assert_eq!(c.spans.len(), 1);
    assert_eq!(c.spans[0].key.targets, rt(128, 10));
}

#[test]
fn work_kind_and_dispatch_pipeline_changes_split() {
    let mut c = attached();
    c.pipeline(7);
    assert_eq!(c.work(Work::Dispatch), Some(0));
    assert_eq!(c.work(Work::Dispatch), None);
    c.pipeline(8);
    assert_eq!(c.work(Work::Dispatch), Some(1));
    assert_eq!(c.work(Work::Draw), Some(2));
    c.pipeline(9);
    // Draws do not split on a pipeline change.
    assert_eq!(c.work(Work::Draw), None);
    assert_eq!(c.work(Work::Indirect), Some(3));
    c.end();
    let kinds: Vec<_> = c.spans.iter().map(|s| (s.key.work, s.key.pipeline)).collect();
    assert_eq!(
        kinds,
        vec![(Work::Dispatch, 7), (Work::Dispatch, 8), (Work::Draw, 8), (Work::Indirect, 9)]
    );
    assert_eq!(c.spans[0].dispatches, 2);
    assert_eq!(c.spans[2].draws, 2);
}

#[test]
fn no_block_means_untimed_work_and_no_timestamp() {
    let mut c = Cursor::new(true);
    c.refused = true;
    assert!(!c.wants_block());
    assert_eq!(c.work(Work::Dispatch), None);
    assert_eq!(c.end(), None);
    assert_eq!(c.untimed, 1);
    assert!(c.spans.is_empty());
}

#[test]
fn a_full_block_merges_and_still_ends_inside_it() {
    let mut c = attached();
    c.work(Work::Draw);
    for _ in 0..1000 {
        c.work(Work::Dispatch);
        c.work(Work::Draw);
    }
    assert!(c.merged > 0);
    let last = c.end().unwrap();
    assert!(last < PER_BLOCK);
    assert_eq!(c.used(), PER_BLOCK);
    assert!(c.spans.iter().all(|s| s.begin < s.end && s.end < PER_BLOCK));
}

#[test]
fn a_gap_ends_the_span_and_the_next_begins_fresh() {
    let mut c = attached();
    c.work(Work::Draw);
    assert_eq!(c.end(), Some(1));
    assert_eq!(c.work(Work::Draw), Some(2));
    c.end();
    assert_eq!((c.spans[1].begin, c.spans[1].end), (2, 3));
    c.reset();
    assert!(c.wants_block());
    assert_eq!(c.used(), 0);
    assert!(c.spans.is_empty());
}

#[test]
fn the_ranking_sums_per_key_and_per_work_kind() {
    let mut c = attached();
    c.targets(rt(3840, 10));
    c.work(Work::Draw);
    c.work(Work::Draw);
    c.work(Work::Dispatch);
    c.end();
    let mut r = Ranking::default();
    for _ in 0..3 {
        r.add(&c.spans[0], 10_000_000);
        r.add(&c.spans[1], 1_000_000);
    }
    let top = r.top(15);
    assert_eq!(top.len(), 2);
    assert_eq!(top[0].1, PassTotals { ns: 30_000_000, spans: 3, draws: 6, dispatches: 0, indirect: 0 });
    assert_eq!(r.work_ns(Work::Draw), 30_000_000);
    assert_eq!(r.work_ns(Work::Dispatch), 3_000_000);
    assert_eq!(r.total_ns(), 33_000_000);
    assert_eq!(r.top(1).len(), 1);
    let line = pass_line(1, &top[0].0, &top[0].1, 1_000_000_000, "Vertex:01 Pixel:02");
    assert_eq!(
        line,
        "gpu-pass rank=1 ms_per_s=30.00 spans_per_s=3.0 draws=6 dispatches=0 indirect=0 list=direct work=draw targets=[3840x1920:fmt10] depth=none first_pipeline=Vertex:01 Pixel:02"
    );
    assert!(total_line(&r, 2_000_000_000).starts_with("gpu-pass-total ms_per_s=16.50 draw_ms=15.00 dispatch_ms=1.50"));
    r.clear();
    assert_eq!(r.total_ns(), 0);
}

#[test]
fn targets_text_names_unrecorded_views() {
    let mut t = rt(16, 2);
    t.count = 2;
    t.colors[1] = Target { width: 0, height: 0, format: -1 };
    t.depth = Some(Target { width: 16, height: 8, format: 40 });
    assert_eq!(colors_text(&t), "[16x8:fmt2,?]");
    assert_eq!(depth_text(&t), "16x8:fmt40");
}

#[test]
fn a_block_is_ready_when_its_first_and_last_values_arrived() {
    assert!(!block_ready(&[]));
    assert!(!block_ready(&[5, 0]));
    assert!(!block_ready(&[0, 9]));
    assert!(block_ready(&[5, 6, 9]));
}

#[test]
fn the_sampled_ranking_scales_to_every_frame() {
    let mut c = attached();
    c.work(Work::Draw);
    c.end();
    let mut r = Ranking::default();
    r.add(&c.spans[0], 1_000);
    r.scale(120, 2);
    assert_eq!((r.total_ns(), r.spans(), r.work_ns(Work::Draw)), (60_000, 60, 60_000));
    let t = r.top(1)[0].1;
    assert_eq!(t.draws, 60);
}
