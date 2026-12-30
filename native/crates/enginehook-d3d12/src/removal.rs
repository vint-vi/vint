//! The device removal, named in every build.
//!
//! A host call that returns `void` (a view, sampler or constant-buffer view
//! create) and that the runtime rejects removes the device with
//! `DXGI_ERROR_INVALID_CALL` and reports nothing to its caller; so does a
//! list executed after a failed `Close`. The first call that sees the removal
//! (often a placed create or a fence read much later) is not its cause.
//!
//! This module keeps, in a few relaxed atomics, the last submission (queue
//! kind, queue, first list, list count, sequence), the last upload batch
//! value and, per creating thread, the last view create (kind, resource,
//! format, dimension) and that thread's view count. A watcher thread blocks
//! on a fence event at `u64::MAX` (a removed device signals every fence
//! there) and logs the removal reason with those values the moment the
//! removal happens, once. The fence is the fact: the runtime can still answer
//! "no reason" at that moment, so the watcher asks again for a while
//! ([`settle`]) and then writes the lines without one. Every detection point
//! ([`report`]) logs the same line if the watcher has not yet, and the crash
//! report of the title asks for them too ([`crash_lines`]): it ends itself
//! with a breakpoint when it reads such a fence. Cost on the hot paths: two or three
//! relaxed stores per submission; per view create three plain stores to the
//! calling thread's own cache line (no shared line, no locked add: the
//! title's descriptor workers create views concurrently); nothing per bind
//! or per draw.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence};
use windows::core::{HRESULT, Interface};

/// What the last view create was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ViewKind {
    Srv = 1,
    Uav = 2,
    Rtv = 3,
    Dsv = 4,
    Cbv = 5,
}

impl ViewKind {
    const fn name(code: u64) -> &'static str {
        match code {
            1 => "srv",
            2 => "uav",
            3 => "rtv",
            4 => "dsv",
            5 => "cbv",
            _ => "none",
        }
    }
}

static SUBMISSIONS: AtomicU64 = AtomicU64::new(0);
static SUBMIT_QUEUE: AtomicUsize = AtomicUsize::new(0);
static SUBMIT_LIST: AtomicUsize = AtomicUsize::new(0);
/// `lists << 8 | queue kind (D3D12_COMMAND_LIST_TYPE)`.
static SUBMIT_SHAPE: AtomicU64 = AtomicU64::new(0);
static UPLOAD_BATCH: AtomicU64 = AtomicU64::new(0);
/// One creating thread's view record, alone on its cache line.
#[repr(align(64))]
struct ViewRecord {
    /// Views this thread created (single writer: load + store, no lock).
    views: AtomicU64,
    /// The resource (or, for a CBV, the buffer location) of its last view.
    target: AtomicUsize,
    /// `kind << 48 | dimension << 32 | format`.
    shape: AtomicU64,
}

/// Records the view-creating threads take in arrival order; a thread past
/// the last shares a record (counts may then undercount: diagnostics only).
const VIEW_RECORDS: usize = 64;
static RECORDS: [ViewRecord; VIEW_RECORDS] = [const {
    ViewRecord { views: AtomicU64::new(0), target: AtomicUsize::new(0), shape: AtomicU64::new(0) }
}; VIEW_RECORDS];
static NEXT_RECORD: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// This thread's record index, `usize::MAX` before its first view.
    static RECORD: Cell<usize> = const { Cell::new(usize::MAX) };
}

#[cold]
fn take_record() -> usize {
    let index = NEXT_RECORD.fetch_add(1, Ordering::Relaxed).min(VIEW_RECORDS - 1);
    RECORD.set(index);
    index
}

/// The first device opened, for [`stop_lines`].
struct Watched(ID3D12Device);
// SAFETY: a free-threaded D3D12 interface; only its removal reason is read.
unsafe impl Send for Watched {}
// SAFETY: as above.
unsafe impl Sync for Watched {}
static WATCHED: std::sync::OnceLock<Watched> = std::sync::OnceLock::new();

/// The watcher's fence: nothing signals it, so it reads `u64::MAX` once the
/// device is removed, whatever the removal reason says at that moment.
struct WatchedFence(ID3D12Fence);
// SAFETY: a free-threaded D3D12 interface; only its completed value is read.
unsafe impl Send for WatchedFence {}
// SAFETY: as above.
unsafe impl Sync for WatchedFence {}
static FENCE: std::sync::OnceLock<WatchedFence> = std::sync::OnceLock::new();

/// How often and how far apart a removed device is asked for its reason: one
/// second in all, on a thread that has nothing else left to do.
const ASKS: u32 = 100;
const ASK_AGAIN: std::time::Duration = std::time::Duration::from_millis(10);

/// The first reason `ask` gives in `asks` tries, 0 when it never gives one.
fn settle(mut ask: impl FnMut() -> i32, asks: u32, pause: std::time::Duration) -> i32 {
    for left in (0..asks).rev() {
        let reason = ask();
        if reason != 0 {
            return reason;
        }
        if left != 0 {
            std::thread::sleep(pause);
        }
    }
    0
}

/// The reason of the watched device's removal, `Some(0)` when it is removed
/// and gives none; `None` while it lives.
#[cold]
fn removed() -> Option<i32> {
    let device = &WATCHED.get()?.0;
    let now = reason(device);
    if now != 0 {
        return Some(now);
    }
    // SAFETY: a live fence; reads only.
    let signalled = FENCE.get().is_some_and(|fence| unsafe { fence.0.GetCompletedValue() } == u64::MAX);
    signalled.then(|| settle(|| reason(device), ASKS, ASK_AGAIN))
}

/// A removal reason as every line words it.
fn reason_text(reason: i32) -> String {
    if reason == 0 {
        return "none-given (every fence reads as removed)".to_owned();
    }
    format!("{:#x}:{}", reason as u32, enginehook_contract::refusal::hresult_name(reason))
}

/// Appends the removal and the GPU trail to a stop's own lines, when the
/// device is removed: the stop block then names the pass by itself, whichever
/// thread stopped first. Nothing on a live device.
#[cold]
pub(crate) fn stop_lines(out: &mut String) {
    use std::fmt::Write as _;
    let Some(reason) = removed() else { return };
    let _ = writeln!(out, "device removed reason={}", reason_text(reason));
    out.push_str(&crate::console::queue::ledger::report());
    crate::measure::gpu_trail::write_detail(out);
}

/// [`stop_lines`] for a crash of the title's own, with the memory figures and
/// the page fault where the build records one. Nothing on a live device.
#[cold]
pub(crate) fn crash_lines(out: &mut String) {
    let before = out.len();
    stop_lines(out);
    if out.len() == before {
        return;
    }
    out.push_str(&crate::machine::memory::memory_watch::report());
    out.push('\n');
    crate::present::late::report(out);
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    out.push_str(&crate::measure::dred::report_once());
}

/// The lines on memory given back in the last so many milliseconds.
type GivenBack = fn(u64) -> Vec<String>;
static GIVEN_BACK: std::sync::OnceLock<GivenBack> = std::sync::OnceLock::new();
/// How long before the last presented frame those lines begin.
const GIVEN_BACK_MS: u64 = 2_000;

/// Registers who tells what memory was given back (the adapter owns the book).
pub fn set_given_back(report: GivenBack) {
    let _ = GIVEN_BACK.set(report);
}

static REPORTED: AtomicBool = AtomicBool::new(false);

/// Whether the watched device is known to be lost; asks neither the device nor
/// the card.
pub(crate) fn lost() -> bool {
    // SAFETY: a live fence; reads only.
    REPORTED.load(Ordering::Acquire) || FENCE.get().is_some_and(|fence| unsafe { fence.0.GetCompletedValue() } == u64::MAX)
}

/// Notes one `ExecuteCommandLists` on `queue` (a queue of `kind`).
#[inline]
pub(crate) fn submitted(queue: &ID3D12CommandQueue, kind: i32, lists: &[Option<ID3D12CommandList>]) {
    let first = lists.first().and_then(Option::as_ref).map_or(0, |l| l.as_raw() as usize);
    SUBMIT_QUEUE.store(queue.as_raw() as usize, Ordering::Relaxed);
    SUBMIT_LIST.store(first, Ordering::Relaxed);
    SUBMIT_SHAPE.store(((lists.len() as u64) << 8) | (kind as u64 & 0xFF), Ordering::Relaxed);
    SUBMISSIONS.fetch_add(1, Ordering::Relaxed);
}

/// Notes the upload batch value just executed and signalled.
#[inline]
pub(crate) fn upload_batch(value: u64) {
    UPLOAD_BATCH.store(value, Ordering::Relaxed);
}

/// Notes a view create the runtime is about to validate.
#[inline]
pub(crate) fn view(kind: ViewKind, target: usize, format: i32, dimension: i32) {
    let index = match RECORD.get() {
        usize::MAX => take_record(),
        index => index,
    };
    let record = &RECORDS[index];
    record.target.store(target, Ordering::Relaxed);
    record.shape.store(
        ((kind as u64) << 48) | ((dimension as u32 as u64 & 0xFFFF) << 32) | u64::from(format as u32),
        Ordering::Relaxed,
    );
    record.views.store(record.views.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
}

/// The device's removal reason (`GetDeviceRemovedReason`), 0 when it is alive.
pub fn reason(device: &ID3D12Device) -> i32 {
    // SAFETY: a live device; reads only.
    match unsafe { device.GetDeviceRemovedReason() } {
        Ok(()) => 0,
        Err(error) => error.code().0,
    }
}

/// At a point that saw the device removed (`at` names it): logs the
/// removal reason and the last submission, upload batch and view create,
/// once per process. Answers the reason (0: the device is alive, nothing
/// logged).
#[cold]
pub fn report(device: &ID3D12Device, at: &'static str) -> i32 {
    let reason = reason(device);
    if reason != 0 && !REPORTED.swap(true, Ordering::AcqRel) {
        log(reason, at);
    }
    reason
}

/// Whether a `Present` answer says the device is lost. A success code (an
/// occluded window, a mode change) never does, and another failure is a
/// refused present, not a loss.
pub(crate) fn present_lost(code: HRESULT) -> bool {
    use windows::Win32::Graphics::Dxgi::{
        DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    };
    [DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR]
        .contains(&code)
}

/// `Present` answered that the device is lost: writes the removal report
/// (if no other thread has) and stops as `device-lost`.
#[cold]
#[inline(never)]
#[track_caller]
pub(crate) fn stop_present_lost(queue: &ID3D12CommandQueue, code: HRESULT) -> ! {
    use enginehook_contract::refusal::{hresult, stop_with, Value};
    const CALL: &str = "IDXGISwapChain::Present";
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a live device child; `GetDevice` adds the reference the
    // returned interface releases.
    let _ = unsafe { queue.GetDevice(&mut device) };
    // `Present` has already said the device is gone, so the lines are written
    // even if the device gives no reason.
    let why = device.map_or(0, |device| settle(|| reason(&device), ASKS, ASK_AGAIN));
    if !REPORTED.swap(true, Ordering::AcqRel) {
        log(why, CALL);
    }
    let removal = if why == 0 { Value::Name("none-given") } else { hresult(why) };
    stop_with(
        "present",
        crate::resource::upload::DEVICE_LOST,
        &[("call", CALL.into()), ("returned", hresult(code.0)), ("reason", removal)],
    )
}

/// The state the graphics kernel left the device in, finer than the removal
/// reason: D3D12's extended data hands it on. `None`: a runtime without it.
#[cold]
fn device_state(device: &ID3D12Device) -> Option<i32> {
    use windows::Win32::Graphics::Direct3D12::ID3D12DeviceRemovedExtendedData2;
    let data = device.cast::<ID3D12DeviceRemovedExtendedData2>().ok()?;
    // SAFETY: a live interface; reads only.
    Some(unsafe { data.GetDeviceState() }.0)
}

/// D3D12 names 0, 3, 6 and 7. The others are the names the kernel's
/// `D3DKMT_DEVICEEXECUTION_STATE` has for the same numbers; whether the
/// runtime ever hands those on is not documented.
fn state_text(state: Option<i32>) -> String {
    let name = match state {
        None => return "device state: this runtime does not tell it".to_owned(),
        Some(0) => "unknown",
        Some(1) => "active",
        Some(2) => "reset",
        Some(3) => "hung",
        Some(4) => "stopped",
        Some(5) => "out of memory",
        Some(6) => "fault",
        Some(7) => "page fault",
        Some(_) => "a number without a name",
    };
    format!("device state {} ({name})", state.unwrap_or_default())
}

/// Whether the game had the window in front when the loss was seen.
#[cold]
fn in_front() -> &'static str {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut process = 0;
    // SAFETY: two questions about a window handle, answered with 0 when it is gone.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process)) };
    match process {
        0 => "no window is in front",
        own if own == std::process::id() => "the game is in front",
        _ => "another program is in front",
    }
}

/// Counts what happens again and again and says when to tell it: the first
/// time, then at every tenfold count, so thousands leave a handful of lines.
struct Tenfold(AtomicU64);

impl Tenfold {
    /// Counts one more; the count when it is one to tell.
    fn note(&self) -> Option<u64> {
        let count = self.0.fetch_add(1, Ordering::Relaxed) + 1;
        (10u64.pow(count.ilog10()) == count).then_some(count)
    }
}

/// A reader found the upload fence of a removed device (`why`: its refusal).
/// Every thread that uploads comes here until the process ends: 3,313 times
/// in two seconds of one log.
#[cold]
pub(crate) fn read_again(why: &'static str, reason: i32) {
    static READS: Tenfold = Tenfold(AtomicU64::new(0));
    if let Some(reads) = READS.note() {
        tracing::error!(why, reason = %reason_text(reason), reads, "the device was removed: the upload fence is still read (told at 1, 10, 100 and so on)");
    }
}

/// How long before the last presented frame the pipelines used for the first
/// time are told.
const FIRST_USED_MS: u64 = 3_000;

#[cold]
fn log(reason: i32, at: &'static str) {
    let shape = SUBMIT_SHAPE.load(Ordering::Relaxed);
    let threads = NEXT_RECORD.load(Ordering::Relaxed).min(VIEW_RECORDS);
    let views: u64 = RECORDS[..threads].iter().map(|r| r.views.load(Ordering::Relaxed)).sum();
    tracing::error!(
        at,
        reason = %reason_text(reason),
        submissions = SUBMISSIONS.load(Ordering::Relaxed),
        last_queue = format_args!("{:#x}", SUBMIT_QUEUE.load(Ordering::Relaxed)),
        last_queue_kind = shape & 0xFF,
        last_lists = shape >> 8,
        last_first_list = format_args!("{:#x}", SUBMIT_LIST.load(Ordering::Relaxed)),
        last_upload_batch = UPLOAD_BATCH.load(Ordering::Relaxed),
        views,
        since_last_present_ms = crate::present::lane::title_fps::since_last_ms(),
        "the device was removed: `at` is the call that noticed it first. These are the last works handed to the runtime; the GPU trail lines below say what each queue last finished"
    );
    // The figures kept by the memory reader; nothing asks the device.
    tracing::error!(at, "the device was removed: {}", crate::machine::memory::memory_watch::report());
    // Which pass each queue was executing, before the longer lists: another
    // thread that saw the removal may already be stopping the process.
    crate::measure::gpu_trail::log(at);
    for line in crate::machine::memory::last_seconds::report() {
        tracing::error!(at, "the device was removed: {line}");
    }
    // DirectStorage unpacks on queues of its own, which no trail sees.
    for line in crate::storage::loss_report() {
        tracing::error!(at, "the device was removed: {line}");
    }
    // A loss is seen seconds after the work that made it: counted from the last
    // frame.
    let since_frame = crate::present::lane::title_fps::since_last_ms().unwrap_or(0);
    for line in crate::pipeline::measure::first_used::report(since_frame + FIRST_USED_MS) {
        tracing::error!(at, "the device was removed: {line}");
    }
    if let Some(device) = WATCHED.get() {
        tracing::error!(at, "the device was removed: {}; {}", state_text(device_state(&device.0)), in_front());
    }
    // After the trail: this one asks the graphics kernel, which may be busy
    // with the reset.
    if let Some(card) = crate::machine::memory::memory_watch::card_now() {
        tracing::error!(at, "the device was removed: {card}");
    }
    // The address of a page fault, when that is what removed it.
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    crate::measure::dred::log_fault(at);
    // Which wait each queue stood in, read before the removal.
    #[cfg(feature = "diagnostics")]
    crate::measure::gpu_waits::removed(at);
    // A loss is seen seconds after the work that made it: counted from the last
    // frame.
    if let Some(given_back) = GIVEN_BACK.get() {
        let since = crate::present::lane::title_fps::since_last_ms().unwrap_or(0);
        for line in given_back(since + GIVEN_BACK_MS) {
            tracing::error!(at, "the device was removed: {line}");
        }
    }
    // The last view of each creating thread: the rejected create is the last
    // of one of them.
    for (thread, record) in RECORDS[..threads].iter().enumerate() {
        let view = record.shape.load(Ordering::Relaxed);
        tracing::error!(
            at,
            thread,
            views = record.views.load(Ordering::Relaxed),
            last_view = ViewKind::name(view >> 48),
            last_view_target = format_args!("{:#x}", record.target.load(Ordering::Relaxed)),
            last_view_format = view & 0xFFFF_FFFF,
            last_view_dimension = (view >> 32) & 0xFFFF,
            "the device was removed: one view-creating thread's last view"
        );
    }
}

/// The watcher's own report: its fence said the device is removed, so the lines
/// are written with or without a reason.
#[cold]
fn report_signalled(device: &ID3D12Device) {
    let reason = settle(|| reason(device), ASKS, ASK_AGAIN);
    if !REPORTED.swap(true, Ordering::AcqRel) {
        log(reason, "removal-watcher");
    }
}

/// Starts the removal watcher for `device`: a thread blocked on a fence
/// event at `u64::MAX` that logs the removal when it happens. A
/// watcher that cannot start is logged; detection points still report.
pub(crate) fn watch(device: &ID3D12Device) {
    let first = WATCHED.set(Watched(device.clone())).is_ok();
    use windows::Win32::Foundation::HANDLE;
    #[cfg(feature = "diagnostics")]
    use windows::Win32::Foundation::WAIT_TIMEOUT;
    use windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    /// The fence is held only so its completion event stays registered.
    struct Watch(ID3D12Device, #[allow(dead_code)] ID3D12Fence, HANDLE);
    // SAFETY: free-threaded D3D12 interfaces and an event handle the
    // watcher owns for the process.
    unsafe impl Send for Watch {}
    // SAFETY: a live device; the fence and the event are owned by the watcher.
    let made = unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.and_then(|fence| {
        let event = unsafe { CreateEventW(None, false, false, None) }?;
        unsafe { fence.SetEventOnCompletion(u64::MAX, event) }?;
        // The first device's, like `WATCHED`.
        if first {
            let _ = FENCE.set(WatchedFence(fence.clone()));
        }
        Ok(Watch(device.clone(), fence, event))
    });
    let watch = match made {
        Ok(watch) => watch,
        Err(error) => {
            tracing::error!(hr = format_args!("{:#x}", error.code().0 as u32), "device removal watcher not started");
            return;
        }
    };
    let spawned = std::thread::Builder::new().name("device-removal-watch".into()).spawn(move || {
        let watch = watch;
        #[cfg(feature = "diagnostics")]
        if crate::measure::gpu_waits::claim() {
            // SAFETY: the event lives for the process.
            while unsafe { WaitForSingleObject(watch.2, crate::measure::gpu_waits::TICK_MS) } == WAIT_TIMEOUT {
                crate::measure::gpu_waits::sample(&watch.0);
            }
            report_signalled(&watch.0);
            return;
        }
        // SAFETY: the event lives for the process.
        unsafe { WaitForSingleObject(watch.2, INFINITE) };
        report_signalled(&watch.0);
    });
    if spawned.is_err() {
        tracing::error!("device removal watcher thread not started");
    }
}

#[cfg(test)]
#[path = "removal_tests.rs"]
mod tests;
