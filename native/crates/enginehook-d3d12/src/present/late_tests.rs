use super::*;

const ROOM: Room = Room { vram: 5 << 30, budget: 7 << 30, commit_left: 9 << 30 };

fn push(ring: &Ring, count: usize, us: u64, marks: u64) {
    for _ in 0..count {
        ring.push(us, marks, &Known::default());
    }
}

#[test]
fn a_minute_without_late_frames_says_nothing() {
    for us in [33_333, 16_667, 8_333, 2_000] {
        let (ring, mut reader) = (Ring::new(), Reader::new());
        push(&ring, 1_000, us, PLAY);
        push(&ring, 1, us * 14 / 10, PLAY);
        reader.take(&ring, (3, 40), 1_000, ROOM);
        assert_eq!(reader.line(60_000, 60_000), None, "{us}");
        assert_eq!((reader.run.frames, reader.run.compiles), (1_000, 3), "the first frame spans the load");
    }
}

#[test]
fn a_late_frame_is_told_with_what_held_and_the_next_minute_is_quiet() {
    let (ring, mut reader) = (Ring::new(), Reader::new());
    push(&ring, 100, 16_000, PLAY);
    // 24 ms over the usual, 20 of them blocked on the GPU.
    ring.push(40_000, PLAY | GPU | (20_000 / WAIT_UNIT_US) << WAIT_SHIFT, &Known::default());
    push(&ring, 100, 16_000, PLAY | GPU);
    // The GPU was on the frame before, yet the frame waited 3 ms for it.
    ring.push(120_000, PLAY | GPU | COMPILE | VRAM | (3_008 / WAIT_UNIT_US) << WAIT_SHIFT, &Known::default());
    reader.take(&ring, (2, 1_760), 46_000, Room { vram: 8 << 30, ..ROOM });
    reader.take(&ring, (2, 0), 47_000, ROOM);
    assert_eq!(
        reader.line(60_000, 60_000).unwrap(),
        "frames, last 60 s: 201 in play, mean 16.6 ms, the GPU the limit in 50 %; 2 late (over 1.5 times the usual, 128 ms over it \
         together), worst 120 ms with 3 ms of waiting for the GPU, 14 s before this line; \
         of the late ones 1 waited for the GPU, 1 over the VRAM budget, 1 while compiling; driver compiles 2, longest 1760 ms; \
         at the tightest VRAM 8.0 of 7.0 GiB, commit left 9.0 GiB"
    );
    push(&ring, 100, 16_000, PLAY);
    reader.take(&ring, (2, 0), 61_000, ROOM);
    assert_eq!(reader.line(120_000, 60_000), None);
    assert_eq!((reader.run.frames, reader.run.late, reader.run.compiles), (301, 2, 2), "the run keeps both minutes");
}

#[test]
fn loads_and_the_frames_around_them_are_left_out() {
    let (ring, mut reader) = (Ring::new(), Reader::new());
    push(&ring, 50, 16_000, PLAY);
    push(&ring, 50, 33_000, 0);
    ring.push(4_000_000, PLAY, &Known::default());
    push(&ring, 9, 16_000, PLAY);
    // Too few since the load to say what is usual.
    ring.push(60_000, PLAY, &Known::default());
    reader.take(&ring, (0, 0), 1_000, ROOM);
    assert_eq!((reader.run.frames, reader.run.late), (49 + 10, 0));
    // A second of loading: its compiles are not the play's.
    push(&ring, 30, 33_000, 0);
    reader.take(&ring, (500, 900), 2_000, ROOM);
    assert_eq!((reader.run.compiles, reader.run.longest_ms), (0, 0));
}

#[test]
fn short_frames_are_not_late_and_lapped_ones_are_not_read() {
    let (ring, mut reader) = (Ring::new(), Reader::new());
    push(&ring, 100, 2_000, PLAY);
    ring.push(9_000, PLAY, &Known::default());
    ring.push(11_000, PLAY, &Known::default());
    reader.take(&ring, (0, 0), 1_000, ROOM);
    assert_eq!(reader.run.late, 1);
    push(&ring, RING * 2, 2_000, PLAY);
    reader.take(&ring, (0, 0), 2_000, ROOM);
    assert_eq!(reader.run.frames, 101 + RING as u64 / 2);
}

#[test]
fn the_memory_is_the_tightest_of_the_interval() {
    let mut tally = Tally::default();
    tally.second(0, 0, ROOM);
    tally.second(0, 0, Room { vram: 6 << 30, budget: 6 << 30, commit_left: 12 << 30 });
    tally.second(0, 0, Room { vram: 1 << 30, commit_left: 2 << 30, ..ROOM });
    assert_eq!(tally.room, Some(Room { vram: 6 << 30, budget: 6 << 30, commit_left: 2 << 30 }));
    assert!(tally.text("whole run", 0).contains("the GPU the limit in 0 %; 0 late; driver compiles 0; at the tightest VRAM 6.0 of 6.0 GiB, commit left 2.0 GiB"));
}

#[test]
fn a_cursor_hands_out_each_frame_once_and_counts_the_lost() {
    let ring = Ring::new();
    ring.push(7, GPU, &Known::default());
    let mut cursor = Cursor::on(&ring);
    let known = Known { input_to_present_us: 12_000, held_us: 3_000, call_us: 90, shown: Some(record::Shown { present: 5, shown: 4, refresh: 77 }) };
    ring.push(8_000, PLAY | GPU | 5 << WAIT_SHIFT, &known);
    ring.push(9_000, COMPILE | VRAM, &Known::default());
    let mut seen = Vec::new();
    assert_eq!(cursor.take_from(&ring, |frame| seen.push(frame)), 0);
    let first = PresentedFrame { us: 8_000, gpu_behind: true, gpu_wait_us: 320, in_play: true, known, ..PresentedFrame::default() };
    let second = PresentedFrame { us: 9_000, over_budget: true, compiling: true, ..PresentedFrame::default() };
    assert_eq!(seen, [first, second], "not the one before the cursor was made");
    seen.clear();
    assert_eq!(cursor.take_from(&ring, |frame| seen.push(frame)), 0);
    assert!(seen.is_empty());
    for _ in 0..RING {
        ring.push(1, 0, &Known::default());
    }
    assert_eq!(cursor.take_from(&ring, |frame| seen.push(frame)), RING as u64 / 2);
    assert_eq!(seen.len(), RING / 2);
}

#[test]
fn a_late_frame_waited_for_the_gpu_only_with_half_its_time_over() {
    let mut tally = Tally::default();
    let waited = |us: u64| PLAY | us.div_ceil(WAIT_UNIT_US) << WAIT_SHIFT;
    tally.frame(40_000, waited(12_000), Some(24_000), 0);
    tally.frame(40_000, waited(11_000), Some(24_000), 0);
    tally.frame(40_000, waited(40_000), None, 0);
    assert_eq!((tally.late, tally.gpu, tally.over_us), (2, 1, 48_000));
    // More than the field holds stays the most, never wraps into the marks.
    assert_eq!(wait_us(PLAY | u64::MAX.div_ceil(WAIT_UNIT_US).min(WAIT_MOST) << WAIT_SHIFT), WAIT_MOST * WAIT_UNIT_US);
}
