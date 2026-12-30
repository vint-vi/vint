use super::timeline::*;

fn cal() -> Calibration {
    Calibration { gpu: 1_000, cpu: 5_000_000, gpu_frequency: 100_000_000, cpu_frequency: 10_000_000 }
}

#[test]
fn gpu_ticks_map_onto_the_qpc_clock_in_microseconds() {
    let c = cal();
    // The calibration point: 5_000_000 QPC ticks at 10 MHz = 500_000 us.
    assert_eq!(gpu_to_qpc_us(1_000, &c), Some(500_000));
    // 100 MHz: 100 ticks per us.
    assert_eq!(gpu_to_qpc_us(1_000 + 25_000, &c), Some(500_250));
    // Before the calibration point.
    assert_eq!(gpu_to_qpc_us(1_000 - 500, &c), Some(499_995));
    assert_eq!(gpu_to_qpc_us(5, &Calibration { gpu_frequency: 0, ..c }), None);
    assert_eq!(gpu_to_qpc_us(5, &Calibration { cpu_frequency: 0, ..c }), None);
}

#[test]
fn two_queues_with_different_clocks_land_on_one_axis() {
    let a = Calibration { gpu: 0, cpu: 10_000_000, gpu_frequency: 100_000_000, cpu_frequency: 10_000_000 };
    let b = Calibration { gpu: 7_000_000, cpu: 10_000_000, gpu_frequency: 25_000_000, cpu_frequency: 10_000_000 };
    // 1 s on both clocks.
    assert_eq!(gpu_to_qpc_us(100_000_000, &a), Some(2_000_000));
    assert_eq!(gpu_to_qpc_us(32_000_000, &b), Some(2_000_000));
}

#[test]
fn union_merges_touching_and_overlapping_spans() {
    assert_eq!(union(&[(10, 20), (0, 5), (5, 8), (18, 30), (40, 40), (50, 45)]), vec![(0, 8), (10, 30)]);
    assert!(union(&[]).is_empty());
}

#[test]
fn intersection_and_total_of_unions() {
    let a = [(0, 10), (20, 30), (40, 50)];
    let b = [(5, 25), (45, 60)];
    assert_eq!(intersect(&a, &b), vec![(5, 10), (20, 25), (45, 50)]);
    assert_eq!(total(&intersect(&a, &b)), 15);
    assert!(intersect(&a, &[]).is_empty());
    assert!(intersect(&[(0, 5)], &[(5, 9)]).is_empty());
}

#[test]
fn overlap_figures_split_compute_into_hidden_and_exposed() {
    // Direct busy 0..40 and 60..100 (idle 40..60); compute 30..70 and 120..130.
    let o = overlap(&[(0, 40), (60, 100)], &[(30, 70), (120, 130)]);
    assert_eq!(o.direct_busy, 80);
    assert_eq!(o.compute_busy, 50);
    // 30..40 and 60..70 hidden.
    assert_eq!(o.overlap, 20);
    assert_eq!(o.compute_exposed, 30);
    assert_eq!(o.direct_idle_waiting, 20);
}

#[test]
fn overlap_without_compute_or_direct_is_zero_where_it_must_be() {
    let o = overlap(&[(0, 10)], &[]);
    assert_eq!((o.compute_busy, o.overlap, o.direct_idle_waiting), (0, 0, 0));
    let o = overlap(&[], &[(0, 10)]);
    assert_eq!((o.direct_busy, o.overlap, o.compute_exposed, o.direct_idle_waiting), (0, 0, 10, 0));
}

fn row(queue: &str, compute: bool, kind: &str, seq: u64, begin: i64, end: i64) -> Row {
    Row { frame: 120, queue: queue.into(), compute, kind: kind.into(), seq, begin, end }
}

#[test]
fn a_frame_is_written_relative_to_its_first_direct_execute() {
    let rows = [
        row("compute0", true, "exec", 3, 1_040, 1_090),
        row("direct", false, "exec", 7, 1_000, 1_060),
        row("direct", false, "barrier+draw", 9, 1_010, 1_050),
    ];
    let (timeline, table) = frame_tables(120, &rows).unwrap();
    assert_eq!(
        timeline,
        "120\tdirect\texec\t7\t0\t60\n120\tdirect\tbarrier+draw\t9\t10\t50\n120\tcompute0\texec\t3\t40\t90\n"
    );
    // Direct 0..60, compute 40..90: 20 overlap, 30 exposed, no idle.
    assert_eq!(table, "120\t60\t50\t20\t30\t0\n");
    assert!(frame_tables(120, &[]).is_none());
}

#[test]
fn only_every_120th_frame_is_sampled() {
    assert!(sampled(0) && sampled(120) && sampled(240));
    assert!(!sampled(60) && !sampled(119));
}
