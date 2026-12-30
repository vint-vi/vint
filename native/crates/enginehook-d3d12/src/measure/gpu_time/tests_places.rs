use super::*;
use crate::measure::gpu_time::Work;

fn run(pipeline: usize, phase: u32, calls: u32) -> Run {
    Run { pipeline, work: Work::Draw, calls, begin: 0, end: 1, phase }
}

fn name(host: usize) -> String {
    match host {
        1 | 2 => "Vertex:0a Pixel:0b".to_owned(),
        _ => "Compute:0c".to_owned(),
    }
}

#[test]
fn every_nanosecond_of_a_pass_is_in_one_row() {
    let mut p = Places::default();
    p.add(false, Some(0x10), 5_000_000, [(run(1, 0, 2), 1_000_000), (run(2, 0, 1), 2_000_000), (run(3, 0, 1), 500_000)].into_iter());
    let text = p.tsv(7, 2, name);
    let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(rows[0], ["7", "direct", "0x00000010", "Vertex:0a+Pixel:0b", "1.50", "1.50000"]);
    assert_eq!(rows[1], ["7", "direct", "0x00000010", "(outside programs)", "0.00", "0.75000"]);
    let sum: f64 = rows.iter().map(|r| r[5].parse::<f64>().unwrap()).sum();
    assert!((sum - 2.5).abs() < 1e-9);
}

#[test]
fn a_run_before_every_marker_is_in_its_render_phase() {
    let mut p = Places::default();
    p.add(true, None, 300, [(run(3, 58, 1), 100), (run(1, 0, 1), 100)].into_iter());
    p.add(false, Some(9), 100, [(run(0, 58, 1), 100)].into_iter());
    let mut keys: Vec<_> = p.sums.keys().copied().collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            (false, Place::Marker(9), usize::MAX),
            (true, Place::Phase(58), OUTSIDE),
            (true, Place::Phase(58), 3),
            (true, Place::None, 1),
        ]
    );
}

#[test]
fn a_period_without_a_detail_frame_writes_nothing() {
    let mut p = Places::default();
    p.add(false, None, 10, [(run(1, 1, 1), 10)].into_iter());
    assert_eq!(p.tsv(1, 0, name), "");
    p.clear();
    assert_eq!(p.tsv(1, 1, name), "");
}
