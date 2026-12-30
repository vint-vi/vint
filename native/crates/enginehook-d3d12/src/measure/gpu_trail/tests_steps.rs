use super::*;

fn step(seq: u32, stretch: u32, program: u64, work: Work, cells: (u32, u32)) -> Step {
    Step { seq, stretch, program, work, cells, record: (cells.0 == seq).then_some([7, 1, 1]) }
}

#[test]
fn the_line_names_the_step_the_gpu_is_in() {
    let stuck = Stretch { seq: 7, ..Default::default() };
    // Ring order is not recording order: the numbers wrapped.
    let steps = [
        step(1, 7, 0xc, Work::Dispatch([4, 5, 1]), (0, 0)),
        step(2, 7, 0xe, Work::Indirect(0x40), (0, 0)),
        step(3, 8, 0xd, Work::Dispatch([1, 1, 1]), (3, 0)),
        step(u32::MAX - 1, 7, 0xa, Work::Dispatch([1, 1, 1]), (u32::MAX - 1, u32::MAX - 1)),
        step(u32::MAX, 7, 0xb, Work::Indirect(0x1020), (u32::MAX, 9)),
    ];
    assert_eq!(
        line(&stuck, &steps, 3).unwrap(),
        "steps of compute seq=7 (4): 1:done cs:000000000000000a 1x1x1; \
         2:RUNNING cs:000000000000000b indirect@0x1020=7x1x1; 3:not-reached cs:000000000000000c 4x5x1; \
         4:not-reached cs:000000000000000e indirect@0x40=record-not-copied;"
    );
    assert_eq!(line(&Stretch { seq: 9, ..Default::default() }, &steps, 3), None);
}

#[test]
fn a_long_stretch_starts_shortly_before_its_first_unfinished_step() {
    let stuck = Stretch { seq: 7, ..Default::default() };
    let steps: Vec<Step> = (1..=200)
        .map(|n| step(n, 7, u64::from(n), Work::Dispatch([1, 1, 1]), if n < 50 { (n, n) } else { (0, 0) }))
        .collect();
    let line = line(&stuck, &steps, 200).unwrap();
    assert!(line.starts_with("steps of compute seq=7 (200): 45 done; 46:done "), "{line}");
    assert!(line.contains(" 50:not-reached cs:0000000000000032 "), "{line}");
    assert!(line.ends_with(" and 27 more"), "{line}");
}

#[test]
fn a_wrong_block_is_refused() {
    let block = TrailBlock { cpu: 1, gpu_va: 1, bytes: STEP_BYTES };
    for bad in [TrailBlock { cpu: 0, ..block }, TrailBlock { gpu_va: 0, ..block }, TrailBlock { bytes: 8, ..block }] {
        assert_eq!(register(bad), Err(TRAIL_SHAPE));
    }
    assert_eq!(report(&[Stretch::default()]), ["no steps of compute: the step buffer was never registered"]);
    assert!(begin(0, Programs::default(), Work::Indirect(0)).is_none(), "outside a stretch");
}
