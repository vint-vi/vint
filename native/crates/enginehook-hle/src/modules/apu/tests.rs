//! The decoder as the title drives it: commands queued, results dequeued
//! in command order once our decoder threads have run them.

use std::time::{Duration, Instant};

use opus_pure::{Application, OpusEncoder};
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::WaitForSingleObject;

use super::stream::{Converter, NEED_MORE_INPUT, OUTPUT_READY};
use super::*;

/// Waits (bounded) until `count` results can be dequeued.
fn settle(handle: *mut Connection, count: u32) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while XApuGetResultCount(handle, std::ptr::null_mut()) < count {
        assert!(Instant::now() < deadline, "results never completed");
        std::thread::yield_now();
    }
}

/// The next result, once its command has run.
fn dequeue(handle: *mut Connection, out: *mut ApuResult) -> HRESULT {
    settle(handle, 1);
    XApuDequeueResult(handle, out)
}


fn id(kind: u32, stream: u32) -> CommandId {
    CommandId {
        kind,
        stream,
        sequence: 7,
        options: 0,
        context: 0x1234,
    }
}

#[test]
fn the_converter_follows_its_pitch() {
    let mut c = Converter::new(1, 1.0);
    c.input.extend((0..100).map(|i| i as f32));
    assert_eq!(c.run(1.0, 0.0), 99);
    assert_eq!(c.output.iter().copied().collect::<Vec<_>>(), (0..99).map(|i| i as f32).collect::<Vec<_>>());
    let mut c = Converter::new(2, 2.0);
    c.input.extend((0..200).flat_map(|i| [i as f32, -(i as f32)]));
    c.run(2.0, 0.0);
    assert_eq!(c.output.len() / 2, 100);
    assert_eq!((c.output[2], c.output[3]), (2.0, -2.0));
    let mut c = Converter::new(1, 0.5);
    c.input.extend([0.0, 1.0, 2.0]);
    c.run(0.5, 0.0);
    assert_eq!(c.output.iter().copied().collect::<Vec<_>>(), [0.0, 0.5, 1.0, 1.5]);
    let mut c = Converter::new(1, 1.0);
    c.input.extend(std::iter::repeat_n(0.0, 50));
    c.run(1.5, 0.01);
    assert!((c.pitch - 1.4).abs() < 0.02 || c.pitch == 1.5, "{}", c.pitch);
    c.input.extend(std::iter::repeat_n(0.0, 500));
    c.run(1.5, 0.01);
    assert_eq!(c.pitch, 1.5);
    assert_eq!(Converter::new(1, 20.0).pitch, 8.0);
}

fn connect(process: u32, chunk: u32, options: u32) -> (*mut Connection, *mut u8) {
    let input = ConnectInput { process, streams: 2, commands_per_stream: 4, memory: 0x4_0000, frames_per_output: chunk, options };
    let mut output = ConnectOutput { memory: std::ptr::null_mut(), result_event: std::ptr::null_mut() };
    let mut handle = std::ptr::null_mut();
    assert_eq!(XApuConnect(&input, &mut output, &mut handle), S_OK);
    (handle, output.memory.cast())
}

fn run(handle: *mut Connection, command: *const CommandId) -> ApuResult {
    assert_eq!(XApuEnqueueCommand(handle, command, std::ptr::null_mut()), S_OK);
    let mut result = std::mem::MaybeUninit::<ApuResult>::zeroed();
    assert_eq!(dequeue(handle, result.as_mut_ptr()), S_OK);
    unsafe { result.assume_init() }
}

fn activate(stream: u32, channels: u32, pitch: f32) -> Activate {
    Activate {
        id: id(ACTIVATE, stream),
        channels,
        init_length: 0,
        init: std::ptr::null(),
        start_pitch: pitch,
        processing_length: 0,
        processing: std::ptr::null_mut(),
    }
}

#[test]
fn pcm_converts_in_whole_outputs() {
    let bad = ConnectInput { process: CONVERT_PCM, streams: 1, commands_per_stream: 1, memory: 0x1000, frames_per_output: 300, options: 0 };
    let mut out = ConnectOutput { memory: std::ptr::null_mut(), result_event: std::ptr::null_mut() };
    let mut h = std::ptr::null_mut();
    assert_eq!(XApuConnect(&bad, &mut out, &mut h), E_INVALIDARG);

    for deinterleaved in [false, true] {
        let options = if deinterleaved { DEINTERLEAVED_OUTPUT } else { 0 };
        let (handle, base) = connect(CONVERT_PCM, 256, options);
        let start = activate(0, 2, 1.0);
        let error = run(handle, (&raw const start).cast()).error;
        assert_eq!(error, S_OK);
        let frames = 200usize;
        let samples: Vec<f32> = (0..frames).flat_map(|i| [i as f32, -(i as f32)]).collect();
        unsafe { std::ptr::copy_nonoverlapping(samples.as_ptr().cast::<u8>(), base, samples.len() * 4) };
        let mut command = Process {
            id: id(PROCESS, 0),
            pitch_ramp: 0.0,
            target_pitch: 1.0,
            first_frame: 0,
            frame_count: frames as u32,
            input_length: (samples.len() * 4) as u32,
            input: base,
            output_length: 256 * 2 * 4,
            output: base.wrapping_add(0x1_0000),
        };
        let first = run(handle, (&raw const command).cast());
        let (error, given, state, data) = (first.error, first.frames, first.state, first.state_data);
        assert_eq!((error, given, state & NEED_MORE_INPUT), (S_OK, 0, NEED_MORE_INPUT));
        assert_eq!(data & 0xffff, 199, "converted and kept");
        let second = run(handle, (&raw const command).cast());
        let (given, state, data) = (second.frames, second.state, second.state_data);
        assert_eq!((given, state & OUTPUT_READY), (256, OUTPUT_READY));
        assert_eq!(data & 0xffff, 143);
        let pcm = unsafe { std::slice::from_raw_parts(base.wrapping_add(0x1_0000).cast::<f32>(), 512) };
        let frame = |i: usize| if deinterleaved { (pcm[i], pcm[256 + i]) } else { (pcm[2 * i], pcm[2 * i + 1]) };
        for i in [0, 1, 199, 200, 255] {
            assert_eq!(frame(i), ((i % 200) as f32, -((i % 200) as f32)), "frame {i}");
        }
        command.id.options = FLUSH;
        command.input_length = 0;
        let flushed = run(handle, (&raw const command).cast());
        let given = flushed.frames;
        assert_eq!(given, 143);
        assert_eq!(XApuDisconnect(handle), S_OK);
    }
}

#[test]
fn decoded_opus_converts_at_its_pitch() {
    let tone: Vec<f32> = (0..960).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5).collect();
    let mut encoder = OpusEncoder::new(48_000, 1, Application::Audio).unwrap();
    let mut packet = [0u8; 1500];
    let n = encoder.encode(&tone, 960, &mut packet).unwrap();
    let (handle, base) = connect(DECODE_CONVERT_OPUS, 480, 0);
    let start = activate(1, 1, 2.0);
    let error = run(handle, (&raw const start).cast()).error;
    assert_eq!(error, S_OK);
    unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, n) };
    let command = Process {
        id: id(PROCESS, 1),
        pitch_ramp: 0.0,
        target_pitch: 2.0,
        first_frame: 0,
        frame_count: u32::MAX,
        input_length: n as u32,
        input: base,
        output_length: 480 * 4,
        output: base.wrapping_add(0x1_0000),
    };
    let result = run(handle, (&raw const command).cast());
    let (error, frames, pitch) = (result.error, result.frames, result.pitch);
    assert_eq!((error, frames, pitch), (S_OK, 480, 2.0));
    assert_eq!(XApuDisconnect(handle), S_OK);
}

#[test]
fn decodes_opus_as_the_title_drives_it() {
    assert_eq!(size_of::<ApuResult>(), 0x50);
    let input = ConnectInput {
        process: DECODE_OPUS,
        streams: 256,
        commands_per_stream: 2,
        memory: 0x10_4000,
        frames_per_output: 0,
        options: 1,
    };
    let mut output = ConnectOutput {
        memory: std::ptr::null_mut(),
        result_event: std::ptr::null_mut(),
    };
    let mut handle = std::ptr::null_mut();
    assert_eq!(XApuConnect(&input, &mut output, &mut handle), S_OK);
    let base = output.memory.cast::<u8>();

    let activate = Activate {
        id: id(ACTIVATE, 3),
        channels: 2,
        init_length: 0,
        init: std::ptr::null(),
        start_pitch: 1.0,
        processing_length: 0,
        processing: std::ptr::null_mut(),
    };
    assert_eq!(
        XApuEnqueueCommand(handle, (&raw const activate).cast(), std::ptr::null_mut()),
        S_OK
    );

    let tone: Vec<f32> = (0..960 * 2)
        .map(|i| ((i / 2) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
        .collect();
    let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
    let mut packet = [0u8; 1500];
    let n = encoder.encode(&tone, 960, &mut packet).unwrap();
    unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, n) };
    let process = Process {
        id: id(PROCESS, 3),
        pitch_ramp: 0.0,
        target_pitch: 1.0,
        first_frame: 0,
        frame_count: 960,
        input_length: n as u32,
        input: base,
        output_length: 0xf00 * 2,
        output: base.wrapping_add(0x14000),
    };
    let mut total = 0;
    assert_eq!(
        XApuEnqueueCommand(handle, (&raw const process).cast(), &mut total),
        S_OK
    );
    assert_eq!(total, 2);
    assert_eq!(
        XApuEnqueueCommand(handle, (&raw const process).cast(), &mut total),
        QUEUE_FULL
    );
    settle(handle, 2);

    let mut result = std::mem::MaybeUninit::<ApuResult>::zeroed();
    assert_eq!(dequeue(handle, result.as_mut_ptr()), S_OK);
    let first = unsafe { result.assume_init() };
    let (kind, error, context) = (first.id.kind, first.error, first.id.context);
    assert_eq!((kind, error, context), (ACTIVATE, S_OK, 0x1234));
    assert_eq!(dequeue(handle, result.as_mut_ptr()), S_OK);
    let decoded = unsafe { result.assume_init() };
    let (kind, error, frames, length) = (
        decoded.id.kind,
        decoded.error,
        decoded.frames,
        decoded.output_length,
    );
    assert_eq!((kind, error, frames, length), (PROCESS, S_OK, 960, 960 * 8));
    let pcm =
        unsafe { std::slice::from_raw_parts(base.wrapping_add(0x14000).cast::<f32>(), 1920) };
    let energy: f32 = pcm.iter().map(|s| s * s).sum::<f32>() / 1920.0;
    assert!(energy > 0.01, "decoded a tone, energy {energy}");
    assert_eq!(
        XApuDequeueResult(handle, result.as_mut_ptr()),
        PENDING_RESULTS
    );
    let mut dequeued = 0;
    assert_eq!(XApuGetResultCount(handle, &mut dequeued), 0);
    assert_eq!(dequeued, 2);

    let mut stray = process;
    stray.id.stream = 4;
    assert_eq!(
        XApuEnqueueCommand(handle, (&raw const stray).cast(), &mut total),
        S_OK
    );
    assert_eq!(dequeue(handle, result.as_mut_ptr()), S_OK);
    let error = unsafe { result.assume_init() }.error;
    assert_eq!(error, INVALID_STREAM);
    assert_eq!(XApuDisconnect(handle), S_OK);
}

#[test]
fn decodes_into_unaligned_output_interleaved_and_deinterleaved() {
    let tone: Vec<f32> = (0..960 * 2)
        .map(|i| {
            let phase = (i / 2) as f32 * std::f32::consts::TAU / 48_000.0;
            if i % 2 == 0 {
                (phase * 440.0).sin() * 0.5
            } else {
                (phase * 880.0).sin() * 0.25
            }
        })
        .collect();
    let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
    let mut packet = [0u8; 1500];
    let n = encoder.encode(&tone, 960, &mut packet).unwrap();

    for (options, deinterleaved) in [(0u32, false), (DEINTERLEAVED_OUTPUT, true)] {
        let input = ConnectInput {
            process: DECODE_OPUS,
            streams: 4,
            commands_per_stream: 4,
            memory: 0x4_0000,
            frames_per_output: 0,
            options,
        };
        let mut output = ConnectOutput {
            memory: std::ptr::null_mut(),
            result_event: std::ptr::null_mut(),
        };
        let mut handle = std::ptr::null_mut();
        assert_eq!(XApuConnect(&input, &mut output, &mut handle), S_OK);
        let base = output.memory.cast::<u8>();

        for bad_channels in [0u32, 3, u32::MAX] {
            let bad = Activate {
                id: id(ACTIVATE, 0),
                channels: bad_channels,
                init_length: 0,
                init: std::ptr::null(),
                start_pitch: 1.0,
                processing_length: 0,
                processing: std::ptr::null_mut(),
            };
            assert_eq!(
                XApuEnqueueCommand(handle, (&raw const bad).cast(), std::ptr::null_mut()),
                S_OK
            );
            let mut res = std::mem::MaybeUninit::<ApuResult>::zeroed();
            assert_eq!(dequeue(handle, res.as_mut_ptr()), S_OK);
            let err = unsafe { res.assume_init() }.error;
            assert_eq!(err, E_INVALIDARG, "channels={bad_channels}");
        }

        for stream in [0u32, 1] {
            let activate = Activate {
                id: id(ACTIVATE, stream),
                channels: 2,
                init_length: 0,
                init: std::ptr::null(),
                start_pitch: 1.0,
                processing_length: 0,
                processing: std::ptr::null_mut(),
            };
            assert_eq!(
                XApuEnqueueCommand(handle, (&raw const activate).cast(), std::ptr::null_mut()),
                S_OK
            );
            let mut res = std::mem::MaybeUninit::<ApuResult>::zeroed();
            assert_eq!(dequeue(handle, res.as_mut_ptr()), S_OK);
            let err = unsafe { res.assume_init() }.error;
            assert_eq!(err, S_OK);
        }

        unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, n) };
        let aligned_out = base.wrapping_add(0x10000);
        let unaligned_out = base.wrapping_add(0x20001);

        for (stream, out_ptr, frame_count) in [
            (0u32, aligned_out, 960u32),
            (1u32, unaligned_out, 960u32),
            (1u32, base.wrapping_add(0x30003), 0u32),
        ] {
            let proc_cmd = Process {
                id: id(PROCESS, stream),
                pitch_ramp: 0.0,
                target_pitch: 1.0,
                first_frame: 0,
                frame_count,
                input_length: n as u32,
                input: base,
                output_length: 960 * 8,
                output: out_ptr,
            };
            assert_eq!(
                XApuEnqueueCommand(handle, (&raw const proc_cmd).cast(), std::ptr::null_mut()),
                S_OK
            );
            let mut res = std::mem::MaybeUninit::<ApuResult>::zeroed();
            assert_eq!(dequeue(handle, res.as_mut_ptr()), S_OK);
            let decoded = unsafe { res.assume_init() };
            let (err, frames, len) = (decoded.error, decoded.frames, decoded.output_length);
            assert_eq!((err, frames, len), (S_OK, frame_count, frame_count * 8));
        }

        let (aligned_bytes, unaligned_bytes) = unsafe {
            (
                std::slice::from_raw_parts(aligned_out, 960 * 8),
                std::slice::from_raw_parts(unaligned_out, 960 * 8),
            )
        };
        assert_eq!(
            unaligned_bytes, aligned_bytes,
            "unaligned output must match aligned output (deinterleaved={deinterleaved})"
        );
        let samples: Vec<f32> = unaligned_bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        let energy: f32 = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
        assert!(
            energy > 0.01,
            "expected decoded tone (deinterleaved={deinterleaved}), energy={energy}"
        );
        assert_eq!(XApuDisconnect(handle), S_OK);
    }
}

/// A 20 ms packet of a stereo 440 Hz tone.
fn stereo_packet() -> Vec<u8> {
    let tone: Vec<f32> = (0..960 * 2)
        .map(|i| ((i / 2) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
        .collect();
    let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
    let mut packet = [0u8; 1500];
    let n = encoder.encode(&tone, 960, &mut packet).unwrap();
    packet[..n].to_vec()
}

/// A decoder pool of its own, so a test controls how many threads there are.
fn pool(threads: usize) -> &'static Workers<Job> {
    Box::leak(Box::new(Workers::spawn("apu-test", threads, super::run)))
}

fn connect_on(workers: &'static Workers<Job>, streams: u32, options: u32) -> (*mut Connection, *mut u8, HANDLE) {
    let input =
        ConnectInput { process: DECODE_OPUS, streams, commands_per_stream: 4, memory: 0x10_0000, frames_per_output: 0, options };
    let mut output = ConnectOutput { memory: std::ptr::null_mut(), result_event: std::ptr::null_mut() };
    let mut handle = std::ptr::null_mut();
    assert_eq!(super::connect(&input, &mut output, &mut handle, workers), S_OK);
    (handle, output.memory.cast(), output.result_event)
}

fn decode_command(stream: u32, sequence: u32, base: *mut u8, packet: usize, at: usize) -> Process {
    Process {
        id: CommandId { kind: PROCESS, stream, sequence, options: 0, context: u64::from(sequence) },
        pitch_ramp: 0.0,
        target_pitch: 1.0,
        first_frame: 0,
        frame_count: 960,
        input_length: packet as u32,
        input: base,
        output_length: 960 * 8,
        output: base.wrapping_add(at),
    }
}

/// Commands spread over every decoder thread still come back in the order
/// they were queued, each decoded.
#[test]
fn results_keep_command_order_across_decoder_threads() {
    for threads in [1, 2, 4] {
        let (handle, base, _) = connect_on(pool(threads), 8, 0);
        let packet = stereo_packet();
        unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, packet.len()) };
        let mut sequence = 0;
        let queue = |command: *const CommandId| {
            assert_eq!(XApuEnqueueCommand(handle, command, std::ptr::null_mut()), S_OK);
        };
        for stream in 0..8 {
            sequence += 1;
            let start = Activate {
                id: CommandId { kind: ACTIVATE, stream, sequence, options: 0, context: 0 },
                channels: 2,
                init_length: 0,
                init: std::ptr::null(),
                start_pitch: 1.0,
                processing_length: 0,
                processing: std::ptr::null_mut(),
            };
            queue((&raw const start).cast());
        }
        for round in 0..3 {
            for stream in 0..8u32 {
                sequence += 1;
                let at = 0x1_0000 + (round * 8 + stream as usize) * 960 * 8;
                let command = decode_command(stream, sequence, base, packet.len(), at);
                queue((&raw const command).cast());
            }
        }
        for want in 1..=sequence {
            let mut result = std::mem::MaybeUninit::<ApuResult>::zeroed();
            assert_eq!(dequeue(handle, result.as_mut_ptr()), S_OK);
            let result = unsafe { result.assume_init() };
            let (got, error, kind, frames) = (result.id.sequence, result.error, result.id.kind, result.frames);
            assert_eq!((got, error), (want, S_OK), "{threads} threads");
            if kind == PROCESS {
                assert_eq!(frames, 960);
            }
        }
        assert_eq!(XApuDisconnect(handle), S_OK);
    }
}

/// A result is pending until its own command has really run, even when a
/// later command on another thread is done; and a signalled result that
/// waited behind it wakes the title again once it can be dequeued.
#[test]
fn a_result_is_never_given_before_its_command_has_run() {
    let workers = pool(2);
    let (handle, base, event) = connect_on(workers, 2, RESULT_EVENT);
    let packet = stereo_packet();
    unsafe { std::ptr::copy_nonoverlapping(packet.as_ptr(), base, packet.len()) };
    for stream in 0..2 {
        let start = Activate {
            id: CommandId { kind: ACTIVATE, stream, sequence: 0, options: 0, context: 0 },
            channels: 2,
            init_length: 0,
            init: std::ptr::null(),
            start_pitch: 1.0,
            processing_length: 0,
            processing: std::ptr::null_mut(),
        };
        let result = run(handle, (&raw const start).cast());
        assert_eq!({ result.error }, S_OK);
    }
    let shared = unsafe { &*handle }.shared.clone();
    // Stream 0's decoder thread is held inside its command.
    let held = shared.streams[0].lock().unwrap();
    let first = decode_command(0, 1, base, packet.len(), 0x1_0000);
    let mut second = decode_command(1, 2, base, packet.len(), 0x2_0000);
    second.id.options = SIGNAL;
    assert_eq!(XApuEnqueueCommand(handle, (&raw const first).cast(), std::ptr::null_mut()), S_OK);
    assert_eq!(XApuEnqueueCommand(handle, (&raw const second).cast(), std::ptr::null_mut()), S_OK);
    // The second command runs on the other thread and signals.
    assert_eq!(unsafe { WaitForSingleObject(event, 5_000) }, WAIT_OBJECT_0);
    assert!(lock(unsafe { &*handle }).results[1].ready().is_some());
    let mut result = std::mem::MaybeUninit::<ApuResult>::zeroed();
    assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), PENDING_RESULTS);
    assert_eq!(XApuGetResultCount(handle, std::ptr::null_mut()), 0);
    drop(held);
    // The first one completes: the title is woken for the signalled one too.
    assert_eq!(unsafe { WaitForSingleObject(event, 5_000) }, WAIT_OBJECT_0);
    settle(handle, 2);
    for want in [1, 2] {
        assert_eq!(XApuDequeueResult(handle, result.as_mut_ptr()), S_OK);
        let result = unsafe { result.assume_init() };
        let (sequence, error, frames) = (result.id.sequence, result.error, result.frames);
        assert_eq!((sequence, error, frames), (want, S_OK, 960));
    }
    assert_eq!(shared.signalled.load(Ordering::Acquire), 0);
    drop(shared);
    assert_eq!(XApuDisconnect(handle), S_OK);
}
