use super::*;

#[test]
fn audio_timer_only_handles_short_sound_waits_and_can_fall_back() {
    std::thread::spawn(|| {
        assert!(!wait_for_sound(1));
        SOUND_THREAD.set(true);
        for ms in [0, 6, 100, u32::MAX] {
            assert!(!wait_for_sound(ms));
        }
        assert!(!wait_with_timer(2, false, |_| panic!("timer disabled")));
        assert!(!wait_with_timer(1, true, |_| false));
        assert!(wait_with_timer(5, true, |duration| duration
            == std::time::Duration::from_millis(5)));
    })
    .join()
    .unwrap();
}

fn truncated_packet() -> (*mut u8, u32) {
    let (input, address) = heap_alloc(xma::PACKET_BYTES, xma::PACKET_BYTES).unwrap();
    let data = heap_bytes(address, xma::PACKET_BYTES).unwrap();
    data[..4].copy_from_slice(&(1u32 << 26).to_be_bytes());
    data[4..6].copy_from_slice(&(16u16 << 1).to_be_bytes());
    (input, address)
}

#[test]
fn worker_restarts_after_context_release_and_refills_on_read() {
    use std::time::Duration;

    // The only test using the global context array and real worker.
    // A one-block ring must become full again for every read, even
    // across a packet loop. Exercise the last partial command word.
    let (input, address) = truncated_packet();
    let (output, ring) = heap_alloc(2 * BLOCK_BYTES, 256).unwrap();
    for _ in 0..2 {
        let mut arrays = ShapeContexts {
            counts: [0, 0, 0, 0, 65, 0],
            arrays: [std::ptr::null_mut(); 6],
            apu: [0; 6],
        };
        assert_eq!(AcpHalAllocateShapeContexts(&mut arrays), S_OK);
        let indices = [31, 64];
        for (i, index) in indices.into_iter().enumerate() {
            let context = xma().context(index).unwrap();
            context.set(0, 1 | (255 << 12) | (1 << 20) | (1 << 22));
            context.set(1, (1 << 31) | (3 << 27));
            context.set(3, 32);
            context.set(4, 32);
            context.set(5, address);
            context.set(7, ring + i as u32 * BLOCK_BYTES as u32);
        }
        let mask = |i: usize| [1u32 << 31, 0, u32::MAX].get(i).copied();
        assert!(xma_command(ENABLE_XMAS, mask));
        let deadline = Instant::now() + Duration::from_secs(3);
        for n in 1..=32 {
            for index in indices {
                let context = xma().context(index).unwrap();
                while context.field(1, 31, 1) != 0 {
                    assert!(
                        Instant::now() < deadline,
                        "voice {index} stalled at block {n}"
                    );
                    std::thread::sleep(Duration::from_millis(1));
                }
                let xma = xma();
                let voice = lock(&xma.slots[index as usize].voice);
                assert_eq!(
                    voice.as_ref().unwrap().trace.produced,
                    n * SAMPLES_PER_BLOCK
                );
            }
            for index in indices {
                assert!(xma_command(ADVANCE_XMA_READ, |i| [index, 1]
                    .get(i)
                    .copied()));
            }
        }
        assert!(xma_command(DISABLE_XMAS, mask));
        assert_eq!(AcpHalReleaseShapeContexts(), S_OK);
    }
    heap_free(input);
    heap_free(output);
}

#[test]
fn only_live_successful_pacers_use_slots() {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let _first = PacerSlot::acquire(&COUNT).unwrap();
    let _second = PacerSlot::acquire(&COUNT).unwrap();
    std::thread::spawn(|| {
        assert!(!try_pacer(&COUNT, || false));
        assert_eq!(COUNT.load(Ordering::Relaxed), 2);
        assert!(try_pacer(&COUNT, || true));
        assert!(PacerSlot::acquire(&COUNT).is_none());
        assert!(!try_pacer(&COUNT, || panic!("registered twice")));
        sound_thread_seen();
    })
    .join()
    .unwrap();
    assert_eq!(COUNT.load(Ordering::Relaxed), 2);
    assert!(PacerSlot::acquire(&COUNT).is_some());
}

#[test]
fn drained_and_new_voices_join_the_next_round_during_sustained_reads() {
    // Exercise both ends of a ready word and a partial final word.
    let mut words = vec![[0u32; 16]; 65];
    let xma = Xma::new(words.as_mut_ptr() as usize, words.len());
    let mut scratch = xma::Frame::default();
    let (ptr, apu) = heap_alloc(9 * BLOCK_BYTES, 256).unwrap();
    let start = |index: u32, base: u32, size: u32| {
        let context = xma.context(index).unwrap();
        context.set(7, apu + base * BLOCK_BYTES as u32);
        context.set_field(0, 22, 5, size);
        context.set_field(1, 31, 1, 1);
        assert!(xma.enable(index));
        let mut slot = lock(&xma.slots[index as usize].voice);
        let voice = slot.as_mut().unwrap();
        for i in 0..100 {
            voice.pcm.extend(std::iter::repeat_n(
                index as i16 * 100 + i,
                SAMPLES_PER_BLOCK,
            ));
        }
        context
    };
    let sample = |block: usize| {
        // SAFETY: first sample of an allocated block, between rounds.
        unsafe { ptr.add(block * BLOCK_BYTES).cast::<i16>().read() }
    };
    let a = start(0, 0, 3);
    let b = start(63, 3, 1);
    assert_eq!(xma.round(&mut scratch, false), (2, true));
    assert_eq!((a.field(0, 27, 5), b.field(1, 31, 1)), (1, 0));
    assert_eq!(sample(3), 6300);
    let c = start(64, 4, 5);
    for i in 1..100 {
        xma.advance_read(0, 1);
        if i % 2 == 1 {
            assert!(xma.advance_read(63, 1));
        }
        assert_eq!(xma.round(&mut scratch, false), (3, true));
        assert_eq!(sample(i % 3), i as i16);
        assert_eq!(sample(3), 6300 + i.div_ceil(2) as i16);
        assert_eq!(sample(4 + (i - 1).min(4)), 6400 + (i - 1).min(4) as i16);
    }
    assert_eq!(c.field(1, 31, 1), 0);
    // A queued request must not resurrect a disabled voice.
    assert!(xma.advance_read(64, 5));
    xma.disable(64);
    xma.disable(0);
    assert_eq!(xma.round(&mut scratch, false), (1, false));
    assert_eq!(sample(4), 6400);
    // A title-side flag change without a command is seen on the sweep.
    b.set_field(1, 31, 1, 1);
    assert_eq!(xma.round(&mut scratch, true), (1, false));
    assert_eq!(sample(3), 6351);
    xma.disable(63);
    assert_eq!(xma.round(&mut scratch, true), (0, false));
    heap_free(ptr);
}

#[test]
fn skipping_a_whole_loop_end_reuses_the_frame_for_the_next_iteration() {
    let mut words = [0u32; 16];
    let xma = Xma::new(words.as_mut_ptr() as usize, 1);
    let context = xma.context(0).unwrap();
    let mut scratch = xma::Frame::default();
    let (input, address) = truncated_packet();
    let (output, ring) = heap_alloc(5 * BLOCK_BYTES, 256).unwrap();
    // First play ends after one subframe, all skipped. On the second
    // play skip two subframes, leaving two blocks plus two of overlap.
    context.set(0, 1 | (1 << 12) | (1 << 20) | (5 << 22));
    context.set(1, (1 << 31) | (3 << 27) | (1 << 24) | (2 << 17));
    context.set(3, 32);
    context.set(4, 32);
    context.set(5, address);
    context.set(7, ring);
    assert!(xma.enable(0));
    for _ in 0..4 {
        assert_eq!(xma.round(&mut scratch, false), (1, true));
    }
    assert_eq!(xma.round(&mut scratch, false), (1, false));
    assert_eq!(context.field(0, 12, 8), 0);
    assert_eq!(context.field(0, 27, 5), 4);
    assert_eq!(lock(&xma.slots[0].voice).as_ref().unwrap().trace.frames, 2);
    xma.disable(0);
    heap_free(input);
    heap_free(output);
}

#[test]
fn truncated_frame_keeps_stereo_duration_and_flushes_once() {
    let mut words = [0u32; 16];
    let xma = Xma::new(words.as_mut_ptr() as usize, 1);
    let context = xma.context(0).unwrap();
    let mut scratch = xma::Frame::default();
    let (input, address) = truncated_packet();
    let (output, ring) = heap_alloc(13 * BLOCK_BYTES, 256).unwrap();
    // One deliberately truncated frame. The error path must emit
    // exactly one frame of silence, followed by the half-frame tail.
    heap_bytes(ring, 13 * BLOCK_BYTES).unwrap().fill(0xaa);
    context.set(0, 1 | (1 << 20) | (13 << 22));
    context.set(1, (1 << 31) | (1 << 29) | (3 << 27));
    context.set(5, address);
    context.set(7, ring);
    assert!(xma.enable(0));
    for _ in 0..12 {
        assert_eq!(xma.round(&mut scratch, false), (1, true));
    }
    assert_eq!(xma.round(&mut scratch, false), (1, false));
    assert_eq!(xma.round(&mut scratch, true), (1, false));
    assert_eq!(context.field(0, 27, 5), 12);
    assert_eq!(context.field(2, 26, 6), 32 | INPUT_INVALID);
    let out = heap_bytes(ring, 13 * BLOCK_BYTES).unwrap();
    assert!(out[..12 * BLOCK_BYTES].iter().all(|&b| b == 0));
    assert!(out[12 * BLOCK_BYTES..].iter().all(|&b| b == 0xaa));
    xma.disable(0);
    heap_free(input);
    heap_free(output);
}
