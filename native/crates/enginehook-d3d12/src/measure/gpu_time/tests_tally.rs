use super::*;
use crate::measure::gpu_time::marker::{Marker, PassRanking};
use crate::measure::gpu_time::program::{Cursor, StatsOp};
use crate::measure::gpu_time::unmarked::{Ops, Stretch, What};
use crate::measure::gpu_time::work::{counted, tsv_row, Stats, TSV_HEADER};

fn m(value: u32) -> Marker {
    Marker { cell: 0, value }
}

/// A cursor of a statistics generation with its block.
fn counting() -> Cursor {
    let mut c = Cursor::for_list(false);
    c.block = Some((0, 1));
    c.counting = true;
    c.stats_on = true;
    c
}

fn ops(c: &mut Cursor) -> Vec<StatsOp> {
    c.take_stats().into_iter().filter(|op| *op != StatsOp::None).collect()
}

fn name(p: usize) -> String {
    format!("Mesh:{p:02x} Pixel:0b")
}

fn unmarked(first: usize) -> Head {
    Head { first, last: first, ops: Ops::MESH, ..Head::default() }
}

#[test]
fn changes_are_counted_between_consecutive_mesh_executes_only() {
    let mut r = Recorder::default();
    for pipeline in [1, 1, 2, 1] {
        r.mesh(pipeline);
    }
    r.root(7);
    r.root(7);
    r.root(8);
    r.quad_variant();
    r.direct();
    r.direct();
    r.end_pass(0);
    // The next stretch starts over: its first execute is no change.
    r.mesh(5);
    r.end_pass(1);
    // Nothing counted: no segment.
    r.end_pass(2);
    let [a, b] = r.done.segments[..] else { panic!("two segments") };
    assert_eq!(a.counts, Counts { mesh: 4, pipeline_changes: 2, root_changes: 1, quad_variants: 1, direct: 2 });
    assert_eq!(r.done.programs_of(&a), &[(1, 2), (2, 1), (1, 1)]);
    assert_eq!((b.owner, b.counts.mesh, b.counts.pipeline_changes), (Owner::Pass(1), 1, 0));
    assert_eq!(r.done.programs_of(&b), &[(5, 1)]);
}

#[test]
fn a_head_with_mesh_executes_has_one_query_that_ends_at_the_first_marker() {
    let mut c = counting();
    c.mesh_tally(3, true);
    assert_eq!(ops(&mut c), vec![StatsOp::Begin(0)]);
    c.mesh_tally(3, true);
    assert_eq!(ops(&mut c), vec![]);
    assert_eq!(c.marker(m(0xAB)), Some(0));
    assert_eq!(ops(&mut c), vec![StatsOp::End(0), StatsOp::Begin(1)]);
    c.name_head(9, Some(0), unmarked(3));
    // Inside the pass the execute is the pass's.
    c.mesh_tally(4, true);
    assert_eq!(ops(&mut c), vec![]);
    c.end();
    assert_eq!(ops(&mut c), vec![StatsOp::End(1)]);
    let segments = &c.tally.done.segments;
    assert_eq!(segments[0].owner, Owner::Head { part: 9, end: Some(0), head: unmarked(3) });
    assert_eq!((segments[0].stats, segments[0].counts.mesh), (Some(0), 2));
    assert_eq!((segments[1].owner, segments[1].counts.mesh), (Owner::Pass(0), 1));
}

#[test]
fn a_part_without_a_marker_ends_its_query_at_the_close_and_needs_no_timestamp() {
    let mut c = counting();
    c.mesh_tally(3, true);
    ops(&mut c);
    assert_eq!(c.end(), None);
    assert_eq!(ops(&mut c), vec![StatsOp::End(0)]);
    c.name_head(4, None, unmarked(3));
    assert_eq!((c.used(), c.tally.done.segments.len()), (0, 1));
    // A second end finds nothing open.
    assert_eq!(c.end(), None);
    assert_eq!(ops(&mut c), vec![]);
    c.reset();
    assert!(c.tally.done.segments.is_empty() && !c.counting);
}

#[test]
fn a_head_with_only_the_titles_direct_dispatches_keeps_its_count() {
    let mut c = counting();
    c.tally.direct();
    assert_eq!(c.end(), None);
    assert_eq!(ops(&mut c), vec![]);
    c.name_head(4, None, unmarked(3));
    let [head] = c.tally.done.segments[..] else { panic!("one segment") };
    assert_eq!((head.stats, head.counts.mesh, head.counts.direct), (None, 0, 1));
}

#[test]
fn the_far_side_of_a_cut_is_counted_under_its_pass_with_its_statistics() {
    let mut r = PassRanking::default();
    let carried = Head { carried: Some(m(0xAB)), ..Head::default() };
    // Written twice, so it is a pass name and not a frame value.
    let mut c = counting();
    c.marker(m(0xAB));
    c.end();
    r.add(&c.passes[0], 1_000, 1, std::iter::empty());
    r.add(&c.passes[0], 1_000, 2, std::iter::empty());
    r.add_stretch(false, &Stretch { what: What::Head(carried), ns: 500, n: 1, max_ns: 500, frame: 2 });
    let counts = Counts { mesh: 6, ..Default::default() };
    r.add_head(&carried, &counts, &[(1, 6)], Some((500, Stats { ms: 600, ..Default::default() })));
    let rows = r.rows();
    assert_eq!(rows.len(), 1);
    let t = &rows[0].totals;
    assert_eq!((t.tally.mesh, t.stats.ms, t.stats_ns, t.stats_spans), (6, 600, 500, 1));
}

#[test]
fn the_work_table_has_the_unmarked_mesh_parts_with_their_programs() {
    let mut r = PassRanking::default();
    let head = unmarked(1);
    r.add_stretch(false, &Stretch { what: What::Head(head), ns: 4_000, n: 1, max_ns: 4_000, frame: 1 });
    r.add_stretch(false, &Stretch { what: What::ListGap, ns: 4_000, n: 1, max_ns: 4_000, frame: 1 });
    let counts = Counts { mesh: 6, pipeline_changes: 1, root_changes: 2, quad_variants: 0, direct: 3 };
    r.add_head(&head, &counts, &[(1, 4), (2, 2)], Some((4_000, Stats { ms: 600, ..Default::default() })));
    let mut rows = Vec::new();
    r.unmarked.rows(&name, &mut rows);
    let shown: Vec<_> = rows.iter().filter(|row| counted(row)).collect();
    assert_eq!(shown.len(), 1, "a gap is not work");
    let text = tsv_row(1, 1, shown[0], 8, 1, &name);
    let cells: Vec<&str> = text.trim_end_matches('\n').split('\t').collect();
    let columns: Vec<&str> = TSV_HEADER.trim_end().split('\t').collect();
    assert_eq!(cells.len(), columns.len());
    let cell = |column: &str| cells[columns.iter().position(|c| *c == column).unwrap()];
    assert_eq!(cell("mesh_per_frame"), "6.0");
    assert_eq!(cell("root_signature_changes_per_frame"), "2.0");
    assert_eq!(cell("mesh_direct_per_frame"), "3.0");
    assert_eq!(cell("ms_inv_per_mesh"), "100.00");
    assert_eq!((cell("mesh_programs"), cell("mesh1"), cell("mesh1_per_frame")), ("2", "Mesh:01+Pixel:0b", "4.0"));
}
