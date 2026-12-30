//! The console's audio DSP (`chad.dll`): streams that convolve blocks of
//! float samples with an impulse response (reverb), or run other block
//! transforms, on a coprocessor.
//!
//! A title connects once with a memory block for the DSP, activates
//! streams, and submits one command per block (gains, an input and an
//! output buffer). Activation hands back a status block whose second word is
//! the ticket of the last completed command and whose fourth is its result;
//! the title checks it one block later and treats a late command as an
//! overrun.
//!
//! Convolutions are computed here ([`convolve`]): reverb, and the speakers
//! in the world (TVs, phone calls), whose sound goes through the DSP alone.
//! The title has been seen to use mono convolutions of 1024-frame blocks
//! only (one on each channel of its two reverb submixes); stereo streams and
//! 512-frame blocks are computed the same way. Like the console's DSP beside
//! its CPU, a convolution runs on our own threads ([`super::apu::workers`])
//! and completes there: `completed` reaches a command's ticket only once its
//! output block is written. A stream's blocks run on one thread, in order.
//!
//! A stereo stream's blocks are interleaved unless it was activated
//! deinterleaved (option 2: one channel after the other); a stereo response
//! (option 8) has the stream's response length per channel, one channel
//! after the other, else one response serves both channels (a sibling port's
//! `dsp.rs`, the title's response loader).
// shortcut: the other block transforms are not computed; their outputs are
// zeros, completed when submitted.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::apu::workers::{self, Workers};
use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

mod convolve;
#[cfg(test)]
mod tests;

use convolve::{Convolver, Response};

enginehook_telemetry::counters! {
    pub(crate) DSP_SUBMIT = "dsp/submit";
    pub(crate) DSP_CONVOLVE = "dsp/convolve";
}

/// What the computed convolutions are scaled by. The hardware's own scaling
/// is not known. With the textbook 1/2048 of the inverse FFT, TVs and phone
/// calls sounded quiet next to the rest of the mix; twice that sounded right
/// by ear.
const GAIN: f32 = 2.0;

const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;

const CONVOLUTION: u32 = 1;
/// Option bits that need a stereo stream, and one convolution refuses.
const STEREO_OPTIONS: u32 = 2 | 8;
/// Stereo blocks are one channel after the other (else interleaved).
const DEINTERLEAVED: u32 = 2;
/// The response has two channels, one after the other.
const STEREO_RESPONSE: u32 = 8;
const NOT_FOR_CONVOLUTION: u32 = 4;

pub struct Dsp {
    max_streams: u32,
    active: Mutex<u32>,
}

/// What activation describes.
#[repr(C, packed)]
pub struct StreamDesc {
    kind: u32,
    options: u32,
    frames: u32,
    channels: u32,
    ir_floats: u32,
    ir: *const f32,
}

/// The status block a stream's owner polls.
#[repr(C)]
pub struct Status {
    submitted: AtomicU32,
    completed: AtomicU32,
    reserved: AtomicU32,
    result: AtomicI32,
}

const _: () = {
    assert!(size_of::<Status>() == 16);
    assert!(align_of::<Status>() == 4);
    assert!(std::mem::offset_of!(Status, submitted) == 0);
    assert!(std::mem::offset_of!(Status, completed) == 4);
    assert!(std::mem::offset_of!(Status, reserved) == 8);
    assert!(std::mem::offset_of!(Status, result) == 12);
};

/// The title's stream handle.
pub struct Stream {
    dsp: *mut Dsp,
    shared: Arc<Shared>,
}

/// What a stream shares with the convolution threads. It lives until the
/// stream's last block has run, so the status block the title holds stays
/// valid while a block is still completing.
struct Shared {
    status: Status,
    frames: usize,
    channels: usize,
    /// Stereo blocks interleaved (activated without option 2).
    interleaved: bool,
    /// Which convolution thread runs this stream's blocks.
    key: usize,
    /// The last ticket given out. Held while a block is queued, so tickets
    /// advance monotonically and blocks reach their thread in ticket order.
    submit: Mutex<u32>,
    /// Set for a stream whose convolution is computed.
    convolution: Option<Mutex<Convolution>>,
    /// Input copies given back by the convolution thread, for reuse.
    spare: Mutex<Vec<Vec<f32>>>,
}

struct Convolution {
    /// One per stream channel.
    channels: Vec<Convolver>,
    /// The block's output, one channel after the other.
    out: Vec<f32>,
}

/// One block of work.
#[repr(C)]
pub struct Command {
    gains: [f32; 2],
    input: *const f32,
    output: *mut f32,
    reserved: u64,
}

/// A convolution block as its thread runs it.
struct Job {
    stream: Arc<Shared>,
    /// The input, copied at submission (one channel after the other): the
    /// title may convolve in place and reuses its buffers.
    input: Option<Vec<f32>>,
    output: *mut f32,
    gains: [f32; 2],
    ticket: u32,
}

// SAFETY: `output` is the title's block, which it leaves alone until the
// block's ticket completes.
unsafe impl Send for Job {}

fn convolution_workers() -> &'static Workers<Job> {
    static WORKERS: OnceLock<Workers<Job>> = OnceLock::new();
    WORKERS.get_or_init(|| Workers::spawn("dsp", workers::convolution_threads(), run))
}

pub extern "system" fn XDspConnectWithMaximumStreamLimit(
    base: *mut c_void,
    base_length: u32,
    ir_seconds: u32,
    max_streams: u32,
    max_channels: u32,
    out: *mut *mut Dsp,
) -> HRESULT {
    if base.is_null()
        || !(0x1_0000..=0x1F40_0000).contains(&base_length)
        || ir_seconds > 0x80
        || max_streams > 0x100
        || max_channels > 2
    {
        return E_INVALIDARG;
    }
    if out.is_null() {
        return E_POINTER;
    }
    tracing::info!(base_length, ir_seconds, max_streams, max_channels, "audio DSP connected");
    let dsp = Box::new(Dsp { max_streams, active: Mutex::new(0) });
    // SAFETY: checked non-null.
    unsafe { out.write(Box::into_raw(dsp)) };
    S_OK
}

pub extern "system" fn XDspDisconnect(dsp: *mut Dsp) -> HRESULT {
    if dsp.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspConnectWithMaximumStreamLimit`; disconnected
    // once, after its streams.
    drop(unsafe { Box::from_raw(dsp) });
    S_OK
}

fn valid(desc: &StreamDesc) -> bool {
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    let shape = if kind == CONVOLUTION {
        (1..=2).contains(&channels) && matches!(frames, 0x200 | 0x400) && options & NOT_FOR_CONVOLUTION == 0
    } else {
        channels == 1 && matches!(frames, 0x200 | 0x400 | 0x800)
    };
    shape && (options & STEREO_OPTIONS == 0 || channels == 2)
}

/// The convolution a valid description asks for, `None` when its response
/// is not in the DSP's layout (the stream then gives silence).
fn convolution(desc: &StreamDesc) -> Option<Convolution> {
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    let (ir, ir_floats) = (desc.ir, desc.ir_floats as usize);
    if kind != CONVOLUTION || ir.is_null() || ir_floats == 0 {
        return None;
    }
    let ir_channels = if options & STEREO_RESPONSE != 0 { 2 } else { 1 };
    // SAFETY: the title's description says the response holds this many
    // floats per channel.
    let ir = unsafe { std::slice::from_raw_parts(ir, ir_floats * ir_channels) };
    let responses: Vec<Arc<Response>> =
        ir.chunks_exact(ir_floats).map(|channel| Response::new(channel, frames as usize)).collect::<Option<_>>()?;
    let channels = channels as usize;
    Some(Convolution {
        channels: (0..channels).map(|c| Convolver::new(responses[c.min(ir_channels - 1)].clone())).collect(),
        out: vec![0.0; frames as usize * channels],
    })
}

pub extern "system" fn XDspActivate(
    dsp: *mut Dsp,
    desc: *const StreamDesc,
    status: *mut *const Status,
    stream: *mut *mut Stream,
) -> HRESULT {
    static KEYS: AtomicUsize = AtomicUsize::new(0);
    if status.is_null() || stream.is_null() {
        return E_POINTER;
    }
    if dsp.is_null() || desc.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes its description.
    let desc = unsafe { &*desc };
    if !valid(desc) {
        return E_INVALIDARG;
    }
    let (kind, options, frames, channels, ir_floats) =
        (desc.kind, desc.options, desc.frames, desc.channels, desc.ir_floats);
    let convolution = convolution(desc);
    tracing::debug!(kind, options, frames, channels, ir_floats, computed = convolution.is_some(), "audio DSP stream activated");
    if kind == CONVOLUTION && convolution.is_none() {
        tracing::warn!(options, frames, channels, ir_floats, "audio DSP: convolution response not in the DSP's layout; the stream gives silence");
    }
    {
        // SAFETY: a connection from `XDspConnectWithMaximumStreamLimit`.
        let dsp = unsafe { &*dsp };
        let mut active = dsp.active.lock().unwrap_or_else(|e| e.into_inner());
        if *active >= dsp.max_streams {
            return E_OUTOFMEMORY;
        }
        *active += 1;
    }
    let shared = Arc::new(Shared {
        status: Status {
            submitted: AtomicU32::new(0),
            completed: AtomicU32::new(0),
            reserved: AtomicU32::new(0),
            result: AtomicI32::new(S_OK),
        },
        frames: frames as usize,
        channels: channels as usize,
        interleaved: channels == 2 && options & DEINTERLEAVED == 0,
        key: KEYS.fetch_add(1, Ordering::Relaxed),
        submit: Mutex::new(0),
        convolution: convolution.map(Mutex::new),
        spare: Mutex::new(Vec::new()),
    });
    let status_block = std::ptr::from_ref(&shared.status);
    let raw = Box::into_raw(Box::new(Stream { dsp, shared }));
    // SAFETY: checked non-null; the status block lives inside `Shared`,
    // which outlives the handle and every block still running.
    unsafe {
        status.write(status_block);
        stream.write(raw);
    }
    S_OK
}

pub extern "system" fn XDspDeactivate(stream: *mut Stream) -> HRESULT {
    if stream.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspActivate`; deactivated once. A block still
    // running keeps the stream's state until it completes.
    let stream = unsafe { Box::from_raw(stream) };
    // SAFETY: the connection outlives its streams.
    let dsp = unsafe { &*stream.dsp };
    *dsp.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    S_OK
}

/// `XDspCommand`'s scales over one channel's block: frame `i` is multiplied
/// by `begin + i * (end - begin) / frames` (both 1.0: unchanged).
fn ramp(channel: &mut [f32], [begin, end]: [f32; 2]) {
    if (begin, end) == (1.0, 1.0) || channel.is_empty() {
        return;
    }
    let step = (end - begin) / channel.len() as f32;
    for (i, sample) in channel.iter_mut().enumerate() {
        *sample *= begin + i as f32 * step;
    }
}

/// Ends a command: its output is written before `completed` says so.
fn complete(status: &Status, ticket: u32, result: HRESULT) {
    status.result.store(result, Ordering::Relaxed);
    // Release-pairs with title threads polling `completed` so the output
    // block and `result` are visible before `ticket` is observed.
    status.completed.store(ticket, Ordering::Release);
}

/// Queues the block on the stream's convolution thread, which completes it
/// once its output is written; other streams give silence at once.
pub extern "system" fn XDspSubmitCommand(stream: *mut Stream, command: *const Command, ticket: *mut u32) -> HRESULT {
    enginehook_telemetry::timed!(DSP_SUBMIT);
    if stream.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a stream from `XDspActivate`, the title's command; a shared
    // borrow avoids aliasing the `Status` block polled on other threads.
    let (shared, command) = unsafe { (&(*stream).shared, &*command) };
    let s: &Shared = shared;
    let mut last = s.submit.lock().unwrap_or_else(|e| e.into_inner());
    let next = last.wrapping_add(1);
    *last = next;
    s.status.submitted.store(next, Ordering::Release);
    let samples = s.frames * s.channels;
    match &s.convolution {
        Some(_) => {
            let input = (!command.output.is_null() && !command.input.is_null()).then(|| {
                // SAFETY: the title's input block holds one block of the stream.
                let given = unsafe { std::slice::from_raw_parts(command.input, samples) };
                let mut block = s.spare.lock().unwrap_or_else(|e| e.into_inner()).pop().unwrap_or_default();
                block.clear();
                if s.interleaved {
                    block.extend(given.iter().step_by(2));
                    block.extend(given.iter().skip(1).step_by(2));
                } else {
                    block.extend_from_slice(given);
                }
                block
            });
            let job = Job { stream: Arc::clone(shared), input, output: command.output, gains: command.gains, ticket: next };
            convolution_workers().send(s.key, job);
        }
        None => {
            if !command.output.is_null() {
                // SAFETY: the title's output buffer holds one block of the stream.
                unsafe { std::ptr::write_bytes(command.output, 0, samples) };
            }
            complete(&s.status, next, S_OK);
        }
    }
    drop(last);
    if !ticket.is_null() {
        // SAFETY: optional out parameter.
        unsafe { ticket.write(next) };
    }
    S_OK
}

/// Runs one convolution block on its thread and completes its command.
fn run(job: Job) {
    let Job { stream: s, input, output, gains, ticket } = job;
    let samples = s.frames * s.channels;
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        enginehook_telemetry::timed!(DSP_CONVOLVE);
        if output.is_null() {
            return;
        }
        // SAFETY: the title's output buffer holds one block of the stream
        // and is not touched until this block's ticket completes.
        let output = unsafe { std::slice::from_raw_parts_mut(output, samples) };
        let (Some(convolution), Some(input)) = (&s.convolution, input.as_deref()) else {
            output.fill(0.0);
            return;
        };
        let mut convolution = convolution.lock().unwrap_or_else(|e| e.into_inner());
        let Convolution { channels, out } = &mut *convolution;
        let frames = s.frames;
        for (c, convolver) in channels.iter_mut().enumerate() {
            let at = c * frames..(c + 1) * frames;
            convolver.process(&input[at.clone()], &mut out[at.clone()], GAIN);
            ramp(&mut out[at], gains);
        }
        if s.interleaved {
            let (left, right) = out.split_at(frames);
            for ((pair, &l), &r) in output.chunks_exact_mut(2).zip(left).zip(right) {
                pair[0] = l;
                pair[1] = r;
            }
        } else {
            output.copy_from_slice(out);
        }
    }));
    let result = if ran.is_ok() {
        S_OK
    } else {
        tracing::error!(ticket, "audio DSP: a convolution block panicked; its output is silence");
        if !output.is_null() {
            // SAFETY: as above.
            unsafe { std::ptr::write_bytes(output, 0, samples) };
        }
        E_FAIL
    };
    if let Some(block) = input {
        s.spare.lock().unwrap_or_else(|e| e.into_inner()).push(block);
    }
    complete(&s.status, ticket, result);
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dsp",
        dlls: &["chad.dll"],
        exports: vec![
            hle_export!(XDspConnectWithMaximumStreamLimit),
            hle_export!(XDspDisconnect),
            hle_export!(XDspActivate),
            hle_export!(XDspDeactivate),
            hle_export!(XDspSubmitCommand),
        ],
    }
}

/// Sizes and offsets as the console lays them out.
#[cfg(test)]
mod abi {
    use super::*;

    #[test]
    fn layouts_match_the_console() {
        assert_layout!(StreamDesc, 28, {
            kind: 0, options: 4, frames: 8, channels: 12, ir_floats: 16, ir: 20,
        });
        assert_layout!(Status, 16, { submitted: 0, completed: 4, reserved: 8, result: 12 });
        assert_layout!(Command, 32, { gains: 0, input: 8, output: 16, reserved: 24 });
    }
}
