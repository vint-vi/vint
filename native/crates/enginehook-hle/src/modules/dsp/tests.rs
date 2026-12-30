//! The DSP as the title drives it: blocks submitted, completion polled on
//! the status block.

use std::time::{Duration, Instant};

use super::*;

/// Waits (bounded) until the stream's status says `ticket` completed.
fn wait(status: *const Status, ticket: u32) {
    let status = unsafe { &*status };
    let deadline = Instant::now() + Duration::from_secs(10);
    while status.completed.load(Ordering::Acquire) != ticket {
        assert!(Instant::now() < deadline, "block {ticket} never completed");
        std::thread::yield_now();
    }
}


#[test]
fn convolution_stream_as_the_title_drives_it() {
    let mut base = vec![0u8; 0x10_0000];
    let mut dsp = std::ptr::null_mut();
    assert_eq!(
        XDspConnectWithMaximumStreamLimit(
            base.as_mut_ptr().cast(),
            0x10_0000,
            24,
            0x80,
            1,
            &mut dsp
        ),
        S_OK
    );
    let ir = vec![0f32; 0x800];
    let desc = StreamDesc {
        kind: CONVOLUTION,
        options: 2,
        frames: 0x400,
        channels: 2,
        ir_floats: 0x800,
        ir: ir.as_ptr(),
    };
    let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
    assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
    let mut output = vec![1f32; 0x800];
    let input = vec![0.5f32; 0x800];
    let command = Command {
        gains: [1.0, 1.0],
        input: input.as_ptr(),
        output: output.as_mut_ptr(),
        reserved: 0,
    };
    let mut ticket = 0;
    assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
    wait(status, ticket);
    let (completed, result) = unsafe {
        (
            (*status).completed.load(Ordering::Acquire),
            (*status).result.load(Ordering::Acquire),
        )
    };
    assert_eq!((completed, result), (ticket, S_OK));
    assert!(output.iter().all(|&s| s == 0.0));
    assert_eq!(XDspDeactivate(stream), S_OK);

    let bad = StreamDesc {
        channels: 1,
        ..desc
    };
    assert_eq!(
        XDspActivate(dsp, &bad, &mut status, &mut stream),
        E_INVALIDARG
    );
    let transform = StreamDesc {
        kind: 2,
        options: 0,
        channels: 1,
        ir_floats: 0,
        ir: std::ptr::null(),
        ..desc
    };
    assert_eq!(
        XDspActivate(dsp, &transform, &mut status, &mut stream),
        S_OK
    );
    assert_eq!(XDspDeactivate(stream), S_OK);
    assert_eq!(XDspDisconnect(dsp), S_OK);
}

#[test]
fn a_mono_convolution_is_computed() {
    let mut base = vec![0u8; 0x10_0000];
    let mut dsp = std::ptr::null_mut();
    assert_eq!(XDspConnectWithMaximumStreamLimit(base.as_mut_ptr().cast(), 0x10_0000, 24, 0x80, 1, &mut dsp), S_OK);
    let ir = convolve::layout(&[0.0, 0.0, 0.5], 0x400);
    let desc = StreamDesc {
        kind: CONVOLUTION,
        options: 0,
        frames: 0x400,
        channels: 1,
        ir_floats: ir.len() as u32,
        ir: ir.as_ptr(),
    };
    let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
    assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
    let input: Vec<f32> = (0..0x400).map(|i| (i % 7) as f32 / 7.0).collect();
    let mut output = vec![0f32; 0x400];
    let command = Command { gains: [1.0, 1.0], input: input.as_ptr(), output: output.as_mut_ptr(), reserved: 0 };
    let mut ticket = 0;
    assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
    wait(status, ticket);
    for n in 2..0x400 {
        let want = input[n - 2] * 0.5 * GAIN;
        assert!((output[n] - want).abs() < 1e-4, "sample {n}: {} vs {want}", output[n]);
    }
    let command = Command { gains: [1.0, 0.0], ..command };
    assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
    wait(status, ticket);
    for n in 0..0x400 {
        let earlier = if n < 2 { input[0x400 - 2 + n] } else { input[n - 2] };
        let want = earlier * 0.5 * GAIN * (1.0 - n as f32 / 0x400 as f32);
        assert!((output[n] - want).abs() < 1e-3, "sample {n}: {} vs {want}", output[n]);
    }
    assert_eq!(XDspDeactivate(stream), S_OK);
    assert_eq!(XDspDisconnect(dsp), S_OK);
}

#[test]
fn concurrent_submit_commands_issue_unique_monotonic_tickets() {
    use std::sync::Barrier;

    const THREADS: usize = 8;
    const ITERS: usize = 4_000;
    const TOTAL: u32 = (THREADS * ITERS) as u32;

    let mut base = vec![0u8; 0x10_0000];
    let mut dsp = std::ptr::null_mut();
    assert_eq!(
        XDspConnectWithMaximumStreamLimit(
            base.as_mut_ptr().cast(),
            0x10_0000,
            24,
            4,
            2,
            &mut dsp
        ),
        S_OK
    );
    let desc = StreamDesc {
        kind: 2,
        options: 0,
        frames: 0x200,
        channels: 1,
        ir_floats: 0,
        ir: std::ptr::null(),
    };
    let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
    assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);

    let stream_addr = stream as usize;
    let start = Barrier::new(THREADS);
    let mut all_tickets = Vec::with_capacity(TOTAL as usize);
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(THREADS);
        for _ in 0..THREADS {
            let start = &start;
            handles.push(scope.spawn(move || {
                let command = Command {
                    gains: [1.0, 1.0],
                    input: std::ptr::null(),
                    output: std::ptr::null_mut(),
                    reserved: 0,
                };
                let mut tickets = Vec::with_capacity(ITERS);
                start.wait();
                for _ in 0..ITERS {
                    let mut ticket = 0;
                    let hr =
                        XDspSubmitCommand(stream_addr as *mut Stream, &command, &mut ticket);
                    assert_eq!(hr, S_OK);
                    tickets.push(ticket);
                }
                tickets
            }));
        }
        for h in handles {
            all_tickets.extend(h.join().unwrap());
        }
    });

    let status = unsafe { &*status };
    assert_eq!(status.submitted.load(Ordering::Acquire), TOTAL);
    assert_eq!(status.completed.load(Ordering::Acquire), TOTAL);
    assert_eq!(status.result.load(Ordering::Acquire), S_OK);

    all_tickets.sort_unstable();
    let expected: Vec<u32> = (1..=TOTAL).collect();
    assert_eq!(all_tickets, expected);

    assert_eq!(XDspDeactivate(stream), S_OK);
    assert_eq!(XDspDisconnect(dsp), S_OK);
}

#[test]
fn status_poller_observes_monotonic_completion_and_zeroed_output() {
    use std::sync::Barrier;
    use std::sync::atomic::AtomicUsize;

    const SUBMITTERS: usize = 4;
    const ITERS: usize = 2_000;
    const TOTAL: u32 = (SUBMITTERS * ITERS) as u32;
    const FRAMES: usize = 0x200;

    let mut base = vec![0u8; 0x10_0000];
    let mut dsp = std::ptr::null_mut();
    assert_eq!(
        XDspConnectWithMaximumStreamLimit(
            base.as_mut_ptr().cast(),
            0x10_0000,
            24,
            4,
            2,
            &mut dsp
        ),
        S_OK
    );
    let desc = StreamDesc {
        kind: 2,
        options: 0,
        frames: FRAMES as u32,
        channels: 1,
        ir_floats: 0,
        ir: std::ptr::null(),
    };

    let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
    assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
    let stream_addr = stream as usize;
    let status_addr = status as usize;
    let start = Barrier::new(SUBMITTERS + 1);
    let finished = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let start_ref = &start;
        let finished_ref = &finished;
        let poller = scope.spawn(move || {
            let status = unsafe { &*(status_addr as *const Status) };
            let mut prev = 0u32;
            start_ref.wait();
            loop {
                let c = status.completed.load(Ordering::Acquire);
                let r = status.result.load(Ordering::Relaxed);
                let s = status.submitted.load(Ordering::Acquire);
                assert!(c >= prev, "completed regressed from {prev} to {c}");
                assert!(s >= c, "completed {c} exceeded submitted {s}");
                assert_eq!(r, S_OK);
                prev = c;
                if finished_ref.load(Ordering::Acquire) == SUBMITTERS {
                    let c = status.completed.load(Ordering::Acquire);
                    let s = status.submitted.load(Ordering::Acquire);
                    assert!(c >= prev, "completed regressed from {prev} to {c}");
                    assert_eq!(c, TOTAL, "lost completed tickets");
                    assert_eq!(s, TOTAL, "lost submitted tickets");
                    break;
                }
                std::hint::spin_loop();
            }
        });
        for _ in 0..SUBMITTERS {
            let start_ref = &start;
            let finished_ref = &finished;
            scope.spawn(move || {
                let mut output = vec![1.0f32; FRAMES];
                start_ref.wait();
                for _ in 0..ITERS {
                    output.fill(1.0);
                    let command = Command {
                        gains: [1.0, 1.0],
                        input: std::ptr::null(),
                        output: output.as_mut_ptr(),
                        reserved: 0,
                    };
                    let mut ticket = 0;
                    assert_eq!(
                        XDspSubmitCommand(stream_addr as *mut Stream, &command, &mut ticket),
                        S_OK
                    );
                    assert!(output.iter().all(|&s| s == 0.0));
                }
                finished_ref.fetch_add(1, Ordering::Release);
            });
        }
        poller.join().unwrap();
    });
    assert_eq!(XDspDeactivate(stream), S_OK);

    const BLOCKS: usize = 256;
    let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
    assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
    let mut buffers: Vec<Vec<f32>> = (0..BLOCKS).map(|_| vec![1.0f32; FRAMES]).collect();
    let ptrs: Vec<usize> = buffers
        .iter_mut()
        .map(|b| b.as_mut_ptr() as usize)
        .collect();
    let stream_addr = stream as usize;
    let status_addr = status as usize;
    let pair_start = Barrier::new(2);
    std::thread::scope(|scope| {
        let pair_start = &pair_start;
        let ptrs = &ptrs;
        let submitter = scope.spawn(move || {
            pair_start.wait();
            for (i, &buf) in ptrs.iter().enumerate() {
                let command = Command {
                    gains: [1.0, 1.0],
                    input: std::ptr::null(),
                    output: buf as *mut f32,
                    reserved: 0,
                };
                let mut ticket = 0;
                assert_eq!(
                    XDspSubmitCommand(stream_addr as *mut Stream, &command, &mut ticket),
                    S_OK
                );
                assert_eq!(ticket, (i + 1) as u32);
            }
        });
        let status = unsafe { &*(status_addr as *const Status) };
        pair_start.wait();
        let mut checked = 0u32;
        while checked < BLOCKS as u32 {
            let c = status.completed.load(Ordering::Acquire);
            assert!(c >= checked, "completed regressed from {checked} to {c}");
            assert_eq!(status.result.load(Ordering::Relaxed), S_OK);
            while checked < c {
                let idx = checked as usize;
                let slice =
                    unsafe { std::slice::from_raw_parts(ptrs[idx] as *const f32, FRAMES) };
                assert!(
                    slice.iter().all(|&s| s == 0.0),
                    "ticket {} output not zeroed when completed reached {c}",
                    idx + 1
                );
                checked += 1;
            }
            std::hint::spin_loop();
        }
        submitter.join().unwrap();
    });
    assert_eq!(XDspDeactivate(stream), S_OK);
    assert_eq!(XDspDisconnect(dsp), S_OK);
}

#[test]
fn status_abi_layout_and_ticket_wraparound() {
    assert_eq!(size_of::<Status>(), 16);
    assert_eq!(align_of::<Status>(), 4);
    assert_eq!(std::mem::offset_of!(Status, submitted), 0);
    assert_eq!(std::mem::offset_of!(Status, completed), 4);
    assert_eq!(std::mem::offset_of!(Status, reserved), 8);
    assert_eq!(std::mem::offset_of!(Status, result), 12);

    let mut base = vec![0u8; 0x10_0000];
    let mut dsp = std::ptr::null_mut();
    assert_eq!(
        XDspConnectWithMaximumStreamLimit(
            base.as_mut_ptr().cast(),
            0x10_0000,
            24,
            4,
            2,
            &mut dsp
        ),
        S_OK
    );
    let desc = StreamDesc {
        kind: 2,
        options: 0,
        frames: 0x200,
        channels: 1,
        ir_floats: 0,
        ir: std::ptr::null(),
    };
    let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
    assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
    *unsafe { &*stream }.shared.submit.lock().unwrap() = u32::MAX - 1;
    let command = Command {
        gains: [1.0, 1.0],
        input: std::ptr::null(),
        output: std::ptr::null_mut(),
        reserved: 0,
    };
    let status = unsafe { &*status };
    for expected in [u32::MAX, 0, 1] {
        let mut ticket = 123;
        assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
        assert_eq!(ticket, expected);
        assert_eq!(status.submitted.load(Ordering::Acquire), expected);
        assert_eq!(status.completed.load(Ordering::Acquire), expected);
        assert_eq!(status.result.load(Ordering::Acquire), S_OK);
    }
    assert_eq!(XDspDeactivate(stream), S_OK);
    assert_eq!(XDspDisconnect(dsp), S_OK);
}

fn connect() -> *mut Dsp {
    let mut base = vec![0u8; 0x10_0000];
    let mut dsp = std::ptr::null_mut();
    assert_eq!(XDspConnectWithMaximumStreamLimit(base.as_mut_ptr().cast(), 0x10_0000, 24, 0x80, 2, &mut dsp), S_OK);
    dsp
}

/// A stereo response on an interleaved stereo stream: each channel is
/// convolved with its own response (left: 2 frames late, halved; right:
/// 3 frames late, quartered) and written back interleaved, with the ramp.
#[test]
fn a_stereo_convolution_is_computed_per_channel() {
    for frames in [0x200usize, 0x400] {
        let dsp = connect();
        let left = convolve::layout(&[0.0, 0.0, 0.5, 0.0], frames);
        let right = convolve::layout(&[0.0, 0.0, 0.0, 0.25], frames);
        let ir: Vec<f32> = left.iter().chain(&right).copied().collect();
        let desc = StreamDesc {
            kind: CONVOLUTION,
            options: STEREO_RESPONSE,
            frames: frames as u32,
            channels: 2,
            ir_floats: left.len() as u32,
            ir: ir.as_ptr(),
        };
        let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
        assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
        let input: Vec<f32> = (0..frames).flat_map(|i| [(i % 7) as f32 / 7.0, -((i % 5) as f32) / 5.0]).collect();
        // In place, as the title may do.
        let mut block = input.clone();
        let command = Command { gains: [1.0, 0.5], input: block.as_ptr(), output: block.as_mut_ptr(), reserved: 0 };
        let mut ticket = 0;
        assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
        wait(status, ticket);
        for n in 3..frames {
            let scale = GAIN * (1.0 - 0.5 * n as f32 / frames as f32);
            let (want_l, want_r) = (input[2 * (n - 2)] * 0.5 * scale, input[2 * (n - 3) + 1] * 0.25 * scale);
            assert!((block[2 * n] - want_l).abs() < 2e-3, "{frames}: left {n}: {} vs {want_l}", block[2 * n]);
            assert!((block[2 * n + 1] - want_r).abs() < 2e-3, "{frames}: right {n}: {} vs {want_r}", block[2 * n + 1]);
        }
        assert_eq!(XDspDeactivate(stream), S_OK);
        assert_eq!(XDspDisconnect(dsp), S_OK);
    }
}

/// A mono response on a deinterleaved stereo stream serves both channels,
/// one channel after the other.
#[test]
fn a_mono_response_serves_a_deinterleaved_stereo_stream() {
    let dsp = connect();
    let ir = convolve::layout(&[0.0, 1.0], 0x400);
    let desc =
        StreamDesc { kind: CONVOLUTION, options: DEINTERLEAVED, frames: 0x400, channels: 2, ir_floats: ir.len() as u32, ir: ir.as_ptr() };
    let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
    assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
    let input: Vec<f32> = (0..0x800).map(|i| if i < 0x400 { 0.25 } else { -0.5 }).collect();
    let mut output = vec![0f32; 0x800];
    let command = Command { gains: [1.0, 1.0], input: input.as_ptr(), output: output.as_mut_ptr(), reserved: 0 };
    let mut ticket = 0;
    assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
    wait(status, ticket);
    assert!((output[5] - 0.25 * GAIN).abs() < 1e-4 && (output[0x405] + 0.5 * GAIN).abs() < 1e-4);
    assert_eq!(XDspDeactivate(stream), S_OK);
    assert_eq!(XDspDisconnect(dsp), S_OK);
}

/// `completed` reaches a block's ticket only once its convolution has
/// really run; blocks complete in ticket order.
#[test]
fn a_block_never_completes_before_its_convolution_has_run() {
    let dsp = connect();
    let ir = convolve::layout(&[1.0], 0x400);
    let desc = StreamDesc { kind: CONVOLUTION, options: 0, frames: 0x400, channels: 1, ir_floats: ir.len() as u32, ir: ir.as_ptr() };
    let (mut status, mut stream) = (std::ptr::null(), std::ptr::null_mut());
    assert_eq!(XDspActivate(dsp, &desc, &mut status, &mut stream), S_OK);
    let input = vec![0.5f32; 0x400];
    let mut outputs = vec![vec![0f32; 0x400]; 4];
    let shared = unsafe { &*stream }.shared.clone();
    // The stream's convolution thread is held before the first block.
    let held = shared.convolution.as_ref().unwrap().lock().unwrap();
    let mut tickets = Vec::new();
    for output in &mut outputs {
        let command = Command { gains: [1.0, 1.0], input: input.as_ptr(), output: output.as_mut_ptr(), reserved: 0 };
        let mut ticket = 0;
        assert_eq!(XDspSubmitCommand(stream, &command, &mut ticket), S_OK);
        tickets.push(ticket);
    }
    std::thread::sleep(Duration::from_millis(50));
    let status_block = unsafe { &*status };
    assert_eq!(status_block.submitted.load(Ordering::Acquire), 4);
    assert_eq!(status_block.completed.load(Ordering::Acquire), 0, "completed before the convolution ran");
    drop(held);
    wait(status, 4);
    assert_eq!(tickets, [1, 2, 3, 4]);
    for output in &outputs {
        assert!(output.iter().all(|&v| (v - 0.5 * GAIN).abs() < 1e-4));
    }
    drop(shared);
    assert_eq!(XDspDeactivate(stream), S_OK);
    assert_eq!(XDspDisconnect(dsp), S_OK);
}
