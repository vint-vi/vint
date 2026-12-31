//! What AMD's own library (ADL, `atiadlxx.dll`, installed with the driver)
//! tells of the card: the tuning and the frame limits set in the driver's
//! panel, the board's power and how busy its graphics engine is. Declared after AMD's public headers and used as in AMD's sample
//! (links).
//!
//! Only functions that read are looked up here: none that sets, resets or
//! starts a tuning.

use std::ffi::{c_char, c_int, c_void};

use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{s, w};

use super::{COUNT, Setting, Tuning, row};

unsafe extern "C" {
    fn malloc(bytes: usize) -> *mut c_void;
    fn free(block: *mut c_void);
}

/// The library's lists are made with this and freed by [`List`].
unsafe extern "system" fn allocate(bytes: c_int) -> *mut c_void {
    // SAFETY: the C runtime's own; null for a size it cannot give.
    usize::try_from(bytes).map_or(std::ptr::null_mut(), |bytes| unsafe { malloc(bytes) })
}

type Context = *mut c_void;
type Create = unsafe extern "C" fn(unsafe extern "system" fn(c_int) -> *mut c_void, c_int, *mut Context) -> c_int;
type Adapters = unsafe extern "C" fn(Context, *mut c_int) -> c_int;
type Infos = unsafe extern "C" fn(Context, *mut AdapterInfo, c_int) -> c_int;
type Ranges = unsafe extern "C" fn(Context, c_int, *mut c_int, *mut c_int, *mut *mut Range) -> c_int;
type Current = unsafe extern "C" fn(Context, c_int, *mut c_int, *mut *mut c_int) -> c_int;
type ChillGet = unsafe extern "C" fn(Context, c_int, *mut Chill) -> c_int;
type TargetGet = unsafe extern "C" fn(Context, c_int, *mut Target) -> c_int;
type Sensors = unsafe extern "C" fn(Context, c_int, *mut Metrics) -> c_int;

const OK: c_int = 0;
/// `OD8_COUNT` of the public header: how many settings the caller knows. The
/// library refuses a question that says 0.
const KNOWN: c_int = 77;
/// `ADL_PMLOG_MAX_SENSORS`.
pub(super) const SENSORS: usize = 256;
/// `ADL_MAX_PATH`.
const TEXT: usize = 256;
/// More adapters or settings than any answer has: a larger one is not read.
const MOST: c_int = 1024;

/// `AdapterInfo` of a Windows build.
#[repr(C)]
#[derive(Clone, Copy)]
struct AdapterInfo {
    size: c_int,
    index: c_int,
    udid: [c_char; TEXT],
    bus: c_int,
    device: c_int,
    function: c_int,
    vendor: c_int,
    name: [c_char; TEXT],
    display: [c_char; TEXT],
    present: c_int,
    exists: c_int,
    driver_path: [c_char; TEXT],
    driver_path_ext: [c_char; TEXT],
    pnp: [c_char; TEXT],
    display_index: c_int,
}

/// `ADLOD8SingleInitSetting`: the feature a setting belongs to (0: none), its
/// range and its default.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct Range {
    pub(super) feature: c_int,
    pub(super) least: c_int,
    pub(super) most: c_int,
    pub(super) default: c_int,
}

/// `ADLPMLogDataOutput`: for each sensor whether it is supported, and its value.
#[repr(C)]
struct Metrics {
    size: c_int,
    sensors: [[c_int; 2]; SENSORS],
}

/// `ADL_CHILL_SETTINGS`: Radeon Chill for every program.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Chill {
    pub(super) hotkey: c_int,
    pub(super) on: c_int,
    pub(super) least: c_int,
    pub(super) most: c_int,
    pub(super) range: [c_int; 2],
    pub(super) step: c_int,
}

/// `ADL_FRTCPRO_Settings`: Frame Rate Target Control for every program.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Target {
    pub(super) default_on: c_int,
    pub(super) on: c_int,
    pub(super) default: u32,
    pub(super) fps: u32,
    pub(super) most: u32,
    pub(super) least: u32,
}

/// `ADL_PMLOG_BOARD_POWER`, in watts.
const BOARD_POWER: usize = 73;

/// `ADL_PMLOG_INFO_ACTIVITY_GFX`, in percent: the card's own count, which goes
/// on where Windows stops counting engine time.
const GRAPHICS_ACTIVITY: usize = 19;

/// What the library's sensors tell in one answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::machine::card) struct Sensed {
    /// The board's power in watts.
    pub(in crate::machine::card) watts: Option<u64>,
    /// How busy the graphics engine is, over all programs, in percent.
    pub(in crate::machine::card) busy: Option<u64>,
}

/// `ADLOD8SettingId` of the settings told, and the row each goes to: the
/// plain one, and the one for a range that begins below 0, which is an offset.
const SETTINGS: [(usize, usize, usize); 6] = [
    (1, row::CORE_LEAST, row::CORE_LEAST),
    (0, row::CORE_MOST, row::CORE_OFFSET),
    (37, row::VOLTAGE, row::VOLTAGE_OFFSET),
    (8, row::MEMORY_MOST, row::MEMORY_MOST),
    (14, row::MEMORY_TIMING, row::MEMORY_TIMING),
    (9, row::POWER_SHARE, row::POWER_SHARE),
];

/// A list the library made.
struct List<T>(*mut T);

impl<T: Copy> List<T> {
    /// The answer of `status` as a list of `count`.
    fn read(&self, status: c_int, count: c_int) -> Option<Vec<T>> {
        let good = status == OK && !self.0.is_null() && (1..=MOST).contains(&count);
        // SAFETY: the library filled `count` elements of its list.
        good.then(|| unsafe { std::slice::from_raw_parts(self.0, count as usize) }.to_vec())
    }
}

impl<T> Drop for List<T> {
    fn drop(&mut self) {
        // SAFETY: made by `allocate` or null, freed once.
        unsafe { free(self.0.cast()) };
    }
}

/// The library opened for one card, for the process. One thread uses it.
pub(in crate::machine::card) struct Library {
    context: Context,
    adapter: c_int,
    /// The card's ranges; empty where it cannot be tuned.
    ranges: Vec<Range>,
    current: Option<Current>,
    sensors: Option<Sensors>,
    chill: Option<ChillGet>,
    target: Option<TargetGet>,
}

impl Library {
    /// Opens the library for the card on `bus` with these PCI ids; `None` when
    /// it is not installed or does not know the card.
    pub(in crate::machine::card) fn open(bus: u32, ids: (u32, u32)) -> Option<Library> {
        // SAFETY: the driver's own library, from the system folder; it stays
        // loaded. Each export is cast to its documented signature, and every
        // pointer is to a live local.
        unsafe {
            let library = LoadLibraryExW(w!("atiadlxx.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let create: Create = std::mem::transmute(GetProcAddress(library, s!("ADL2_Main_Control_Create"))?);
            let adapters: Adapters = std::mem::transmute(GetProcAddress(library, s!("ADL2_Adapter_NumberOfAdapters_Get"))?);
            let infos: Infos = std::mem::transmute(GetProcAddress(library, s!("ADL2_Adapter_AdapterInfo_Get"))?);
            let ranges: Option<Ranges> = GetProcAddress(library, s!("ADL2_Overdrive8_Init_SettingX2_Get")).map(|f| std::mem::transmute(f));
            let current: Option<Current> = GetProcAddress(library, s!("ADL2_Overdrive8_Current_SettingX2_Get")).map(|f| std::mem::transmute(f));
            let sensors: Option<Sensors> = GetProcAddress(library, s!("ADL2_New_QueryPMLogData_Get")).map(|f| std::mem::transmute(f));
            let chill: Option<ChillGet> = GetProcAddress(library, s!("ADL2_CHILL_SettingsX2_Get")).map(|f| std::mem::transmute(f));
            let target: Option<TargetGet> = GetProcAddress(library, s!("ADL2_FRTCPro_Settings_Get")).map(|f| std::mem::transmute(f));

            let mut context: Context = std::ptr::null_mut();
            // 1: the adapters that are present and enabled.
            if create(allocate, 1, &mut context) != OK {
                return None;
            }
            let mut count = 0;
            if adapters(context, &mut count) != OK || !(1..=MOST).contains(&count) {
                return None;
            }
            let mut list = vec![std::mem::zeroed::<AdapterInfo>(); count as usize];
            if infos(context, list.as_mut_ptr(), size_of_val(&list[..]) as c_int) != OK {
                return None;
            }
            // One entry for each output of a card: any of them names it.
            let adapter = list.iter().find(|info| u32::try_from(info.bus) == Ok(bus) && names(&info.pnp, ids))?.index;
            let ranges = ranges.and_then(|ranges| {
                let (mut features, mut count, mut list) = (0, KNOWN, List(std::ptr::null_mut()));
                let status = ranges(context, adapter, &mut features, &mut count, &mut list.0);
                list.read(status, count)
            });
            Some(Library { context, adapter, ranges: ranges.unwrap_or_default(), current, sensors, chill, target })
        }
    }

    /// The tuning set now.
    pub(in crate::machine::card) fn tuning(&self) -> Option<Tuning> {
        let (mut count, mut list) = (KNOWN, List(std::ptr::null_mut()));
        // SAFETY: the open library's context, and live locals.
        let status = unsafe { self.current?(self.context, self.adapter, &mut count, &mut list.0) };
        settings(&self.ranges, &list.read(status, count)?)
    }

    /// The frame limits set in the driver's panel for every program.
    pub(in crate::machine::card) fn frame_limits(&self) -> Option<String> {
        let (mut chill, mut target) = (Chill::default(), Target::default());
        // SAFETY: the open library's context, and live structures.
        let chilled = self.chill.is_some_and(|get| unsafe { get(self.context, self.adapter, &mut chill) } == OK);
        // SAFETY: as above.
        let targeted = self.target.is_some_and(|get| unsafe { get(self.context, self.adapter, &mut target) } == OK);
        limits(chilled.then_some(chill), targeted.then_some(target))
    }

    /// The board's power and the graphics engine's load.
    pub(in crate::machine::card) fn sensed(&self) -> Sensed {
        let Some(sensors) = self.sensors else { return Sensed::default() };
        let mut metrics = Metrics { size: 0, sensors: [[0; 2]; SENSORS] };
        // SAFETY: the open library's context, and a live structure.
        let status = unsafe { sensors(self.context, self.adapter, &mut metrics) };
        if status == OK { sensed(&metrics.sensors) } else { Sensed::default() }
    }
}

/// The figures of one answer: each sensor's support flag, then its value. A
/// power of 0 is no figure; a load of 0 is an idle card.
pub(super) fn sensed(sensors: &[[c_int; 2]; SENSORS]) -> Sensed {
    let of = |at: usize| {
        let [supported, value] = sensors[at];
        (supported != 0).then(|| u64::try_from(value).ok()).flatten()
    };
    Sensed { watts: of(BOARD_POWER).filter(|watts| *watts != 0), busy: of(GRAPHICS_ACTIVITY).filter(|busy| *busy <= 100) }
}

/// Whether a device path (`PCI\VEN_1002&DEV_744C&..`) has these ids.
fn names(pnp: &[c_char; TEXT], (vendor, device): (u32, u32)) -> bool {
    let wanted = format!("PCI\\VEN_{vendor:04X}&DEV_{device:04X}");
    pnp.iter().zip(wanted.bytes()).all(|(have, want)| (*have as u8).eq_ignore_ascii_case(&want))
}

/// The limits that are on, in words; one outside its own range is no answer.
pub(super) fn limits(chill: Option<Chill>, target: Option<Target>) -> Option<String> {
    let chill = chill
        .filter(|c| c.on != 0 && c.least > 0 && c.least <= c.most && c.most <= c.range[1])
        .map(|c| format!("Radeon Chill {} to {} fps", c.least, c.most));
    let target = target
        .filter(|t| t.on != 0 && t.fps > 0 && (t.least..=t.most).contains(&t.fps))
        .map(|t| format!("Frame Rate Target Control {} fps", t.fps));
    let on: Vec<String> = chill.into_iter().chain(target).collect();
    (!on.is_empty()).then(|| on.join(" and "))
}

/// The rows of `current`; a setting the card does not have (no feature, or no
/// range) is left out.
pub(super) fn settings(ranges: &[Range], current: &[c_int]) -> Option<Tuning> {
    let mut out = [None; COUNT];
    for (id, plain, offset) in SETTINGS {
        let (Some(range), Some(value)) = (ranges.get(id), current.get(id)) else { continue };
        if range.feature != 0 && range.least < range.most {
            let row = if range.least < 0 { offset } else { plain };
            out[row] = Some(Setting { value: i64::from(*value), default: Some(i64::from(range.default)) });
        }
    }
    out.iter().any(Option::is_some).then_some(out)
}
