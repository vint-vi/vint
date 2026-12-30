use super::*;

fn open() -> Part {
    let mut p = Part::default();
    p.open((3, 7));
    p
}

#[test]
fn a_part_stamps_its_first_call_once_and_counts_what_came_before() {
    let mut p = open();
    assert!(!p.note(Op::Barrier));
    assert!(!p.note(Op::Clear));
    assert!(!p.note(Op::Own));
    assert!(p.note(Op::Draw));
    assert!(!p.note(Op::Marker));
    assert!(!p.note(Op::Barrier));
    assert!(p.first);
    assert_eq!(p.before.0[Op::Barrier as usize], 1);
    assert_eq!(p.before.0[Op::Draw as usize], 0);
    assert_eq!(p.ops.0[Op::Barrier as usize], 2);
    assert_eq!(p.ops.0[Op::Marker as usize], 1);
    assert_eq!(mask_name(p.before.mask()), "barrier+clear+own");
}

#[test]
fn a_part_without_a_slot_counts_nothing() {
    let mut p = Part::default();
    assert!(!p.note(Op::Draw));
    assert_eq!(p.ops, Ops::default());
    let mut p = open();
    assert_eq!(p.take(), Some((3, 7)));
    assert!(!p.note(Op::Draw));
}

#[test]
fn copies_barriers_and_queries_never_open_a_pass() {
    for op in [Op::Barrier, Op::Clear, Op::Resolve, Op::Copy, Op::Query, Op::Own] {
        assert!(!op.opens(), "{op:?}");
    }
    for op in [Op::TextureCopy, Op::Draw, Op::Dispatch, Op::Indirect, Op::Marker] {
        assert!(op.opens(), "{op:?}");
    }
    assert_eq!(mask_name(0), "empty");
}

#[test]
fn a_part_splits_into_prologue_body_and_close_tail() {
    let t = part_times(&[100, 130, 400, 410], true).unwrap();
    assert_eq!((t.prologue, t.body, t.tail, t.start, t.end), (30, 270, 10, 100, 410));
    // Passless: start to close, no body; the first value is not read.
    let t = part_times(&[100, 0, 160, 170], false).unwrap();
    assert_eq!((t.prologue, t.body, t.tail), (60, 0, 10));
}

#[test]
fn a_part_needs_its_values_in_order() {
    assert!(!part_ready(&[100, 0, 400, 410], true));
    assert!(!part_ready(&[100, 130, 400, 0], true));
    assert!(!part_ready(&[100, 130, 400], true));
    assert_eq!(part_times(&[100, 90, 400, 410], true), None);
    assert_eq!(part_times(&[100, 130, 400, 300], true), None);
    assert_eq!(part_times(&[500, 0, 400, 410], false), None);
}

#[test]
fn an_execute_splits_into_lead_in_gaps_and_lead_out() {
    let s = stretches((10, 100), &[Some((15, 40)), Some((44, 80)), Some((83, 95))]);
    assert_eq!(s, vec![(Stretch::LeadIn, 5), (Stretch::Gap, 4), (Stretch::Gap, 3), (Stretch::LeadOut, 5)]);
}

#[test]
fn an_unknown_list_turns_its_stretch_foreign() {
    let s = stretches((10, 100), &[None, Some((30, 40)), None, Some((60, 80))]);
    assert_eq!(s, vec![(Stretch::Foreign, 20), (Stretch::Foreign, 20), (Stretch::LeadOut, 20)]);
    let s = stretches((10, 100), &[Some((12, 40)), None]);
    assert_eq!(s, vec![(Stretch::LeadIn, 2), (Stretch::Foreign, 60)]);
    // Out of order: that stretch is dropped, the rest kept.
    let s = stretches((10, 100), &[Some((5, 40)), Some((30, 90))]);
    assert_eq!(s, vec![(Stretch::LeadOut, 10)]);
}

#[test]
fn the_ledger_sums_parts_and_stretches_per_frame() {
    let mut l = Ledger::default();
    let mut before = Ops::default();
    before.0[Op::Barrier as usize] = 2;
    let with_first = PartRecord { compute_list: false, frame: 60, first: true, ops: before, before };
    let passless = PartRecord { compute_list: false, frame: 120, first: false, ops: before, before };
    let id = |t: u64| t * 1000;
    l.part(&with_first, &part_times(&[100, 130, 400, 410], true).unwrap(), id);
    l.part(&passless, &part_times(&[500, 0, 560, 570], false).unwrap(), id);
    l.execute(false, 2, &stretches((90, 580), &[Some((100, 410)), Some((500, 570))]), id);
    assert_eq!(l.frames, vec![60, 120]);
    assert_eq!(l.kind_ns(false, Kind::Prologue), 30_000);
    assert_eq!(l.kind_ns(false, Kind::Passless), 60_000);
    assert_eq!(l.kind_ns(false, Kind::Body), 270_000);
    assert_eq!(l.kind_ns(false, Kind::CloseTail), 20_000);
    assert_eq!(l.kind_ns(false, Kind::Stretch(Stretch::LeadIn)), 10_000);
    assert_eq!(l.kind_ns(false, Kind::Stretch(Stretch::Gap)), 90_000);
    assert_eq!(l.kind_ns(false, Kind::Stretch(Stretch::LeadOut)), 10_000);
    // The parts and stretches cover the execute exactly: 580 - 90 ticks.
    let all: u64 = l.rows.values().map(|t| t.ns).sum();
    assert_eq!(all, 490_000);
    let barrier_row = l.rows[&(false, Kind::Passless, 1 << Op::Barrier as usize)];
    assert_eq!((barrier_row.n, barrier_row.ops[Op::Barrier as usize]), (1, 2));
    let line = report_line(&l, false, 3);
    assert!(line.starts_with("gpu-lists queue=direct sampled_frames=2 executes=0.5"), "{line}");
    assert!(line.contains(" list-gap=0.045ms/0.5"), "{line}");
    assert!(line.contains(" sum=0.245ms"), "{line}");
    assert!(line.contains("top_passless=barrier:0.030ms/0.5"), "{line}");
    let tsv = tsv_rows(4, &l);
    assert!(tsv.contains("4\tdirect\tpassless\tbarrier\t0.50\t0.0300\t60.00\t60.0\t1.00"), "{tsv}");
    assert_eq!(tsv_header().split('\t').count(), tsv.lines().next().unwrap().split('\t').count());
    l.clear();
    assert!(l.rows.is_empty() && l.frames.is_empty());
}
