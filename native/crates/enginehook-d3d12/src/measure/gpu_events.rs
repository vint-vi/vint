//! Names in the GPU timeline: `BeginEvent`, `EndEvent` and `SetMarker` on the
//! native lists, which profilers (Radeon GPU Profiler, PIX, RenderDoc) show
//! beside the draws, dispatches, copies and barriers recorded between them.
//! Design, sources and cost: `docs/gpu-events.md`.
//!
//! - **Encoding.** The event blob of Microsoft's PixEvents (MIT),
//!   `include/PIXEventsLegacy.h`, metadata `WINPIX_EVENT_PIX3BLOB_VERSION`:
//!   what its header hands to D3D12 on Windows unless told otherwise, and the
//!   one blob vkd3d-proton reads. A [`Name`] is that blob, made once.
//! - **Off** ([`on`] false, the default): no call at all, and nothing is
//!   asked per command. Whoever records an event is on a cold path already.
//! - **On** by `[diagnostics] gpu_events` of the settings file, or when the
//!   device was made with its annotations already going to the driver
//!   (`d3dconfig device force-driver-retail-annotations=on`), which nobody
//!   sets but to see these names. Settled once, at the device's open.
//!
//! An event changes neither what is recorded nor its order: it is no command
//! of a list part.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{D3D12_FEATURE, ID3D12Device, ID3D12GraphicsCommandList};
use windows::core::{BOOL, HRESULT, IUnknown, Interface};

pub mod own;
pub(crate) mod title;
#[cfg(test)]
pub(crate) mod seen;
#[cfg(test)]
mod tests;

/// `WINPIX_EVENT_PIX3BLOB_VERSION` (`pix3_win.h`).
const PIX3_BLOB: u32 = 2;
/// `PIXEvent_BeginEvent_NoArgs` and `PIXEvent_SetMarker_NoArgs`, and the bit
/// the type starts at; the bits above it are a time, 0 for a blob that is
/// handed to D3D12.
const BEGIN_NO_ARGS: u64 = 0x002;
const MARKER_NO_ARGS: u64 = 0x008;
const TYPE_SHIFT: u32 = 10;
/// `PIXEncodeStringInfo(0, 8, TRUE, FALSE)`: ANSI, written 8 bytes at a time.
const STRING_INFO: u64 = 8 << 55 | 1 << 54;
/// Words before the text: event, colour, string information.
const HEAD: usize = 3;
const TEXT_WORDS: usize = 6;
/// The longest text: one byte ends it.
const TEXT: usize = TEXT_WORDS * 8 - 1;

/// `PIX_COLOR(r, g, b)`.
const fn colour(r: u8, g: u8, b: u8) -> u64 {
    0xff00_0000 | (r as u64) << 16 | (g as u64) << 8 | b as u64
}

/// The colours of the two kinds of event, which RGP shows them in.
pub(crate) const TITLE: u64 = colour(70, 130, 200);
pub(crate) const OWN: u64 = colour(230, 130, 40);

/// One name as D3D12 takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Name {
    words: [u64; HEAD + TEXT_WORDS],
    bytes: u32,
}

impl Name {
    /// The name of a stretch ([`begin`]).
    pub(crate) const fn event(text: &str, colour: u64) -> Self {
        Self::encode(BEGIN_NO_ARGS, colour, text.as_bytes(), None)
    }

    /// The name of a point ([`mark`]).
    pub(crate) const fn point(text: &str, colour: u64) -> Self {
        Self::encode(MARKER_NO_ARGS, colour, text.as_bytes(), None)
    }

    /// The name of a stretch known by its number only: `text`, then the
    /// number in hexadecimal.
    pub(crate) const fn numbered(text: &str, number: u32, colour: u64) -> Self {
        Self::encode(BEGIN_NO_ARGS, colour, text.as_bytes(), Some(number))
    }

    const fn encode(kind: u64, colour: u64, text: &[u8], number: Option<u32>) -> Self {
        let digits = if number.is_some() { 8 } else { 0 };
        let len = text.len() + digits;
        assert!(len <= TEXT, "a GPU event's name is too long");
        let mut words = [0; HEAD + TEXT_WORDS];
        words[0] = kind << TYPE_SHIFT;
        words[1] = colour;
        words[2] = STRING_INFO;
        let mut i = 0;
        while i < len {
            let byte = match number {
                Some(number) if i >= text.len() => {
                    b"0123456789abcdef"[(number >> (4 * (len - 1 - i)) & 0xf) as usize]
                }
                _ => text[i],
            };
            words[HEAD + i / 8] |= (byte as u64) << (8 * (i % 8));
            i += 1;
        }
        // The text's last word holds at least the byte that ends it.
        Self { words, bytes: ((HEAD + len / 8 + 1) * 8) as u32 }
    }

    fn data(&self) -> Option<*const c_void> {
        Some(self.words.as_ptr().cast())
    }
}

/// Opens the event `name` on the open list `list`.
pub(crate) fn begin(list: &ID3D12GraphicsCommandList, name: &Name) {
    #[cfg(test)]
    seen::call(list, seen::Call::Begin(name.text()));
    // SAFETY: a live open list; the call copies `bytes` bytes of `words`.
    unsafe { list.BeginEvent(PIX3_BLOB, name.data(), name.bytes) };
}

/// Closes the event opened last on `list`.
pub(crate) fn end(list: &ID3D12GraphicsCommandList) {
    #[cfg(test)]
    seen::call(list, seen::Call::End);
    // SAFETY: a live open list.
    unsafe { list.EndEvent() };
}

/// Names a point of `list`.
pub(crate) fn mark(list: &ID3D12GraphicsCommandList, name: &Name) {
    #[cfg(test)]
    seen::call(list, seen::Call::Mark(name.text()));
    // SAFETY: as in `begin`.
    unsafe { list.SetMarker(PIX3_BLOB, name.data(), name.bytes) };
}

/// The settings file asks for the names ([`ask`]).
static ASKED: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);

/// Asks for the names, before the device is opened.
pub fn ask() {
    ASKED.store(true, Relaxed);
}

/// Whether events are recorded.
#[inline]
pub(crate) fn on() -> bool {
    #[cfg(test)]
    if let Some(on) = seen::forced() {
        return on;
    }
    ON.load(Relaxed)
}

/// `ID3D12DeviceTools2` (`d3d12.h` of the Agility SDK 1.621): the interface is
/// not in the `windows` crate. The methods before the last two keep their
/// places in the table.
#[windows::core::interface("0edb4324-20a7-45ed-8016-c317a073be33")]
unsafe trait IDeviceTools2: IUnknown {
    unsafe fn next_allocation_address(&self, address: u64);
    unsafe fn driver_state(&self, blob: *mut *mut c_void) -> HRESULT;
    unsafe fn driver_blob_status(&self) -> i32;
    unsafe fn set_annotation_mode(&self, mode: i32) -> HRESULT;
    unsafe fn annotation_mode(&self) -> i32;
}

/// `D3D12_USER_DEFINED_ANNOTATION_MODE_DRIVER_RETAIL`: events and object names
/// go to the driver too, where RGP reads them. In the mode every device starts
/// in, D3D12 keeps them to itself.
const DRIVER_RETAIL: i32 = 1;
/// `D3D12_FEATURE_USER_DEFINED_ANNOTATION`; its structure is one `BOOL`.
const FEATURE_ANNOTATION: D3D12_FEATURE = D3D12_FEATURE(73);

/// Settles whether this process names its GPU work. Called on the new device
/// before anything is made on it: a list or queue keeps the mode its device
/// had when it was made.
pub(crate) fn start(device: &ID3D12Device) {
    let asked = ASKED.load(Relaxed);
    let Some(to_driver) = settle(device, asked) else { return };
    title::prepare();
    ON.store(true, Relaxed);
    tracing::info!(
        asked,
        to_driver,
        "GPU events on: passes have names in a profiler (with to_driver=false RGP on Windows shows none; under vkd3d-proton they need VKD3D_CONFIG=debug_utils)"
    );
}

/// Whether `device`'s events go to its driver; `None` when nobody wants any:
/// neither the settings file (`asked`) nor the device's own mode.
fn settle(device: &ID3D12Device, asked: bool) -> Option<bool> {
    let tools = device.cast::<IDeviceTools2>().ok();
    // SAFETY: a live interface of the device; the call takes nothing.
    let forced = tools.as_ref().is_some_and(|tools| unsafe { tools.annotation_mode() } == DRIVER_RETAIL);
    if !asked && !forced {
        return None;
    }
    let mut takes = BOOL(0);
    // SAFETY: the feature's own structure and its size.
    let answered = unsafe { device.CheckFeatureSupport(FEATURE_ANNOTATION, (&raw mut takes).cast(), size_of::<BOOL>() as u32) };
    // SAFETY: as above; the mode is one of the enumeration's.
    let set = tools.as_ref().is_some_and(|tools| unsafe { tools.set_annotation_mode(DRIVER_RETAIL) }.is_ok());
    Some(set && answered.is_ok() && takes.as_bool())
}

/// The title's draw list on this thread ([`set_draw_list`]).
static DRAW_LIST: OnceLock<fn() -> u32> = OnceLock::new();

/// Names the reader of the draw list the title records on this thread, its
/// index in the title's own table, 0 for none (once).
pub fn set_draw_list(reader: fn() -> u32) {
    let _ = DRAW_LIST.set(reader);
}

pub(crate) fn draw_list() -> u32 {
    #[cfg(test)]
    if let Some(index) = seen::draw_list() {
        return index;
    }
    DRAW_LIST.get().map_or(0, |reader| reader())
}
