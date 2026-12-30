use super::*;
use crate::measure::gpu_time::program::{Cursor, PER_BLOCK};
use crate::measure::gpu_time::Work;

fn span(key: usize, offset: u64) -> MeshSpan {
    MeshSpan { key, offset, sample: None }
}

fn run(key: usize, executes: u32) -> MeshRun {
    MeshRun { key, mixed: false, executes, begin: 0, end: 1 }
}

fn attached() -> Cursor {
    let mut c = Cursor::for_list(false);
    c.block = Some((0, 1));
    c
}

/// One mesh execute as the list slot records it: its call, then its run.
fn execute(c: &mut Cursor, key: usize) -> Vec<u16> {
    [c.work_mesh(), c.mesh_begin(key, 0)].into_iter().flatten().collect()
}

#[test]
fn calls_and_runs_sum_per_buffer() {
    let mut r = MeshRanking::default();
    r.add(&span(0xA, 32));
    r.add(&span(0xA, 64));
    r.add(&span(0xB, 16));
    r.add_run(&run(0xA, 2), Some(10_000));
    r.add_run(&run(0xA, 1), None);
    let rows = r.rows();
    assert_eq!(rows.len(), 2);
    let a = rows.iter().find(|row| row.key == 0xA).unwrap().totals;
    assert_eq!((a.calls, a.runs, a.run_executes, a.run_ns), (2, 1, 2, 10_000));
    assert_eq!(a.executes_per_run(), 2.0);
    assert_eq!(r.lost, 1);
    let all = r.total();
    assert_eq!((all.calls, all.runs), (3, 1));
}

#[test]
fn rows_rank_by_run_time_then_calls() {
    let mut r = MeshRanking::default();
    for key in 1..=3 {
        r.add(&span(key, 0));
    }
    r.add(&span(3, 16));
    r.add_run(&run(1, 1), Some(1_000));
    r.add_run(&run(2, 1), Some(5_000));
    let keys: Vec<usize> = r.rows().iter().map(|row| row.key).collect();
    assert_eq!(keys, vec![2, 1, 3]);
}

#[test]
fn the_offsets_give_the_buffer_alignment() {
    let mut r = MeshRanking::default();
    for i in 1..4u64 {
        r.add(&span(7, 32 * i));
    }
    r.add(&span(8, 0));
    let rows = r.rows();
    assert_eq!(rows.iter().find(|row| row.key == 7).unwrap().totals.alignment(), 32);
    assert_eq!(rows.iter().find(|row| row.key == 8).unwrap().totals.alignment(), 0);
}

#[test]
fn buffers_past_the_bound_go_to_other() {
    let mut r = MeshRanking::default();
    for key in 1..=KEYS + 2 {
        r.add(&span(key, 0));
    }
    assert_eq!(r.keys(), KEYS);
    assert_eq!(r.other.calls, 2);
    assert_eq!(r.total().calls, (KEYS + 2) as u64);
    r.clear();
    assert_eq!(r.total(), MeshTotals::default());
}

#[test]
fn the_line_names_runs_and_the_top_buffers() {
    let mut r = MeshRanking::default();
    for i in 0..4u64 {
        r.add(&span(0x10, 32 * (i + 1)));
    }
    r.add_run(&run(0x10, 3), Some(6_000));
    r.add_run(&MeshRun { mixed: true, ..run(0x10, 1) }, Some(2_000));
    let rows = r.rows();
    let line = report_line(&r, &rows, TOP, 2, 1_000_000_000);
    assert!(
        line.starts_with("gpu-mesh-indirect calls_per_frame=2 runs_per_frame=1.0 executes_per_run=2.0 run_ms_per_frame=0.004 timed_pct=100.0 us_per_run=4.00 max_run_us=6.0 mixed_runs=1 "),
        "{line}"
    );
    assert!(line.contains("top=0x10=2c,1.0r,0.004ms,a32"), "{line}");
    let empty = MeshRanking::default();
    assert!(report_line(&empty, &[], TOP, 0, 0).ends_with("top=none"));
    let row = tsv_row(3, 1, &rows[0], 2);
    assert!(row.starts_with("3\t1\t0x10\t32\t2.0\t1.00\t2.0\t100.0\t0.0040\t6.0"), "{row}");
    assert_eq!(row.matches('\t').count(), TSV_HEADER.matches('\t').count());
}

#[test]
fn consecutive_mesh_executes_share_one_run_and_two_timestamps() {
    let mut c = attached();
    c.pipeline(1);
    // The first execute opens the pass (its call) and the run.
    assert_eq!(execute(&mut c, 5), vec![0, 1]);
    for _ in 0..99 {
        assert!(execute(&mut c, 5).is_empty());
    }
    assert!(execute(&mut c, 6).is_empty());
    assert_eq!(c.mesh.len(), 101);
    // The next other call ends the run at its own timestamp.
    assert_eq!(c.work(Work::Draw), Some(2));
    assert_eq!(c.mesh_runs, vec![MeshRun { key: 5, mixed: true, executes: 101, begin: 1, end: 2 }]);
    assert_eq!(c.end(), Some(3));
    assert_eq!(c.used(), 4);
}

#[test]
fn a_marker_or_a_cut_ends_the_mesh_run_at_its_timestamp() {
    let mut c = attached();
    execute(&mut c, 5);
    let marker = crate::measure::gpu_time::marker::Marker::at(0, 7);
    assert_eq!(c.marker(marker), Some(2));
    assert_eq!(c.mesh_runs[0].end, 2);
    assert_eq!(execute(&mut c, 5), vec![3]);
    assert_eq!(c.end(), Some(4));
    assert_eq!(c.mesh_runs[1], MeshRun { key: 5, mixed: false, executes: 1, begin: 3, end: 4 });
    assert_eq!(c.passes.len(), 2);
}

#[test]
fn a_mesh_run_without_room_is_counted_and_every_end_fits() {
    let mut c = Cursor::for_list(false);
    // No block: the execute is counted, untimed.
    assert!(execute(&mut c, 5).is_empty());
    assert_eq!(c.mesh.len(), 1);
    c.reset();
    c.block = Some((0, 1));
    c.detail = true;
    // Alternate runs and draws on changing pipelines until the block fills.
    for i in 0..usize::from(PER_BLOCK) {
        c.pipeline(i);
        execute(&mut c, 5);
        c.pipeline(i + 7);
        c.work(Work::Draw);
    }
    assert!(c.used() <= PER_BLOCK);
    let last = c.end();
    assert!(c.used() <= PER_BLOCK, "{last:?} {}", c.used());
    assert!(c.mesh_runs.iter().all(|r| r.begin < r.end && r.end < PER_BLOCK));
    assert!(c.runs.iter().filter(|r| r.timed()).all(|r| r.begin < r.end && r.end < PER_BLOCK));
    assert!(c.passes.iter().all(|p| p.begin <= p.end && p.end < PER_BLOCK));
}

#[test]
fn group_samples_and_barrier_runs_shape_the_buffer() {
    let mut r = MeshRanking::default();
    r.add_with(&span(0xA, 0), Some(1));
    r.add_with(&span(0xA, 32), Some(1));
    r.add_with(&span(0xA, 64), Some(40));
    r.add_with(&span(0xA, 96), None);
    let a = r.rows()[0].totals;
    assert_eq!((a.calls, a.sampled, a.group_sum), (4, 3, 42));
    assert_eq!(a.groups.count[1], 2);
    assert_eq!(a.groups.count[6], 1);
    let arg = crate::measure::gpu_time::work::ArgBuffer { key: 0xA, barriers: 2, executes: 4, max_run: 3, from: [0, 2, 0, 0, 0, 0, 0], ..Default::default() };
    let line = shape_line(&r, &r.rows(), &[arg], 8, 2);
    assert!(line.contains(" groups=1:1.0,32-63:0.5 top="), "{line}");
    assert!(line.ends_with("top=0xa=2c,g14.00,1:1.0,32-63:0.5,b1.0,run2.0,maxrun3,from{uav:1.0}"), "{line}");
    let row = shape_tsv_row(1, 0xA, Some(&a), Some(&arg), 2);
    assert_eq!(row.matches('\t').count(), SHAPE_TSV_HEADER.matches('\t').count());
    let bare = shape_tsv_row(1, 0xB, None, None, 2);
    assert_eq!(bare.matches('\t').count(), SHAPE_TSV_HEADER.matches('\t').count());
}
