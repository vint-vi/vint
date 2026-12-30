use super::*;

fn cpu(frame: u64) -> Record {
    Record::Cpu(CpuFrame { frame, at: frame * 1000, wall: Some(1000), cpu: Some(400), ..CpuFrame::default() })
}

fn gpu(lane: GpuLane, frame: u64) -> Record {
    Record::Gpu(GpuFrame { lane, frame, span_ns: Some(5_000_000), busy_ns: 4_000_000, untimed: 0 })
}

fn push_all(joiner: &mut Joiner, records: &[Record]) -> Vec<Row> {
    let mut rows = Vec::new();
    for &r in records {
        joiner.push(r, &mut |row: &Row| rows.push(*row));
    }
    rows
}

#[test]
fn a_row_waits_for_the_direct_record_of_its_frame() {
    let mut j = Joiner::new();
    assert!(push_all(&mut j, &[cpu(1), cpu(2), cpu(3)]).is_empty(), "no direct record yet");
    let rows = push_all(&mut j, &[gpu(GpuLane::Direct, 2)]);
    assert_eq!(rows.iter().map(|r| r.frame).collect::<Vec<_>>(), [1, 2], "frame 1 had no direct work");
    assert!(rows[0].gpu[0].is_none());
    assert_eq!(rows[1].gpu[0].unwrap().span_ns, Some(5_000_000));
    assert_eq!(rows[1].cpu.unwrap().cpu, Some(400));
}

#[test]
fn a_frame_waits_for_all_compute_queues_and_adds_them_up() {
    let slower = Record::Gpu(GpuFrame { lane: GpuLane::Compute, frame: 1, span_ns: Some(5_000_000), busy_ns: 5_000_000, untimed: 0 });
    let faster = Record::Gpu(GpuFrame { lane: GpuLane::Compute, frame: 1, span_ns: Some(4_000_000), busy_ns: 3_000_000, untimed: 0 });
    let mut j = Joiner::new();
    let rows = push_all(&mut j, &[cpu(1), faster, gpu(GpuLane::Direct, 1), slower, cpu(2), gpu(GpuLane::Direct, 2)]);
    assert!(rows.is_empty(), "another compute queue may still report frame 1");
    let rows = push_all(&mut j, &[gpu(GpuLane::Compute, 1 + COMPUTE_SLACK)]);
    assert_eq!(rows.iter().map(|r| r.frame).collect::<Vec<_>>(), [1]);
    let compute = rows[0].gpu[1].expect("compute work in frame 1");
    assert_eq!((compute.span_ns, compute.busy_ns), (Some(5_000_000), 8_000_000));
    let rows = push_all(&mut j, &[gpu(GpuLane::Compute, 2 + COMPUTE_SLACK)]);
    assert_eq!(rows.iter().map(|r| r.frame).collect::<Vec<_>>(), [2]);
    assert!(rows[0].gpu[1].is_none(), "no compute work in frame 2");
}

#[test]
fn a_missing_gpu_record_gives_up_after_the_lag() {
    let mut j = Joiner::new();
    let mut rows = Vec::new();
    for f in 1..=LAG {
        rows.extend(push_all(&mut j, &[cpu(f)]));
    }
    assert!(rows.is_empty());
    let rows = push_all(&mut j, &[cpu(LAG + 1)]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].frame, 1);
    assert!(rows[0].gpu.iter().all(Option::is_none));
}

#[test]
fn late_records_are_counted_and_the_ring_never_grows() {
    let mut j = Joiner::new();
    let mut rows = Vec::new();
    for f in 1..=(SLOTS as u64 + 10) {
        rows.extend(push_all(&mut j, &[cpu(f), gpu(GpuLane::Direct, f)]));
    }
    assert_eq!(rows.len(), SLOTS + 10, "every frame out, in order");
    assert!(rows.windows(2).all(|w| w[1].frame == w[0].frame + 1));
    push_all(&mut j, &[gpu(GpuLane::Direct, 3)]);
    assert_eq!(j.late, 1);
    // A record far ahead pushes the held rows out instead of overwriting them.
    let mut j = Joiner::new();
    push_all(&mut j, &[cpu(1)]);
    let rows = push_all(&mut j, &[cpu(1 + SLOTS as u64)]);
    assert_eq!(rows.iter().map(|r| r.frame).collect::<Vec<_>>(), [1]);
}

#[test]
fn finish_hands_out_what_is_held() {
    let mut j = Joiner::new();
    push_all(&mut j, &[cpu(5), cpu(6)]);
    let mut rows = Vec::new();
    j.finish(&mut |r: &Row| rows.push(*r));
    assert_eq!(rows.iter().map(|r| r.frame).collect::<Vec<_>>(), [5, 6]);
}

#[test]
fn a_row_is_written_in_milliseconds_with_empty_unknowns() {
    let row = Row {
        frame: 7,
        cpu: Some(CpuFrame { frame: 7, at: 3_000_000, wall: Some(8_000_000), cpu: Some(2_500_000), busy: None, present: Some(100_000), pace: None }),
        gpu: [Some(GpuFrame { lane: GpuLane::Direct, frame: 7, span_ns: Some(6_250_000), busy_ns: 6_000_000, untimed: 1 }), None],
    };
    let mut out = Vec::new();
    // 1 ns per tick; origin one millisecond before the present.
    write_row(&mut out, &row, 2_000_000, 1.0, 3).unwrap();
    let line = String::from_utf8(out).unwrap();
    assert_eq!(line, "7\t0.0010\t8.000\t2.500\t\t0.100\t\t6.250\t6.000\t\t\t1\t3\n");
    assert_eq!(line.trim_end().split('\t').count(), HEADER.split('\t').count());
}
