use super::*;
use crate::measure::gpu_time::marker::{by_time, tsv, Coverage, PassRanking, PassSpan, TSV_HEADER};

fn m(value: u32) -> Marker {
    Marker { cell: 0, value }
}

fn head(first: usize, ops: u16) -> What {
    What::Head(one(first, Ops(ops)))
}

/// A head outside every phase in which only `first` ran.
fn one(first: usize, ops: Ops) -> Head {
    Head { first, last: first, ops, ..Head::default() }
}

fn stretch(what: What, ns: u64) -> Stretch {
    Stretch { what, ns, n: 1, max_ns: ns, frame: 1 }
}

fn name(p: usize) -> String {
    match p {
        1 | 2 => "Vertex:0a Pixel:0b".to_owned(),
        _ => "Compute:0c".to_owned(),
    }
}

#[test]
fn a_part_without_a_marker_is_one_head_of_its_first_program() {
    let part = PartNote::default();
    part.open(None);
    part.note(Ops::BARRIER, || 0);
    part.pipeline(1);
    part.pipeline(7);
    part.note(Ops::DISPATCH, || 0);
    part.pipeline(8);
    part.note(Ops::DISPATCH, || 0);
    part.note(Ops::DRAW, || 0);
    let ops = Ops(Ops::BARRIER.0 | Ops::DISPATCH.0 | Ops::DRAW.0);
    let phases = Phases { outside: true, ..Phases::default() };
    assert_eq!(part.close(), Some(Head { phases, last: 8, mixed: true, ..one(7, ops) }));
    // Closed: nothing is noted until the next part opens.
    part.note(Ops::COPY, || 0);
    assert_eq!(part.close(), None);
    part.reset();
    part.open(None);
    assert_eq!(part.close(), Some(Head::default()), "an empty part, with no pipeline of the generation before");
}

#[test]
fn the_first_timed_marker_ends_the_head_once() {
    let part = PartNote::default();
    part.open(None);
    part.pipeline(7);
    part.note(Ops::MESH, || 0);
    let phases = Phases { outside: true, ..Phases::default() };
    assert_eq!(part.marker(true), Some(Head { phases, ..one(7, Ops::MESH) }));
    // The rest of the part is the marker's own.
    part.note(Ops::DISPATCH, || 0);
    assert_eq!(part.marker(true), None);
    assert_eq!(part.marker(false), None);
    assert_eq!(part.close(), None);
}

#[test]
fn a_label_cut_carries_its_marker_until_the_next_one() {
    let part = PartNote::default();
    part.open(Some(m(9)));
    part.note(Ops::DISPATCH, || 0);
    let carried = Head { carried: Some(m(9)), ..Head::default() };
    assert_eq!(part.marker(true), Some(carried));
    assert_eq!(part.close(), None);
    part.open(Some(m(9)));
    assert_eq!(part.close(), Some(carried));
}

#[test]
fn an_untimed_marker_leaves_the_head_open_and_ends_the_carry() {
    let part = PartNote::default();
    part.open(Some(m(9)));
    assert_eq!(part.marker(false), None);
    part.pipeline(7);
    part.note(Ops::DISPATCH, || 0);
    let head = part.close().unwrap();
    assert_eq!((head.carried, head.first, head.ops.name().as_str()), (None, 7, "dispatch+marker-untimed"));
}

#[test]
fn gaps_are_between_parts_and_named_foreign_across_another_list() {
    let mut gaps = Gaps::default();
    for part in [Some((100, 200)), Some((204, 300)), None, Some((350, 400)), Some((410, 500))] {
        gaps.next(part);
    }
    assert_eq!(gaps.sums, [(14, 2, 10), (50, 1, 50)]);
    // Parts and gaps add up to first open .. last close.
    assert_eq!(100 + 96 + 50 + 90 + 14 + 50, 500 - 100);
}

/// The head of a part that ran `(pipeline, kind, phase)` in order.
fn ran(work: &[(usize, Ops, u32)]) -> Head {
    let part = PartNote::default();
    part.open(None);
    for &(pipeline, op, phase) in work {
        part.pipeline(pipeline);
        part.note(op, || phase);
    }
    part.close().unwrap()
}

#[test]
fn the_last_program_is_the_last_that_worked_not_the_last_bound() {
    let part = PartNote::default();
    part.open(None);
    for pipeline in [7, 8, 9] {
        part.pipeline(pipeline);
        part.note(Ops::DISPATCH, || 0);
    }
    part.pipeline(10);
    let head = part.close().unwrap();
    assert_eq!((head.first, head.last, head.mixed), (7, 9, true));
    // Back to the first one: still not that program's alone.
    let head = ran(&[(7, Ops::DRAW, 0), (8, Ops::DRAW, 0), (7, Ops::DRAW, 0)]);
    assert_eq!((head.first, head.last, head.mixed), (7, 7, true));
}

#[test]
fn a_head_is_a_phases_only_when_all_of_its_work_is() {
    assert_eq!(ran(&[(7, Ops::MESH, 22), (8, Ops::MESH, 22), (8, Ops::CLEAR, 22)]).phases.whole(), Some(22));
    // Any piece outside, before or after, or in another phase.
    assert_eq!(ran(&[(7, Ops::DISPATCH, 0), (8, Ops::MESH, 22)]).phases.whole(), None);
    assert_eq!(ran(&[(8, Ops::MESH, 22), (7, Ops::MESH, 0)]).phases.whole(), None);
    assert_eq!(ran(&[(8, Ops::MESH, 22), (7, Ops::MESH, 23)]).phases.whole(), None);
    // A barrier has no place; no work at all is no phase.
    assert_eq!(ran(&[(0, Ops::BARRIER, 0), (8, Ops::MESH, 22)]).phases.whole(), Some(22));
    assert_eq!(ran(&[(0, Ops::BARRIER, 22)]).phases.whole(), None);
    // The phase is not read again for a command seen since the last bind.
    let part = PartNote::default();
    part.open(None);
    part.note(Ops::DRAW, || 5);
    part.note(Ops::DRAW, || panic!("read per draw"));
}

#[test]
fn the_rows_say_how_much_of_a_head_its_programs_name() {
    let name = |p: usize| format!("Compute:{p:02x}");
    let mut l = Ledger::default();
    for head in [
        ran(&[(1, Ops::DISPATCH, 0)]),
        ran(&[(1, Ops::DISPATCH, 0), (2, Ops::DISPATCH, 0), (3, Ops::DISPATCH, 0)]),
        ran(&[(1, Ops::DISPATCH, 0), (4, Ops::MESH, 0)]),
        ran(&[(1, Ops::DISPATCH, 0), (5, Ops::MESH, 0)]),
        ran(&[(4, Ops::MESH, 22)]),
        ran(&[(5, Ops::MESH, 22), (6, Ops::MESH, 22)]),
    ] {
        l.add(false, &stretch(What::Head(head), 10));
        l.add_work(&head, &Counts::default(), &[], None);
    }
    let mut rows = Vec::new();
    l.rows(&name, &mut rows);
    by_time(&mut rows);
    let got: Vec<_> = rows.iter().map(|r| (r.marker.as_str(), r.totals.ns)).collect();
    assert_eq!(
        got,
        vec![
            ("phase:22", 20),
            ("unmarked/mesh+dispatch/Compute:01..*", 20),
            ("unmarked/dispatch/Compute:01", 10),
            ("unmarked/dispatch/Compute:01..Compute:03", 10),
        ]
    );
}

#[test]
fn rows_are_keyed_by_program_and_kinds_of_work() {
    let mut l = Ledger::default();
    let draw_barrier = Ops::DRAW.0 | Ops::BARRIER.0;
    l.add(false, &stretch(head(1, Ops::DRAW.0), 10));
    l.add(false, &stretch(head(2, draw_barrier), 20));
    l.add(false, &stretch(head(0, Ops::BARRIER.0), 3));
    l.add(false, &stretch(head(0, 0), 1));
    l.add(true, &stretch(head(3, Ops::DISPATCH.0), 5));
    l.add(false, &stretch(What::ListGap, 2));
    let mut rows = Vec::new();
    l.rows(&name, &mut rows);
    by_time(&mut rows);
    let got: Vec<_> = rows.iter().map(|r| (r.compute_list, r.marker.as_str(), r.totals.ns, r.totals.calls)).collect();
    assert_eq!(
        got,
        vec![
            (false, "unmarked/draw/Vertex:0a+Pixel:0b", 30, 2),
            (true, "unmarked/dispatch/Compute:0c", 5, 1),
            (false, "unmarked/barrier", 3, 1),
            (false, "list-gap", 2, 1),
            (false, "unmarked/empty", 1, 1),
        ]
    );
    assert_eq!((l.queue_ns(false), l.queue_ns(true), l.count(false)), (36, 5, 5));
}

/// The rows of a period's TSV as (marker, queue, ms per frame).
fn parsed(text: &str) -> Vec<(String, String, f64)> {
    let columns = TSV_HEADER.trim_end().split('\t').count();
    text.lines()
        .map(|line| {
            let c: Vec<_> = line.split('\t').collect();
            assert_eq!(c.len(), columns, "{line}");
            (c[2].to_owned(), c[3].to_owned(), c[7].parse().unwrap())
        })
        .collect()
}

#[test]
fn the_table_adds_up_to_busy_time_with_and_without_a_limit() {
    let mut r = PassRanking::default();
    let written = PassSpan { compute_list: false, marker: Some(m(0xAB)), written: true, begin: 0, end: 1, first_run: 0, runs: 0, stats: None, list: 0 };
    for frame in 0..2 {
        r.add(&written, 4_000_000, frame, std::iter::empty());
    }
    // The far side of a cut joins its pass; the rest is unmarked.
    let carried = What::Head(Head { carried: Some(m(0xAB)), ..Head::default() });
    r.add_stretch(false, &stretch(carried, 1_000_000));
    r.add_stretch(false, &stretch(head(1, Ops::DRAW.0), 6_000_000));
    r.add_stretch(false, &stretch(What::ListGap, 500_000));
    r.add_stretch(true, &stretch(head(3, Ops::DISPATCH.0), 3_000_000));
    let c = Coverage { direct_busy_ns: 16_000_000, compute_busy_ns: 2_000_000, presented: 2, stats_frames: 0 };
    let mut rows = r.rows();
    r.unmarked.rows(&name, &mut rows);
    by_time(&mut rows);
    assert_eq!((rows[0].marker.as_str(), rows[0].totals.ns, rows[0].totals.calls), ("0x000000ab", 9_000_000, 2));
    for limit in [512, 1, 0] {
        let table = parsed(&tsv(1, &r, &rows, limit, &c, 1_000_000_000, &name));
        for (queue, busy) in [("direct", 8.0), ("compute", 1.0)] {
            let sum: f64 = table.iter().filter(|row| row.1 == queue).map(|row| row.2).sum();
            assert!((sum - busy).abs() < 1e-3, "limit {limit} {queue}: {sum}");
        }
        assert_eq!(table.iter().any(|row| row.0 == "rest"), limit < rows.len());
        let of = |queue: &str| table.iter().find(|row| row.0 == "unexplained" && row.1 == queue).unwrap().2;
        assert_eq!((of("direct"), of("compute")), (0.25, -0.5));
    }
}

#[test]
fn a_frame_value_split_by_a_cut_is_still_varying() {
    let mut r = PassRanking::default();
    let span = PassSpan { compute_list: false, marker: Some(m(1234)), written: true, begin: 0, end: 1, first_run: 0, runs: 0, stats: None, list: 0 };
    r.add(&span, 10, 1, std::iter::empty());
    let carried = What::Head(Head { carried: Some(m(1234)), ..Head::default() });
    r.add_stretch(false, &stretch(carried, 5));
    let rows = r.rows();
    assert_eq!((rows.len(), rows[0].marker.as_str(), rows[0].totals.ns), (1, "varying", 15));
}
