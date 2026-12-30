//! An active decoder stream: its Opus decoder and its sample-rate converter.
//!
//! Runs on the decoder threads ([`super::workers`]); one stream's commands
//! always run on the same thread, in the order the title queued them.

use std::cell::RefCell;
use std::collections::VecDeque;

use opus_pure::OpusDecoder;

use super::{
    ApuResult, BAD_PACKET, CONVERT_PCM, DECODE_OPUS, DEINTERLEAVED_INPUT, DEINTERLEAVED_OUTPUT,
    FLUSH, INVALID_STREAM, Process,
};
use crate::modules::xasync::E_INVALIDARG;

/// The longest Opus packet duration at 48 kHz (120 ms).
const MAX_FRAMES: usize = 5760;

thread_local! {
    /// One decoded packet, reused by each decoder thread: a packet decodes
    /// into it without an allocation or a fill per packet.
    static PCM: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

/// Decodes `packet` into this thread's scratch and hands `body` the
/// interleaved frames kept (from `first`, at most `count`), or `None` for a
/// packet the decoder refuses.
fn decode<R>(decoder: &mut OpusDecoder, packet: &[u8], first: u32, count: u32, body: impl FnOnce(&[f32]) -> R) -> Option<R> {
    enginehook_telemetry::timed!(super::OPUS_DECODE);
    let channels = decoder.channels();
    PCM.with_borrow_mut(|pcm| {
        if pcm.len() < MAX_FRAMES * 2 {
            pcm.resize(MAX_FRAMES * 2, 0.0);
        }
        let decoded = decoder.decode(packet, MAX_FRAMES, &mut pcm[..MAX_FRAMES * channels]).ok()?;
        let first = (first as usize).min(decoded);
        let count = (decoded - first).min(count as usize);
        Some(body(&pcm[first * channels..(first + count) * channels]))
    })
}

/// Writes `value` as the `at`th float of the title's output, as bytes: the
/// title's output need not be 4-byte aligned.
///
/// # Safety
/// `output + at * 4 .. + 4` is inside the title's output buffer.
unsafe fn put(output: *mut u8, at: usize, value: f32) {
    // SAFETY: per the contract above.
    unsafe { output.add(at * 4).cast::<[u8; 4]>().write_unaligned(value.to_le_bytes()) };
}

/// Decodes one packet into the command's output buffer (`DECODE_OPUS`),
/// keeping the frames from `first_frame` on, at most `frame_count` of them.
pub(super) fn process(decoder: &mut OpusDecoder, options: u32, command: &Process, result: &mut ApuResult) {
    let channels = decoder.channels();
    let (input, input_length) = (command.input, command.input_length);
    let (output, output_length) = (command.output, command.output_length);
    (result.input, result.input_length, result.output) = (input, input_length, output);
    if input.is_null() || output.is_null() || input_length == 0 {
        result.error = E_INVALIDARG;
        return;
    }
    // SAFETY: the title's packet in its connection memory.
    let packet = unsafe { std::slice::from_raw_parts(input, input_length as usize) };
    let room = output_length as usize / (4 * channels);
    let deinterleaved = options & DEINTERLEAVED_OUTPUT != 0 && channels == 2;
    let written = decode(decoder, packet, command.first_frame, command.frame_count, |kept| {
        let frames = (kept.len() / channels).min(room);
        for (i, frame) in kept.chunks_exact(channels).take(frames).enumerate() {
            if deinterleaved {
                // Deinterleaved: the left channel, then the right one at `frames`.
                // SAFETY: `2 * frames <= output_length / 4`.
                unsafe {
                    put(output, i, frame[0]);
                    put(output, frames + i, frame[1]);
                }
            } else {
                for (c, &sample) in frame.iter().enumerate() {
                    // SAFETY: `frames * channels <= output_length / 4`.
                    unsafe { put(output, i * channels + c, sample) };
                }
            }
        }
        frames
    });
    let Some(frames) = written else {
        result.error = BAD_PACKET;
        return;
    };
    result.frames = frames as u32;
    result.output_length = (frames * channels * 4) as u32;
}

/// `XApuStateOptions`.
pub(super) const OUTPUT_READY: u32 = 1;
pub(super) const NEED_MORE_INPUT: u32 = 2;
pub(super) const MORE_OUTPUT_AVAILABLE: u32 = 4;

/// The pitches the converter takes (1/8 to 8/1).
const PITCHES: std::ops::RangeInclusive<f32> = 0.125..=8.0;

/// An active stream: its Opus decoder (decoding kinds) and its converter
/// (converting kinds).
pub(super) struct Stream {
    pub(super) decoder: Option<OpusDecoder>,
    converter: Option<Converter>,
}

impl Stream {
    pub(super) fn new(process: u32, channels: u32, start_pitch: f32) -> Option<Stream> {
        if !(1..=2).contains(&channels) {
            return None;
        }
        let channels = channels as usize;
        let decoder = match process {
            CONVERT_PCM => None,
            _ => Some(OpusDecoder::new(48_000, channels).ok()?),
        };
        let converter = (process != DECODE_OPUS).then(|| Converter::new(channels, start_pitch));
        Some(Stream { decoder, converter })
    }

    /// Back to as activated: the decoder and the converter, or with
    /// `XApuCommandOptions::Decoder` the decoder only.
    pub(super) fn reset(&mut self, decoder_only: bool) {
        if let Some(d) = &mut self.decoder {
            let _ = d.reset_state();
        }
        if let Some(c) = &mut self.converter
            && !decoder_only
        {
            c.reset();
        }
    }

    pub(super) fn converts(&self) -> bool {
        self.converter.is_some()
    }

    /// One command of a converting kind: its frames (an Opus packet decoded,
    /// from `first_frame` on and at most `frame_count`, or the title's float
    /// PCM) go into the converter, and a whole output of `chunk` converted
    /// frames comes out once there is one (all there is, with `Flush`).
    pub(super) fn convert(&mut self, options: u32, chunk: usize, command: &Process, result: &mut ApuResult) {
        let Some(converter) = &mut self.converter else {
            result.error = INVALID_STREAM;
            return;
        };
        let channels = converter.channels;
        let (input, input_length) = (command.input, command.input_length);
        let (output, output_length) = (command.output, command.output_length);
        (result.input, result.input_length, result.output) = (input, input_length, output);
        if input.is_null() || output.is_null() {
            result.error = E_INVALIDARG;
            return;
        }
        // SAFETY: the title's input in its connection memory.
        let bytes = unsafe { std::slice::from_raw_parts(input, input_length as usize) };
        let unconverted_before = converter.input.len() / channels;
        let added = match &mut self.decoder {
            Some(decoder) => {
                let decoded = decode(decoder, bytes, command.first_frame, command.frame_count, |kept| {
                    converter.input.extend_from_slice(kept);
                    kept.len() / channels
                });
                let Some(added) = decoded else {
                    result.error = BAD_PACKET;
                    return;
                };
                added
            }
            None => {
                let samples = bytes.as_chunks::<4>().0;
                let sample = |i: usize| f32::from_le_bytes(samples[i]);
                let count = samples.len() / channels;
                if options & DEINTERLEAVED_INPUT != 0 && channels == 2 {
                    // Deinterleaved input: all left samples, then all right ones.
                    converter.input.extend((0..count).flat_map(|i| [sample(i), sample(count + i)]));
                } else {
                    converter.input.extend((0..count * channels).map(sample));
                }
                count
            }
        };
        let used = converter.run(command.target_pitch, command.pitch_ramp);
        let used_here = used.min(unconverted_before + added);

        let deinterleaved = options & DEINTERLEAVED_OUTPUT != 0 && channels == 2;
        let ready = converter.output.len() / channels;
        let flush = command.id.options & FLUSH != 0;
        let mut give = if ready >= chunk { chunk } else if flush { ready } else { 0 };
        // Room: a deinterleaved output has its second channel at `chunk`.
        let room = output_length as usize / 4;
        give = give.min(if deinterleaved { room.saturating_sub(chunk).min(chunk) } else { room / channels });
        let mut out = converter.output.drain(..give * channels);
        for i in 0..give {
            // SAFETY: inside the title's output buffer of `output_length`
            // bytes (checked against `room` above).
            unsafe {
                if deinterleaved {
                    put(output, i, out.next().unwrap_or_default());
                    put(output, chunk + i, out.next().unwrap_or_default());
                } else {
                    for c in 0..channels {
                        put(output, i * channels + c, out.next().unwrap_or_default());
                    }
                }
            }
        }
        drop(out);
        let left = converter.output.len() / channels;
        result.frames = give as u32;
        result.output_length = match (give, deinterleaved) {
            (0, _) => 0,
            (_, true) => ((chunk + give) * 4) as u32,
            _ => (give * channels * 4) as u32,
        };
        result.pitch = converter.pitch;
        result.state = (u32::from(give > 0) * OUTPUT_READY)
            | if left >= chunk { MORE_OUTPUT_AVAILABLE } else { NEED_MORE_INPUT };
        // As u16s: converted frames kept, input frames converted by this
        // command, an internal value, input frames kept unconverted.
        let kept = (converter.input.len() / channels) as u64;
        result.state_data = (left as u64).min(0xffff) | (used_here as u64).min(0xffff) << 16 | kept.min(0xffff) << 48;
    }
}

/// A stream's sample-rate converter: `pitch` input frames per output frame,
/// read between neighbouring input frames (linear), the pitch moving toward
/// each command's target by its ramp rate per output frame.
pub(super) struct Converter {
    pub(super) channels: usize,
    start_pitch: f32,
    pub(super) pitch: f32,
    /// Input frames not used up yet (interleaved), and where in them the
    /// next output frame is read.
    pub(super) input: Vec<f32>,
    pos: f64,
    /// Converted frames not given out yet (interleaved).
    pub(super) output: VecDeque<f32>,
}

impl Converter {
    pub(super) fn new(channels: usize, start_pitch: f32) -> Converter {
        let start_pitch = if start_pitch.is_finite() { start_pitch.clamp(*PITCHES.start(), *PITCHES.end()) } else { 1.0 };
        Converter { channels, start_pitch, pitch: start_pitch, input: Vec::new(), pos: 0.0, output: VecDeque::new() }
    }

    fn reset(&mut self) {
        *self = Converter::new(self.channels, self.start_pitch);
    }

    /// Converts as far as the input reaches (an output frame needs the
    /// input frame after its position); the input frames used up.
    // shortcut: linear interpolation, not the hardware's filter.
    pub(super) fn run(&mut self, target: f32, ramp: f32) -> usize {
        let channels = self.channels;
        let frames = self.input.len() / channels;
        let target = if target.is_finite() { target.clamp(*PITCHES.start(), *PITCHES.end()) } else { self.pitch };
        let ramp = ramp.abs();
        while (self.pos as usize) + 1 < frames {
            let i = self.pos as usize;
            let t = (self.pos - i as f64) as f32;
            for c in 0..channels {
                let (a, b) = (self.input[i * channels + c], self.input[(i + 1) * channels + c]);
                self.output.push_back(a + (b - a) * t);
            }
            self.pos += f64::from(self.pitch);
            // No ramp: straight to the target.
            self.pitch = if ramp == 0.0 {
                target
            } else if self.pitch < target {
                (self.pitch + ramp).min(target)
            } else {
                (self.pitch - ramp).max(target)
            };
        }
        let used = (self.pos as usize).min(frames);
        self.input.drain(..used * channels);
        self.pos -= used as f64;
        used
    }
}
