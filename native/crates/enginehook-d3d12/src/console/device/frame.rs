use super::*;
use crate::fence::STALL_MS;

enginehook_telemetry::counters! {
    pub FRAME_BOUNDARY = "console/frame-boundary";
}

/// What runs once per presented frame: the frame boundary the console layer
/// sees is a **successful `PresentX`** (queue slot `0x100`,
/// `crate::console::queue`), which runs exactly once per presented frame.
///
/// The one implementer is the device owner: it retires what the GPU finished
/// (`ResourceBook::collect`) and publishes the memory gauge. It is registered
/// once ([`install_frame_boundary`]); a present before that has nothing to do.
///
/// **Why the present, not the flip wait.** The display wait
/// (`WaitFrameEventX(2)`) now waits the swap chain's latency object and proves
/// no particular frame; it also runs only once the history token of frame `N`
/// back is nonzero, so it skips the first frames. The present runs once per
/// frame, in queue order, after the frame's lists: the boundary fires there,
/// after the copy was submitted and `Present` answered. A refused present
/// stops before it.
pub trait FrameBoundary: Send + Sync {
    /// One frame was presented. Must not wait and must be O(work retired).
    fn frame_presented(&self);
}

static BOUNDARY: std::sync::OnceLock<Arc<dyn FrameBoundary>> = std::sync::OnceLock::new();

/// Registers the process's frame boundary observer. A second registration is
/// the named refusal `frame-boundary-second`: the first stays.
pub fn install_frame_boundary(boundary: Arc<dyn FrameBoundary>) -> std::result::Result<(), &'static str> {
    BOUNDARY.set(boundary).map_err(|_| "frame-boundary-second")
}

/// Notifies the observer of one presented frame (counted, even with no
/// observer). Called by the present slot only.
pub(crate) fn frame_presented() {
    enginehook_telemetry::count!(FRAME_BOUNDARY);
    enginehook_contract::progress::note(enginehook_contract::progress::Signal::Present);
    if let Some(boundary) = BOUNDARY.get() {
        boundary.frame_presented();
    }
}

/// The engine's frame-history depth: 16 records of 0x90 bytes, indexed by the
/// engine frame id `& 0xF` (the token store). The frame host's generation
/// history uses the same depth.
pub const FRAME_HISTORY: u32 = 16;

/// The submit-side frame clock the token producer opens a generation on.
///
/// The one implementer is the adapter's owner clock over the device owner's
/// [`crate::frame::FrameHost`] (`FrameHost::token_opened`). It is registered
/// once ([`install_frame_clock`]); a token produced without it is the named
/// stop `frame-clock-missing`, never an unbound frame.
pub trait FrameClock: Send + Sync {
    /// The engine opened the frame bound to `token`; `depth` is
    /// [`FRAME_HISTORY`]. A refusal answers the frame host's own name.
    fn token_opened(&self, depth: u32, token: u64) -> std::result::Result<(), &'static str>;
}

static CLOCK: std::sync::OnceLock<Arc<dyn FrameClock>> = std::sync::OnceLock::new();

/// Registers the process's frame clock. A second registration is the named
/// refusal `frame-clock-second`: the first stays.
pub fn install_frame_clock(clock: Arc<dyn FrameClock>) -> std::result::Result<(), &'static str> {
    CLOCK.set(clock).map_err(|_| "frame-clock-second")
}

/// The frame begin: binds the fresh `token` to a new frame-host generation
/// before any of the frame's batches reach `ExecuteCommandLists2X`.
fn open_frame(token: u64) -> std::result::Result<(), &'static str> {
    let Some(clock) = CLOCK.get() else {
        return Err("frame-clock-missing");
    };
    enginehook_telemetry::frame_begin();
    clock.token_opened(FRAME_HISTORY, token)
}

/// The engine's frame token counter: the origin wait answers the next value.
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(0);

/// A fresh nonzero frame token (the engine stores it in its history and in
/// every plane; the port reads it nowhere).
pub fn next_frame_token() -> u64 {
    NEXT_TOKEN.fetch_add(1, Ordering::Relaxed) + 1
}

/// The documented `0x270 SetFrameIntervalX(0, interval_us, period, 0)` shape.
/// A documented call is a counted no-op: the console period schedules display
/// vsync, which the swap chain replaces; the engine stores its present record
/// only after this returns `S_OK`.
pub fn frame_interval_shape(
    output: usize,
    interval_us: u32,
    period: u32,
    flags: u32,
) -> Result<()> {
    if output != 0 {
        return Err(unsupported(Step::Present, "frame-interval-output"));
    }
    if flags != 0 {
        return Err(unsupported(Step::Present, "frame-interval-flags"));
    }
    if interval_us == 0 {
        return Err(unsupported(Step::Present, "frame-interval-period"));
    }
    if !(2..=3).contains(&period) {
        return Err(unsupported(Step::Present, "frame-interval-period"));
    }
    Ok(())
}

/// `SetFrameIntervalX(output, interval_us, period, flags)`: a documented call
/// answers `S_OK` and does nothing (module doc above).
pub(super) extern "system" fn frame_interval(
    _this: This,
    output: usize,
    interval_us: u32,
    period: u32,
    flags: u32,
) -> HRESULT {
    if let Err(error) = frame_interval_shape(output, interval_us, period, flags) {
        count_refused();
        stop_error(&error, &[("slot", Value::Hex(0x270)), ("interval_us", interval_us.into()), ("period", period.into()), ("flags", Value::Hex(flags.into()))]);
    }
    count_applied();
    object::S_OK
}

/// The documented `0x278 ScheduleFrameEventX` shape: event 2 (the display
/// flip) with zero offset, ancillary and flags, and event 0 (the frame origin)
/// with the caller's computed pacing offset.
pub fn schedule_shape(event: u32, offset: u32, ancillary: usize, flags: u32) -> Result<()> {
    if ancillary != 0 || flags != 0 {
        return Err(unsupported(Step::Present, "frame-event-args"));
    }
    match event {
        2 if offset == 0 => Ok(()),
        0 => Ok(()),
        2 => Err(unsupported(Step::Present, "frame-event-args")),
        _ => Err(unsupported(Step::Present, "frame-event-kind")),
    }
}

/// The documented `0x280 WaitFrameEventX` shapes:
///
/// - `(0, 0, NULL, 2, &t)`: the per-frame token read (non-blocking, flags 2 =
///   "return the token even on timeout"); `*t` is 0.
/// - `(0, INFINITE, NULL, 0, &t)`: the blocking origin wait of pacing mode 2
///   (not reached in this build; the mode byte is constant 0), the same
///   producer.
/// - `(2, INFINITE, NULL, 0, &t)`: back-buffer reuse, with a nonzero history
///   token.
///
/// Every other shape is named.
pub fn wait_shape(
    event: u32,
    timeout_ms: u32,
    ancillary: usize,
    flags: u32,
    token: u64,
) -> Result<()> {
    if ancillary != 0 {
        return Err(unsupported(Step::Present, "frame-event-args"));
    }
    match (event, timeout_ms, flags) {
        (0, 0, 2) | (0, u32::MAX, 0) if token == 0 => Ok(()),
        (0, 0, 2) | (0, u32::MAX, 0) => Err(unsupported(Step::Present, "frame-event-origin-token")),
        (2, u32::MAX, 0) if token != 0 => Ok(()),
        (2, u32::MAX, 0) => Err(unsupported(Step::Present, "frame-event-token")),
        (0 | 2, _, 0 | 2) => Err(unsupported(Step::Present, "frame-event-timeout")),
        (0 | 2, _, _) => Err(unsupported(Step::Present, "frame-event-flags")),
        _ => Err(unsupported(Step::Present, "frame-event-kind")),
    }
}

/// The documented `0x288 GetFrameStatisticsX` arguments: a nonzero history
/// token and the title's type mask. A valid request still answers the
/// documented failure in the slot; the engine skips its timing report.
pub fn statistics_shape(token: u64, mask: u32) -> Result<()> {
    if token == 0 || mask != 0x11100 {
        return Err(unsupported(Step::Present, "frame-statistics-args"));
    }
    Ok(())
}

pub(super) extern "system" fn schedule_frame_event(
    _this: This,
    event: u32,
    offset: u32,
    ancillary: usize,
    flags: u32,
) -> HRESULT {
    if let Err(error) = schedule_shape(event, offset, ancillary, flags) {
        count_refused();
        stop_error(&error, &[("slot", Value::Hex(0x278)), ("event", event.into()), ("offset", offset.into()), ("flags", Value::Hex(flags.into()))]);
    }
    count_applied();
    object::S_OK
}

/// See [`wait_frame_body`].
pub(super) extern "system" fn wait_frame_event(
    _this: This,
    event: u32,
    timeout_ms: u32,
    ancillary: usize,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    // A panic must not cross the `extern "system"` face; the body is the same
    // function in safe Rust, which the tests call directly.
    wait_frame_body(event, timeout_ms, ancillary, flags, token)
}

/// [`wait_frame_event`]'s body.
///
/// **Event 0 produces** the frame token: a fresh nonzero value is written to
/// `*token`, nothing blocks. **Event 2 waits** the swap chain's frame-latency
/// object (max latency 2): the PC form of "the display target written N frames ago
/// is off screen". `*token` is left unchanged. No present lane registered is
/// `present-lane-missing`. A healthy wait is one frame. A longer one goes on as
/// long as the direct queue's fence moves; still for [`STALL_MS`] of awake time it
/// is `frame-event-latency-timeout`: a hung card, or a present that was skipped
/// and leaves the object unsignalled for good.
pub(super) fn wait_frame_body(
    event: u32,
    timeout_ms: u32,
    ancillary: usize,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    let Some(token) = (unsafe { token.as_mut() }) else {
        count_refused();
        stop("frame-event-token");
    };
    if let Err(error) = wait_shape(event, timeout_ms, ancillary, flags, *token) {
        count_refused();
        stop_error(&error, &[("slot", Value::Hex(0x280)), ("event", event.into()), ("timeout_ms", timeout_ms.into()), ("flags", Value::Hex(flags.into())), ("token", (*token).into())]);
    }
    if event == 0 {
        // The frame begin: the engine opens the frame's submissions with this
        // token. The generation is
        // bound before the token is handed back, so the frame's first batch
        // always finds it.
        let fresh = next_frame_token();
        if let Err(shape) = open_frame(fresh) {
            count_refused();
            stop(shape);
        }
        *token = fresh;
        count_applied();
        return object::S_OK;
    }
    let Some(lane) = crate::present::lane::installed() else {
        count_refused();
        stop("present-lane-missing");
    };
    // Listed for the stall report while it blocks (no completed value: the
    // waitable is a semaphore a probe would consume).
    let _waiting = enginehook_contract::progress::waiting("swap-chain-waitable", 0, lane.waitable().0 as usize, None);
    match lane.wait_latency(STALL_MS) {
        Ok(()) => {
            count_applied();
            object::S_OK
        }
        Err(why) if why.is_device_lost() => {
            // A removed device never shows the frame: not a stalled present.
            count_refused();
            stop("frame-event-device-lost");
        }
        Err(why) if why.is_timeout() => {
            // Every frame's present releases the waitable; a skipped present
            // exhausts it and the wait would hang the process silently. Never
            // continue past the timeout.
            count_refused();
            let (completed, submitted) = lane.stall_view();
            crate::measure::gpu_trail::log("frame-event-latency-timeout");
            let missing = Value::Name("unreadable");
            stop_with(
                "frame-event-latency-timeout",
                &[
                    ("frame_token", (*token).into()),
                    ("fence_still_ms", STALL_MS.into()),
                    ("swap_chain_latency", crate::present::swapchain::MAX_FRAME_LATENCY.into()),
                    ("last_present_value", submitted.map_or(missing, Value::from)),
                    ("fence_completed", completed.map_or(missing, Value::from)),
                ],
            );
        }
        Err(why) => {
            count_refused();
            let shown: &dyn std::fmt::Display = &why;
            stop_with("frame-event-wait", &[("detail", shown.into())]);
        }
    }
}

/// `GetFrameStatisticsX(token, mask, count, stats)`, the one caller is the engine's
/// frame-fence step, mask `0x11100`, count 6.
///
/// An **expected decline**: on success that step walks the 0x38-byte records and,
/// for event `0x1000` / `0x10000`, calls an engine function with kind 9 / 10, which
/// only stores the record's `+0x18` timestamp into frame-history slot 14 / 15
/// (`+0x70` / `+0x78` of the 0x90-byte record). Kind 10 has no other writer. A
/// failed call skips the whole loop (`test eax,eax`): the slot stays 0, the sleep
/// target is in the past and the render thread does not wait on the console's
/// display clock. That is the PC contract: the swap chain's latency wait owns
/// pacing (VRR, tearing), and a zero-filled or swap-chain-derived "success" would
/// add a second, console-shaped pacer. Nothing else reads the statistics.
///
/// A malformed call (null out, unknown token or mask) still stops by name.
pub(super) extern "system" fn frame_statistics(
    _this: This,
    token: u64,
    mask: u32,
    count: *mut u32,
    stats: *mut u8,
) -> HRESULT {
    if count.is_null() || stats.is_null() {
        count_refused();
        stop("frame-statistics-args");
    }
    if let Err(error) = statistics_shape(token, mask) {
        count_refused();
        stop_error(&error, &[("slot", Value::Hex(0x288)), ("token", token.into()), ("mask", Value::Hex(mask.into()))]);
    }
    count_refused();
    // Asked every frame: log once, the counter carries the rate.
    enginehook_telemetry::once! {
        tracing::info!(
            seam = "console/device",
            shape = "frame-statistics-declined",
            "console device: expected decline of GetFrameStatisticsX; the title skips its \
             console flip-time sleep and the swap chain owns pacing (logged once)"
        );
    }
    DXGI_ERROR_UNSUPPORTED.0
}
