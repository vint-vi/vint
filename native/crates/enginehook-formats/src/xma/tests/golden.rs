//! Old against new: the same frames through the original `f64` transform
//! (`Kernel::Reference`) and through the `f32` kernels.
//!
//! Documented tolerance: the 16-bit samples differ by at most one step (a
//! rounding flip, or a tie now going to even instead of away from zero).
//! The portable and AVX2 builds are compared for equality, not tolerance.

use super::imdct::{Kernel, rising_sine};
use super::packet::Cursor;
use super::*;

const TOLERANCE: i32 = 1;

fn kernels() -> Vec<Kernel> {
    let mut all = vec![Kernel::Portable];
    if Kernel::detect() != Kernel::Portable {
        all.push(Kernel::detect());
    }
    all
}

/// Decodes `frames` with one kernel; the error of each frame is kept.
fn run(kernel: Kernel, channels: usize, rate: u32, frames: &[(Vec<u8>, usize)]) -> (Vec<i16>, Vec<Result<(), Error>>) {
    let mut decoder = Decoder::with_kernel(channels, rate, kernel);
    let mut pcm = Vec::new();
    let results = frames.iter().map(|(data, bits)| decoder.decode(data, *bits, &mut pcm)).collect();
    decoder.flush(&mut pcm);
    (pcm, results)
}

fn assert_close(old: &[i16], new: &[i16], what: &str) -> i32 {
    assert_eq!(old.len(), new.len(), "{what}");
    let worst = old.iter().zip(new).map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs()).max().unwrap_or(0);
    assert!(worst <= TOLERANCE, "{what}: worst difference {worst}");
    worst
}

#[test]
fn a_stereo_frame_matches_the_f64_decoder() {
    let (_, frame, bits) = stereo_frame();
    let frames = vec![(frame, bits); 4];
    let (old, old_results) = run(Kernel::Reference, 2, 48_000, &frames);
    assert!(old_results.iter().all(Result::is_ok));
    assert!(old.iter().any(|&s| s.abs() > 1000), "the frame carries signal");
    let mut reference_kernel = None;
    for kernel in kernels() {
        let (new, results) = run(kernel, 2, 48_000, &frames);
        assert_eq!(results, old_results);
        assert_close(&old, &new, &format!("{kernel:?}"));
        match &reference_kernel {
            None => reference_kernel = Some(new),
            Some(first) => assert_eq!(first, &new, "kernels differ"),
        }
    }
}

#[test]
fn noise_streams_match_the_f64_decoder() {
    let mut noise = Noise(0x2545_f491_4f6c_dd1d);
    let (mut decoded, mut worst) = (0, 0);
    for round in 0..40 {
        let density = [0, 1, 2, 1][round % 4];
        let (data, _) = noise_stream(&mut noise, 1 + round % 4, density);
        let mut frames = Vec::new();
        let mut at = packet(&data, 0).map(|p| HEADER_BITS + p.first_frame_bit as usize);
        while let Some(frame) = at.and_then(|bit| read_frame(&data, bit)) {
            at = frame.next;
            frames.push((frame.data, frame.bits));
        }
        for channels in [1, 2] {
            let (old, old_results) = run(Kernel::Reference, channels, 48_000, &frames);
            decoded += old_results.iter().filter(|r| r.is_ok()).count();
            let mut first: Option<Vec<i16>> = None;
            for kernel in kernels() {
                let (new, results) = run(kernel, channels, 48_000, &frames);
                assert_eq!(results, old_results, "round {round}");
                worst = worst.max(assert_close(&old, &new, &format!("round {round}, {kernel:?}")));
                match &first {
                    None => first = Some(new),
                    Some(f) => assert_eq!(f, &new, "round {round}: kernels differ"),
                }
            }
        }
    }
    println!("noise golden: {decoded} frames decoded without error, worst difference {worst}");
}

#[test]
fn the_cursor_reads_the_same_bits_the_slow_way() {
    let mut noise = Noise(0x9e37_79b9_7f4a_7c15);
    let data = noise.bytes(3 * PACKET_BYTES, 0);
    let slow = |pos: usize, n: u32| {
        let mut c = Cursor { data: &data, pos };
        (0..n).try_fold(0, |v, _| Some(v << 1 | c.bit()?)).map(|v| (v, c.pos))
    };
    let mut starts: Vec<usize> = (0..64).map(|_| noise.below(3 * PACKET_BITS)).collect();
    starts.extend([0, 1, 31, 32, PACKET_BITS - 25, PACKET_BITS - 1, PACKET_BITS, 3 * PACKET_BITS - 8]);
    for start in starts {
        for n in 0..=30 {
            let mut c = Cursor { data: &data, pos: start };
            assert_eq!(c.bits(n).map(|v| (v, c.pos)), slow(start, n), "start {start}, n {n}");
        }
    }
}

/// `cargo test --release -p enginehook-formats xma_old_vs_new -- --ignored --nocapture`
#[test]
#[ignore = "benchmark"]
fn xma_old_vs_new() {
    let (_, frame, bits) = stereo_frame();
    let rounds = 20_000;
    let measure = |kernel: Kernel| {
        let mut decoder = Decoder::with_kernel(2, 48_000, kernel);
        let mut pcm = Vec::with_capacity(FRAME_SAMPLES * 2);
        let mut best = f64::MAX;
        for _ in 0..5 {
            let started = std::time::Instant::now();
            for _ in 0..rounds {
                pcm.clear();
                let _ = decoder.decode(std::hint::black_box(&frame), bits, &mut pcm);
                std::hint::black_box(&pcm);
            }
            best = best.min(started.elapsed().as_secs_f64() / rounds as f64);
        }
        1.0 / best
    };
    let old = measure(Kernel::Reference);
    let portable = measure(Kernel::Portable);
    let best = measure(Kernel::detect());
    println!(
        "xma stereo decode: old (f64) {old:.0} frames/s | f32 portable {portable:.0} frames/s ({:.2}x) | {:?} {best:.0} frames/s ({:.2}x)",
        portable / old,
        Kernel::detect(),
        best / old
    );
}

/// Cost of each synthesis stage of one 512-sample block per kernel.
#[test]
#[ignore = "benchmark"]
fn xma_stage_costs() {
    let signal: Vec<f32> = (0..FRAME_SAMPLES * 2).map(|i| (i as f32 * 0.01).sin()).collect();
    let (mut block, mut pcm) = (signal[..FRAME_SAMPLES].to_vec(), vec![0i16; FRAME_SAMPLES * 2]);
    let taper = rising_sine(FRAME_SAMPLES);
    let rounds = 200_000;
    for kernel in [Kernel::Reference, Kernel::Portable, Kernel::detect()] {
        let time = |f: &mut dyn FnMut()| {
            let started = std::time::Instant::now();
            for _ in 0..rounds {
                f();
            }
            started.elapsed().as_secs_f64() * 1e9 / rounds as f64
        };
        let overlap = time(&mut || kernel.overlap(std::hint::black_box(&mut block), &taper));
        let stereo = time(&mut || kernel.pcm_stereo(&signal[..512], &signal[512..], std::hint::black_box(&mut pcm)));
        println!("{kernel:?}: overlap 512 {overlap:.0} ns, pcm stereo 512 {stereo:.0} ns");
    }
}
