//! The hang report's decode: which stretch each queue was executing, and the
//! title's own marker block. No device: the GPU's writes are given.

use super::*;

const VISIBLE: u32 = 0x7d71_34f2;
const HUD: u32 = 0x944f_a9d9;

fn stretch(seq: u32, flags: u32, marker: u32) -> Stretch {
    Stretch { seq, flags: flags | CLOSED, marker, frame: 7, ..Default::default() }
}

fn cells(written: &[(u32, bool)]) -> Vec<(u32, u32)> {
    let mut cells = vec![(0, 0); STRETCHES];
    for (seq, finished) in written {
        cells[slot_of(*seq)] = (*seq, if *finished { *seq } else { 0 });
    }
    cells
}

#[test]
fn a_finished_frame_executes_nothing() {
    let all = [stretch(1, 0, 5), stretch(2, 0, 6), stretch(3, COMPUTE_QUEUE, 0)];
    let [direct, compute] = decode(&all, &cells(&[(1, true), (2, true), (3, true)]), 3);
    assert!(direct.in_flight.is_empty() && compute.in_flight.is_empty());
    assert_eq!(direct.finished.unwrap().seq, 2);
    assert_eq!(compute.finished.unwrap().seq, 3);
    assert_eq!((direct.waiting, compute.waiting), (0, 0));
}

#[test]
fn a_stop_mid_frame_names_the_started_and_unfinished_stretch_of_each_queue() {
    // Recorded 1..=5; the lists ran in another order: 4 before 2.
    let all = [stretch(1, 0, 5), stretch(2, 0, VISIBLE), stretch(3, COMPUTE_QUEUE, 0), stretch(4, 0, HUD), stretch(5, 0, 9)];
    let [direct, compute] = decode(&all, &cells(&[(1, true), (4, true), (2, false), (3, false)]), 5);
    assert_eq!(direct.in_flight.iter().map(|s| s.seq).collect::<Vec<_>>(), [2]);
    assert_eq!(direct.finished.unwrap().seq, 4);
    assert_eq!(direct.waiting, 1);
    assert_eq!(compute.in_flight.iter().map(|s| s.seq).collect::<Vec<_>>(), [3]);
    assert_eq!(compute.finished, None);
}

#[test]
fn an_empty_block_and_an_empty_ring_name_nothing() {
    let empty = decode(&[Stretch::default(); 4], &cells(&[]), 0);
    assert_eq!(empty, [QueueTrail::default(), QueueTrail::default()]);
    let recorded = decode(&[stretch(1, 0, 5)], &cells(&[]), 1);
    assert_eq!((recorded[0].waiting, recorded[0].in_flight.len()), (1, 0));
    // A list still being recorded is not waiting for the GPU.
    let open = Stretch { flags: 0, ..stretch(1, 0, 5) };
    assert_eq!(decode(&[open], &cells(&[]), 1)[0].waiting, 0);
}

#[test]
fn a_cell_of_an_earlier_lap_does_not_count_and_the_number_may_wrap() {
    let lap = STRETCHES as u32;
    // Slot 3 holds what the GPU wrote for stretch 3; its entry is a lap on.
    let [direct, _] = decode(&[stretch(3 + lap, 0, 5)], &cells(&[(3, true)]), 3 + lap);
    assert_eq!((direct.in_flight.len(), direct.finished, direct.waiting), (0, None, 1));
    // Around the wrap of the number the order stays the recording order.
    let all = [stretch(2, 0, 6), stretch(u32::MAX, 0, 5), stretch(u32::MAX - 1, 0, 4)];
    let [direct, _] = decode(&all, &cells(&[(2, false), (u32::MAX, false), (u32::MAX - 1, true)]), 2);
    assert_eq!(direct.in_flight.iter().map(|s| s.seq).collect::<Vec<_>>(), [u32::MAX, 2]);
    assert_eq!(direct.finished.unwrap().seq, u32::MAX - 1);
}

#[test]
fn the_lines_name_the_pass_the_programs_and_the_queue() {
    let mut hung = stretch(2, 0, VISIBLE);
    (hung.first, hung.last, hung.work) = (Programs { front: 0xab, pixel: 0xcd }, Programs::compute(0xef), 41);
    let queues = decode(&[stretch(1, PRESENT, 0), hung], &cells(&[(1, true), (2, false)]), 2);
    let lines = lines(&queues);
    assert_eq!(
        lines[0],
        "queue=direct executing 1/1: pass=\"dl_gbuf_visible\"(0x7d7134f2) \
         programs=front:00000000000000ab+ps:00000000000000cd..cs:00000000000000ef work=41 frame=7 list=0x0 seq=2"
    );
    assert!(lines[1].starts_with("queue=direct executing=1 not-reached=0 last-finished: pass=enginehook-present"), "{}", lines[1]);
    assert!(lines[2].starts_with("queue=compute executing=0 not-reached=0 last-finished: none (idle"), "{}", lines[2]);
}

#[test]
fn the_block_takes_only_its_own_shape() {
    let good = TrailBlock { cpu: 0x1000, gpu_va: 0x2000, bytes: TRAIL_BYTES };
    assert_eq!(check_block(&good), Ok(()));
    for bad in [TrailBlock { cpu: 0, ..good }, TrailBlock { gpu_va: 0, ..good }, TrailBlock { bytes: 216, ..good }] {
        assert_eq!(check_block(&bad), Err(TRAIL_SHAPE));
    }
}

#[test]
fn the_names_hash_to_the_titles_marker_values() {
    // Values read at the title's marker sites.
    for (value, name) in [
        (0x29a5_ee15, "beginrender"),
        (VISIBLE, "dl_gbuf_visible"),
        (HUD, "hud"),
        (0xebb4_df24, "direct lighting"),
        (0xc544_7aac, "finalcomposite"),
        (0xb72c_0ff9, "temporalaa"),
        (0x5efa_f509, "fsr"),
        (0x2f36_33ca, "dl_drawscene_water"),
    ] {
        assert_eq!(names::name(value), Some(name), "{value:#x}");
    }
    assert_eq!(names::name(0x0f16_e0fc), None);
}

fn block(slots: [(u32, u32); 3]) -> [u32; WORDS] {
    let mut words = [0; WORDS];
    for (slot, (frame, pass)) in slots.into_iter().enumerate() {
        words[slot * CELLS] = frame;
        words[slot * CELLS + 1] = pass;
    }
    words
}

#[test]
fn the_title_block_names_the_frame_the_gpu_stopped_in() {
    // Slot 1 holds the newest frame, slot 0 is zeroed for the next one.
    let frames = title_frames(&block([(0, 0), (101, VISIBLE), (100, HUD)]));
    assert_eq!(frames.map(|f| (f.frame, f.passed)), [(0, false), (100, true), (101, false)]);
    assert_eq!(
        title_line(&frames),
        "title markers (direct queue): frame 100 done, last pass begun=\"hud\"(0x944fa9d9); \
         frame 101 stopped here, last pass begun=\"dl_gbuf_visible\"(0x7d7134f2);"
    );
    // The frame began and no pass of it began.
    assert!(title_line(&title_frames(&block([(102, 0), (101, HUD), (100, HUD)]))).ends_with("frame 102 stopped here, last pass begun=none;"));
}

#[test]
fn the_title_block_keeps_its_order_across_a_wrap_and_when_empty() {
    let frames = title_frames(&block([(1, 0), (u32::MAX, HUD), (u32::MAX - 1, HUD)]));
    assert_eq!(frames.map(|f| f.frame), [u32::MAX - 1, u32::MAX, 1]);
    assert_eq!(title_line(&title_frames(&[0; WORDS])), "title markers (direct queue): no frame begun");
}
