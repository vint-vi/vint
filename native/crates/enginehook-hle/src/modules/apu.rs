//! The console's audio decoder (`xapu.dll`): Opus packets in, float PCM out,
//! and its sample-rate converter (Opus decoded then converted, or float PCM
//! converted), driven by a pitch that ramps toward a target.
//!
//! A title connects once for one kind of processing, gets a block of memory
//! for its packets and output, and then queues per-stream commands
//! (activate, process, reset, deactivate) and dequeues one result per
//! command; the order of results is the order of commands.
//!
//! Like the console's decoder, which works beside the title's CPU, commands
//! run on our decoder threads ([`workers`]): the title's mixer thread queues
//! a packet and comes back for its result, which is "pending" until it has
//! really been decoded. A stream's commands always go to the same thread, in
//! order; results come out in command order across streams, each only once
//! its own command has run.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::alloc::Layout;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

mod stream;
pub(crate) mod workers;
#[cfg(test)]
mod tests;

use stream::Stream;
use workers::Workers;

enginehook_telemetry::counters! {
    pub(crate) APU_ENQUEUE = "apu/enqueue";
    pub(crate) OPUS_DECODE = "apu/opus-decode";
}

const E_NOTIMPL: HRESULT = 0x8000_4001_u32 as i32;
const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
const QUEUE_FULL: HRESULT = 0x8AC8_1000_u32 as i32;
/// No result yet, which titles poll for.
pub(crate) const PENDING_RESULTS: HRESULT = 0x8AC8_1001_u32 as i32;
const INVALID_COMMAND: HRESULT = 0x8AC8_1002_u32 as i32;
const INVALID_STREAM: HRESULT = 0x8AC8_1003_u32 as i32;
const ALREADY_ACTIVE: HRESULT = 0x8AC8_1005_u32 as i32;
const BAD_PACKET: HRESULT = 0x8AC8_1008_u32 as i32;

/// Processing kinds (`XApuProcessType`): plain Opus decode, Opus decoded then
/// converted, and the title's float PCM converted.
const DECODE_OPUS: u32 = 1;
const DECODE_CONVERT_OPUS: u32 = 2;
const CONVERT_PCM: u32 = 3;

/// Command kinds (`CommandId::kind`).
const ACTIVATE: u32 = 1;
const DEACTIVATE: u32 = 2;
const PROCESS: u32 = 3;
const NOTIFY: u32 = 4;
const RESET: u32 = 5;

/// Command options: signal the connection's event when the result is ready;
/// give out converted frames without waiting for a whole output; (with a
/// reset) reset the decoder only.
const SIGNAL: u32 = 1;
const FLUSH: u32 = 2;
const RESET_DECODER: u32 = 4;
/// Connect options.
const DEINTERLEAVED_INPUT: u32 = 2;
const DEINTERLEAVED_OUTPUT: u32 = 4;
const RESULT_EVENT: u32 = 8;

#[repr(C)]
pub struct ConnectInput {
    process: u32,
    streams: u32,
    commands_per_stream: u32,
    memory: u32,
    frames_per_output: u32,
    options: u32,
}

#[repr(C)]
pub struct ConnectOutput {
    memory: *mut c_void,
    result_event: HANDLE,
}

/// What every command starts with, and what its result echoes.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct CommandId {
    kind: u32,
    stream: u32,
    sequence: u32,
    options: u32,
    context: u64,
}

#[repr(C, packed)]
struct Activate {
    id: CommandId,
    channels: u32,
    init_length: u32,
    init: *const c_void,
    start_pitch: f32,
    processing_length: u32,
    processing: *mut c_void,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Process {
    id: CommandId,
    pitch_ramp: f32,
    target_pitch: f32,
    first_frame: u32,
    frame_count: u32,
    input_length: u32,
    input: *const u8,
    output_length: u32,
    output: *mut u8,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct ApuResult {
    id: CommandId,
    state: u32,
    state_data: u64,
    usec: u64,
    error: HRESULT,
    frames: u32,
    output_length: u32,
    output: *mut u8,
    pitch: f32,
    input_length: u32,
    input: *const u8,
}

// SAFETY: the raw pointers are title addresses carried through, never
// dereferenced after the result is made.
unsafe impl Send for ApuResult {}
// SAFETY: as above; a published result is only copied out.
unsafe impl Sync for ApuResult {}

/// The title's handle: the queue of results, and what the decoder threads
/// share with it.
pub struct Connection {
    shared: Arc<Shared>,
    per_stream: u32,
    workers: &'static Workers<Job>,
    state: Mutex<State>,
}

/// What a connection's commands share with the decoder threads. It lives
/// until the last of them has run, so a command still decoding at
/// disconnect writes into memory that is still there.
struct Shared {
    memory: *mut u8,
    layout: Layout,
    /// The result event, null for none.
    event: HANDLE,
    options: u32,
    /// `XApuProcessType`, and the frames of each converted output.
    process: u32,
    chunk: usize,
    /// One stream per connection slot; a stream's commands run on one
    /// thread in order, so its lock is never waited for.
    streams: Vec<Mutex<Option<Stream>>>,
    /// Results asked to signal the event that are published and not yet
    /// dequeued (see [`run`]).
    signalled: AtomicU32,
}

// SAFETY: `memory` and `event` are ours, freed only in `Drop`; the title's
// buffers are reached only through the commands that carry them.
unsafe impl Send for Shared {}
// SAFETY: as above; streams are behind their locks.
unsafe impl Sync for Shared {}

impl Drop for Shared {
    fn drop(&mut self) {
        if !self.event.is_null() {
            // SAFETY: our event; no command is left to signal it.
            unsafe { CloseHandle(self.event) };
        }
        // SAFETY: allocated in `XApuConnect` with this layout.
        unsafe { std::alloc::dealloc(self.memory, self.layout) };
    }
}

struct State {
    /// Results not yet dequeued, per stream.
    queued: Vec<u32>,
    /// In command order; each is published by its decoder thread.
    results: VecDeque<Arc<Slot>>,
    commands: u32,
    dequeued: u32,
}

/// One command's result, set once its command has run.
struct Slot {
    result: OnceLock<ApuResult>,
    signal: bool,
}

impl Slot {
    fn ready(&self) -> Option<&ApuResult> {
        self.result.get()
    }
}

fn lock(c: &Connection) -> std::sync::MutexGuard<'_, State> {
    c.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// A command as a decoder thread runs it.
enum Command {
    Activate { channels: u32, start_pitch: f32 },
    Deactivate,
    Reset { decoder_only: bool },
    Notify,
    Process(Process),
}

struct Job {
    shared: Arc<Shared>,
    stream: usize,
    command: Command,
    result: ApuResult,
    slot: Arc<Slot>,
}

// SAFETY: a process command's pointers are title buffers the title keeps
// until it has dequeued the result.
unsafe impl Send for Job {}

/// The process-wide decoder threads.
fn decoder_workers() -> &'static Workers<Job> {
    static WORKERS: OnceLock<Workers<Job>> = OnceLock::new();
    WORKERS.get_or_init(|| Workers::spawn("apu", workers::opus_threads(), run))
}

pub extern "system" fn XApuConnect(
    input: *const ConnectInput,
    output: *mut ConnectOutput,
    handle: *mut *mut Connection,
) -> HRESULT {
    connect(input, output, handle, decoder_workers())
}

fn connect(
    input: *const ConnectInput,
    output: *mut ConnectOutput,
    handle: *mut *mut Connection,
    workers: &'static Workers<Job>,
) -> HRESULT {
    if input.is_null() || output.is_null() || handle.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null.
    let input = unsafe { &*input };
    if !(1..=500).contains(&input.streams)
        || !(1..=16).contains(&input.commands_per_stream)
        || input.memory == 0
    {
        return E_INVALIDARG;
    }
    // Converted outputs come in one of these sizes; decoding alone has none.
    match (input.process, input.frames_per_output) {
        (DECODE_OPUS, 0) => {}
        (DECODE_CONVERT_OPUS | CONVERT_PCM, 256 | 480 | 512 | 960 | 1024) => {}
        (DECODE_OPUS | DECODE_CONVERT_OPUS | CONVERT_PCM, _) => return E_INVALIDARG,
        (process, _) => {
            tracing::warn!(process, "audio decoder: unknown processing kind");
            return E_NOTIMPL;
        }
    }
    let Ok(layout) = Layout::from_size_align(input.memory as usize, 16) else {
        return E_INVALIDARG;
    };
    // SAFETY: non-zero size.
    let memory = unsafe { std::alloc::alloc_zeroed(layout) };
    if memory.is_null() {
        return E_OUTOFMEMORY;
    }
    let event = if input.options & RESULT_EVENT != 0 {
        // SAFETY: plain auto-reset event, no name.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if event.is_null() {
            // SAFETY: allocated above with `layout`.
            unsafe { std::alloc::dealloc(memory, layout) };
            return E_OUTOFMEMORY;
        }
        event
    } else {
        std::ptr::null_mut()
    };
    let streams = input.streams as usize;
    tracing::info!(
        streams,
        process = input.process,
        memory = input.memory,
        options = input.options,
        threads = workers.threads(),
        "audio decoder connected"
    );
    let connection = Box::new(Connection {
        shared: Arc::new(Shared {
            memory,
            layout,
            event,
            options: input.options,
            process: input.process,
            chunk: input.frames_per_output as usize,
            streams: (0..streams).map(|_| Mutex::new(None)).collect(),
            signalled: AtomicU32::new(0),
        }),
        per_stream: input.commands_per_stream,
        workers,
        state: Mutex::new(State { queued: vec![0; streams], results: VecDeque::new(), commands: 0, dequeued: 0 }),
    });
    // SAFETY: checked non-null.
    unsafe {
        output.write(ConnectOutput { memory: memory.cast(), result_event: event });
        handle.write(Box::into_raw(connection));
    }
    S_OK
}

pub extern "system" fn XApuDisconnect(handle: *mut Connection) -> HRESULT {
    if handle.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XApuConnect`; disconnected once. The memory and the
    // event go with the last command still running (`Shared`).
    drop(unsafe { Box::from_raw(handle) });
    S_OK
}

/// Queues one command for its stream's decoder thread. Its result is
/// pending until that thread has run it.
pub extern "system" fn XApuEnqueueCommand(
    handle: *mut Connection,
    command: *const CommandId,
    total: *mut u32,
) -> HRESULT {
    enginehook_telemetry::timed!(APU_ENQUEUE);
    if handle.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a connection from `XApuConnect`; every command starts with an id.
    let (connection, id) = unsafe { (&*handle, command.read_unaligned()) };
    let stream = id.stream as usize;
    let mut state = lock(connection);
    if stream >= state.queued.len() {
        return INVALID_STREAM;
    }
    if state.queued[stream] >= connection.per_stream {
        return QUEUE_FULL;
    }
    let decoded = match id.kind {
        ACTIVATE => {
            // SAFETY: an activate command is this struct.
            let activate = unsafe { command.cast::<Activate>().read_unaligned() };
            Command::Activate { channels: activate.channels, start_pitch: activate.start_pitch }
        }
        DEACTIVATE => Command::Deactivate,
        RESET => Command::Reset { decoder_only: id.options & RESET_DECODER != 0 },
        NOTIFY => Command::Notify,
        // SAFETY: a process command is this struct.
        PROCESS => Command::Process(unsafe { command.cast::<Process>().read_unaligned() }),
        _ => return INVALID_COMMAND,
    };
    let slot = Arc::new(Slot { result: OnceLock::new(), signal: id.options & SIGNAL != 0 });
    let result = ApuResult {
        id,
        state: 0,
        state_data: 0,
        usec: 0,
        error: S_OK,
        frames: 0,
        output_length: 0,
        output: std::ptr::null_mut(),
        pitch: 1.0,
        input_length: 0,
        input: std::ptr::null(),
    };
    state.queued[stream] += 1;
    state.commands = state.commands.wrapping_add(1);
    state.results.push_back(slot.clone());
    if !total.is_null() {
        // SAFETY: optional out parameter.
        unsafe { total.write(state.commands) };
    }
    // Sent under the queue lock: two threads queueing for one stream keep
    // their order on its decoder thread too.
    let job = Job { shared: connection.shared.clone(), stream, command: decoded, result, slot };
    connection.workers.send(stream, job);
    S_OK
}

/// Runs one command on a decoder thread and publishes its result.
fn run(job: Job) {
    let Job { shared, stream, command, result, slot } = job;
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(&shared, stream, command, result)));
    let result = ran.unwrap_or_else(|_| {
        tracing::error!(stream, "audio decoder: a command panicked; its stream is deactivated");
        *shared.streams[stream].lock().unwrap_or_else(|e| e.into_inner()) = None;
        ApuResult { error: E_FAIL, ..result }
    });
    report(&result.id, shared.process, &result);
    if slot.signal {
        shared.signalled.fetch_add(1, Ordering::AcqRel);
    }
    // The result is complete before the title can see it.
    let _ = slot.result.set(result);
    // Results come out in command order, so a signalled result may wait
    // behind one still running on another thread: the event is set again
    // when any command completes while a signalled result is not dequeued,
    // so the title is never left waiting for a wake that already came.
    if !shared.event.is_null() && (slot.signal || shared.signalled.load(Ordering::Acquire) != 0) {
        // SAFETY: our event, closed only when the last command has run.
        unsafe { SetEvent(shared.event) };
    }
}

fn execute(shared: &Shared, stream: usize, command: Command, mut result: ApuResult) -> ApuResult {
    let mut slot = shared.streams[stream].lock().unwrap_or_else(|e| e.into_inner());
    match command {
        Command::Activate { channels, start_pitch } => {
            tracing::debug!(stream, channels, process = shared.process, "audio stream activated");
            result.error = if slot.is_some() {
                ALREADY_ACTIVE
            } else if let Some(s) = Stream::new(shared.process, channels, start_pitch) {
                *slot = Some(s);
                S_OK
            } else {
                tracing::warn!(stream, channels, process = shared.process, "audio decoder: a stream of these channels is not taken");
                E_INVALIDARG
            };
        }
        Command::Deactivate => {
            *slot = None;
            #[cfg(feature = "diagnostics")]
            opus_log(shared, stream, None);
        }
        Command::Reset { decoder_only } => {
            if let Some(s) = slot.as_mut() {
                s.reset(decoder_only);
            }
        }
        Command::Notify => {}
        Command::Process(command) => {
            match slot.as_mut() {
                Some(s) if !s.converts() => match s.decoder.as_mut() {
                    Some(d) => stream::process(d, shared.options, &command, &mut result),
                    None => result.error = INVALID_STREAM,
                },
                Some(s) => s.convert(shared.options, shared.chunk, &command, &mut result),
                None => result.error = INVALID_STREAM,
            }
            #[cfg(feature = "diagnostics")]
            opus_log(shared, stream, Some(result.frames));
        }
    }
    result
}

/// The first commands of each outcome are logged (music silent while voices
/// and effects play, with nothing in the log): the first packet decoded, and
/// the first 16 refused with what they were.
fn report(id: &CommandId, process: u32, result: &ApuResult) {
    use std::sync::atomic::AtomicBool;
    static DECODED: AtomicBool = AtomicBool::new(false);
    static REFUSED: AtomicU32 = AtomicU32::new(0);
    let (kind, stream, error) = (id.kind, id.stream, result.error);
    let (frames, bytes, input) = (result.frames, result.input_length, result.input);
    if error == S_OK {
        if kind == PROCESS && frames > 0 && !DECODED.swap(true, Ordering::Relaxed) {
            tracing::info!(process, frames, bytes, "audio decoder: first packet decoded");
        }
        return;
    }
    if REFUSED.fetch_add(1, Ordering::Relaxed) >= 16 {
        return;
    }
    let head: &[u8] = if input.is_null() || bytes == 0 {
        &[]
    } else {
        // SAFETY: the title's input in its connection memory, as decoded above.
        unsafe { std::slice::from_raw_parts(input, (bytes as usize).min(8)) }
    };
    tracing::warn!(
        kind,
        stream,
        process,
        error = format_args!("{error:#x}"),
        bytes,
        head = format_args!("{head:02x?}"),
        "audio decoder: command refused (the first 16 are logged)"
    );
}

/// The voice log (`audio::voice_log_ms`): every so many ms, a line per
/// active stream with the frames decoded for it since it was activated
/// (`None`: deactivated).
#[cfg(feature = "diagnostics")]
fn opus_log(connection: *const Shared, stream: usize, frames: Option<u32>) {
    use std::collections::BTreeMap;
    use std::time::Instant;
    type Log = (Option<Instant>, BTreeMap<(usize, usize), u64>);
    static LOG: Mutex<Log> = Mutex::new((None, BTreeMap::new()));
    let Some(ms) = super::audio::voice_log_ms() else {
        return;
    };
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let key = (connection as usize, stream);
    let Some(frames) = frames else {
        log.1.remove(&key);
        return;
    };
    *log.1.entry(key).or_default() += u64::from(frames);
    if log.0.is_some_and(|t| t.elapsed().as_millis() < ms) {
        return;
    }
    log.0 = Some(Instant::now());
    for (&(connection, stream), &frames) in &log.1 {
        tracing::info!(connection = format_args!("{connection:#x}"), stream, frames, "Opus stream position");
    }
}

/// The oldest result, once its command has run; results go in command order.
pub extern "system" fn XApuDequeueResult(handle: *mut Connection, out: *mut ApuResult) -> HRESULT {
    if handle.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a connection from `XApuConnect`.
    let connection = unsafe { &*handle };
    let mut state = lock(connection);
    let Some(&result) = state.results.front().and_then(|s| s.ready()) else {
        return PENDING_RESULTS;
    };
    let slot = state.results.pop_front().expect("front result checked above");
    if slot.signal {
        connection.shared.signalled.fetch_sub(1, Ordering::AcqRel);
    }
    let stream = result.id.stream as usize;
    state.queued[stream] -= 1;
    state.dequeued = state.dequeued.wrapping_add(1);
    // SAFETY: the title passes room for one result.
    unsafe { out.write_unaligned(result) };
    S_OK
}

/// The results that can be dequeued now (in order, the ones run first).
pub extern "system" fn XApuGetResultCount(handle: *mut Connection, total: *mut u32) -> u32 {
    if handle.is_null() {
        return 0;
    }
    // SAFETY: a connection from `XApuConnect`.
    let state = lock(unsafe { &*handle });
    if !total.is_null() {
        // SAFETY: optional out parameter.
        unsafe { total.write(state.dequeued) };
    }
    state.results.iter().take_while(|s| s.ready().is_some()).count() as u32
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "apu",
        dlls: &["xapu.dll"],
        exports: vec![
            hle_export!(XApuConnect),
            hle_export!(XApuDisconnect),
            hle_export!(XApuEnqueueCommand),
            hle_export!(XApuDequeueResult),
            hle_export!(XApuGetResultCount),
        ],
    }
}

/// Sizes and offsets as the console lays them out.
#[cfg(test)]
mod abi {
    use super::*;

    #[test]
    fn layouts_match_the_console() {
        assert_layout!(ConnectInput, 24, {
            process: 0, streams: 4, commands_per_stream: 8, memory: 12, frames_per_output: 16, options: 20,
        });
        assert_layout!(ConnectOutput, 16, { memory: 0, result_event: 8 });
        assert_layout!(CommandId, 24, { kind: 0, stream: 4, sequence: 8, options: 12, context: 16 });
        assert_layout!(Activate, 56, {
            id: 0, channels: 24, init_length: 28, init: 32, start_pitch: 40, processing_length: 44,
            processing: 48,
        });
        assert_layout!(Process, 64, {
            id: 0, pitch_ramp: 24, target_pitch: 28, first_frame: 32, frame_count: 36,
            input_length: 40, input: 44, output_length: 52, output: 56,
        });
        assert_layout!(ApuResult, 80, {
            id: 0, state: 24, state_data: 28, usec: 36, error: 44, frames: 48, output_length: 52,
            output: 56, pitch: 64, input_length: 68, input: 72,
        });
    }
}
