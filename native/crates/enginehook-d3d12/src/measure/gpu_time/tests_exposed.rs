use super::*;

fn part(frame: u64, begin: u64, end: u64, accel: u8) -> Option<Part> {
    Some(Part { frame, begin, end, accel })
}

/// Both queues move past frame `frame`.
fn settle(c: &mut Collector, frame: u64) {
    c.direct(frame + SETTLE, Some((1_000_000, 1_000_001)));
    c.compute(frame + SETTLE, part(frame + SETTLE, 1_000_000, 1_000_001, 0));
}

#[test]
fn only_compute_time_outside_the_direct_executes_is_exposed() {
    let mut c = Collector::new();
    c.direct(1, Some((100, 200)));
    c.direct(1, Some((300, 400)));
    // 50..100 exposed; the two parts overlap, so their union counts once.
    c.compute(1, part(1, 50, 150, 1 | 4));
    c.compute(1, part(1, 140, 250, 0));
    assert!(c.close().is_empty(), "the frame is not settled");
    settle(&mut c, 1);
    let rows = c.close();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!((row.frame, row.lists, row.busy, row.exposed), (1, 2, 200, 50 + 50));
    assert_eq!(row.accel, vec![(5, 100, 50)]);
    assert!(c.close().is_empty(), "a frame closes once");
}

#[test]
fn compute_of_a_frame_is_covered_by_the_direct_work_of_the_one_before() {
    let mut c = Collector::new();
    c.direct(1, Some((100, 200)));
    c.compute(2, part(2, 150, 260, 2));
    c.direct(2, Some((250, 300)));
    settle(&mut c, 2);
    assert_eq!(c.close()[0].exposed, 50);
}

#[test]
fn a_queue_that_stops_reporting_does_not_hold_the_frames_back() {
    let mut c = Collector::new();
    c.compute(1, part(1, 10, 20, 0));
    c.compute(1, None);
    c.direct(1 + GIVE_UP, None);
    let rows = c.close();
    assert_eq!((rows.len(), rows[0].exposed, rows[0].untimed), (1, 10, 1));
}

#[test]
fn ticks_land_on_the_cpu_clock_before_and_after_the_calibration() {
    // 100 MHz GPU, 10 MHz CPU; calibrated at GPU 5000 = CPU 2000 (200 us).
    let at = |ticks| to_cpu_ns(ticks, (5_000, 2_000), 100_000_000, 10_000_000);
    assert_eq!(at(5_100), Some(201_000));
    assert_eq!(at(4_900), Some(199_000));
    assert_eq!(at(0), None);
    assert_eq!(to_cpu_ns(1, (0, 0), 1, 1), None);
}

#[test]
fn a_row_names_each_acceleration_structure_list() {
    let row = Row { frame: 7, lists: 3, busy: 3_000_000, exposed: 1_000_000, accel: vec![(1, 500_000, 250_000), (2 | 4, 100_000, 0)], untimed: 0 };
    let text = tsv_row(&row);
    assert_eq!(text, "7\t3\t3.0000\t1.0000\t2\t0.6000\t0.2500\t0\tblas:0.5000/0.2500,refit+tlas:0.1000/0.0000\n");
    assert_eq!(text.matches('\t').count(), TSV_HEADER.matches('\t').count());
    assert_eq!((accel_bit(SpanKind::AccelRehydrate), accel_name(ACCEL_COPY)), (8, "copy".to_owned()));
}
