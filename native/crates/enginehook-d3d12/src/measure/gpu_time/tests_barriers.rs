use super::*;

const PIXEL_READ: (u32, u32, u32) = (0x1000, 0x80, 6);
const COMPUTE_READ: (u32, u32, u32) = (0x80, 0x80, 6);
const COPY_READ: (u32, u32, u32) = (0x200, 0x800, 7);
const UAV: (u32, u32, u32) = (0x1000, 0x10, 3);
const TARGET: (u32, u32, u32) = (0x40, 0x8, 2);
const FRESH: (u32, u32, u32) = (0, 0x8000_0000, u32::MAX);

fn shape(resource: usize, from: (u32, u32, u32), to: (u32, u32, u32)) -> Shape {
    Shape { resource, sync: [from.0, to.0], access: [from.1, to.1], layout: [from.2, to.2], range: [u32::MAX, 0, 0, 0, 0, 0], flags: 0 }
}

/// Events (and units) per row name of one closed list.
fn closed(mut census: ListCensus) -> HashMap<String, (u64, u64)> {
    let mut totals = Totals::new();
    census.close(&mut totals);
    totals.into_iter().map(|((_, _, row), sums)| (row.name(), sums)).collect()
}

fn list(compute: bool) -> ListCensus {
    let mut census = ListCensus::default();
    census.begin(compute);
    census
}

#[test]
fn records_and_calls_are_sorted_by_what_the_list_proves() {
    let mut l = list(false);
    // Before any work: the list's first call, a shared-memory activation.
    l.call(1, [shape(1, FRESH, TARGET)].into_iter());
    l.command(Ops::DRAW);
    // A real dependency, with one of the same stage beside it.
    l.call(1, [shape(1, TARGET, PIXEL_READ), shape(2, UAV, UAV)].into_iter());
    // No work since: one drain with the call before, and the pair cancels.
    l.call(1, [shape(1, PIXEL_READ, TARGET)].into_iter());
    l.command(Ops::DISPATCH);
    // Reads on both sides: a drain nothing asks for.
    l.call(1, [shape(3, COMPUTE_READ, PIXEL_READ)].into_iter());
    l.command(Ops::DISPATCH);
    l.call(1, [shape(3, PIXEL_READ, COPY_READ)].into_iter());
    l.command(Ops::DISPATCH);
    l.call(1, [shape(2, UAV, UAV)].into_iter());
    let rows = closed(l);
    let events = |name: &str| rows.get(name).map_or(0, |sums| sums.0);
    for (name, n) in [
        ("record/activate", 1),
        ("record/depend", 1),
        ("record/round-trip", 1),
        ("record/chain", 0),
        ("record/read-read", 1),
        ("record/read-layout", 1),
        ("record/uav-order", 2),
        ("call/first", 1),
        ("call/idle", 1),
        ("call/spare", 1),
        ("call/uav-only", 1),
        ("call/needed", 2),
        // The last two calls name all shading after dispatches alone.
        ("call/wide", 2),
        ("list/barriers-only", 0),
    ] {
        assert_eq!(events(name), n, "{name}");
    }
}

#[test]
fn a_barrier_or_a_query_is_no_work() {
    let mut l = list(true);
    l.call(4, [shape(1, UAV, COMPUTE_READ)].into_iter());
    l.command(Ops::BARRIER);
    l.command(Ops::QUERY);
    l.call(4, [shape(1, COMPUTE_READ, COPY_READ)].into_iter());
    let rows = closed(l);
    assert_eq!(rows["record/chain"].0, 1);
    assert_eq!(rows["call/idle"].0, 1);
    assert_eq!(rows["list/barriers-only"], (1, 2));
}

#[test]
fn a_label_has_the_work_of_its_own_part_beside_it() {
    let mut l = list(false);
    l.command(Ops::DRAW);
    l.command(Ops::DRAW);
    l.label_wait(2, 7);
    l.command(Ops::DRAW);
    l.label_write(2, 8);
    l.command(Ops::DISPATCH);
    l.command(Ops::COPY);
    l.command(Ops::DRAW);
    // A cut ends the part: later work belongs to neither label.
    l.part_end();
    l.label_wait(2, 9);
    l.command(Ops::DRAW);
    let rows = closed(l);
    assert_eq!(rows["label-wait/7"], (1, 2));
    assert_eq!(rows["label-write/8"], (1, 3));
    assert_eq!(rows["label-wait/9"], (1, 0));
}

#[test]
fn a_new_generation_starts_empty_and_rows_name_their_queue() {
    let mut l = list(true);
    l.command(Ops::DISPATCH);
    l.call(3, [shape(1, UAV, UAV)].into_iter());
    let mut totals = Totals::new();
    l.close(&mut totals);
    assert_eq!(
        tsv(5, 8, &totals),
        "5\t8\tcompute\t3\trecord/uav-order\t1\t0\n5\t8\tcompute\t3\tcall/uav-only\t1\t0\n"
    );
    l.begin(false);
    assert!(closed(l).is_empty());
}

#[test]
fn a_listed_frame_keeps_every_record_with_its_place() {
    assert!(!listed_frame(0) && listed_frame(LIST_EVERY) && !listed_frame(LIST_EVERY + 8));
    assert_eq!(LIST_EVERY % 8, 0, "a listed frame is a statistics frame");
    let mut l = list(false);
    l.call(1, [shape(9, UAV, UAV)].into_iter());
    assert!(l.take_lines().is_none());
    l.begin(false);
    l.keep_lines();
    l.command(Ops::DRAW);
    l.place(7, Some((1, 0xab)));
    l.call(3, [shape(1, TARGET, PIXEL_READ), shape(2, FRESH, UAV)].into_iter());
    l.command(Ops::DISPATCH);
    l.place(8, None);
    l.call(4, [shape(1, PIXEL_READ, TARGET)].into_iter());
    let (compute, lines) = l.take_lines().expect("kept");
    let text = list_tsv(2048, compute, &lines);
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0], "b\t2048\tdirect\t7\t0\t1\tdraw\t3\t1:0xab\trecord/depend\t0x1\t0x40>0x1000\t0x8>0x80\t2>6\t-1,0,0,0,0,0\t0");
    assert!(rows[1].contains("record/activate") && rows[1].contains("-1>3"));
    assert!(rows[2].starts_with("b\t2048\tdirect\t8\t1\t2\tdispatch\t4\t\t"));
    assert!(rows.iter().all(|r| r.split('\t').count() == LIST_HEADER.split('\t').count()));
}
