//! How busy the system says the GPU is with this process: the counter Task
//! Manager shows (`\GPU Engine(*)\Utilization Percentage`), read through PDH
//! and summed per engine type (3D, compute, copy) over the instances named
//! `pid_<this process>_luid_<the card in use>_...` (without a device: every
//! card's). The OS counts an engine busy while it holds
//! work, so this is "queued", not "shading": it tells a starved GPU from a
//! fed one, not a stalled one from a working one. The clocks and the power are
//! read by `machine/card/card_clocks.rs`.
//!
//! The figure is only as good as the OS's own accounting. Windows has been
//! seen to count no 3D and no compute time on a card, for every process,
//! until the PC was restarted (Task Manager reads the same source); copy time
//! still counts then. A process whose frames are presented ran work on the
//! direct queue, so 3D and compute both at exactly 0 over such a reading mean
//! "not counted", and there is no figure: never the copy engine's. The
//! performance panel then shows the driver's own count where it has one
//! (`machine/card/card_clocks.rs`).
//!
//! Under Wine that counter does not exist. There the kernel's own figure for
//! the card is read (`gpu_busy_percent`, which the amdgpu driver keeps; other
//! drivers have no such file): the whole card's, not this process's.
//!
//! A reading is tens of system calls: only on a thread of its own (the
//! performance panel's worker, the measuring build's sampler).

use std::path::{Path, PathBuf};
use std::sync::Once;

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter1, IDXGIFactory4, DXGI_CREATE_FACTORY_FLAGS};

use crate::present::lane::title_fps;

#[link(name = "pdh", kind = "raw-dylib")]
unsafe extern "system" {
    fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut isize) -> u32;
    fn PdhAddEnglishCounterW(query: isize, path: *const u16, user: usize, counter: *mut isize) -> u32;
    fn PdhCollectQueryData(query: isize) -> u32;
    fn PdhGetFormattedCounterArrayW(counter: isize, format: u32, bytes: *mut u32, count: *mut u32, items: *mut Item) -> u32;
    fn PdhCloseQuery(query: isize) -> u32;
}

/// `PDH_FMT_COUNTERVALUE_ITEM_W` with a `double` value.
#[repr(C)]
struct Item {
    name: *const u16,
    status: u32,
    value: f64,
}

const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
const PDH_MORE_DATA: u32 = 0x8000_07D2;
/// The two statuses of a usable value: unchanged and changed since the one
/// before.
const PDH_CSTATUS_VALID_DATA: u32 = 0;
const PDH_CSTATUS_NEW_DATA: u32 = 1;
/// Presents in a reading that put direct-queue work inside it: the work of the
/// first may have run before the reading began, the second's did not.
const PRESENTS_WITH_WORK: u64 = 2;

/// The Linux folder of the display devices, as Wine names a path of the host.
/// On Windows the path does not exist.
pub(crate) const LINUX_CARDS: &str = r"\\?\unix\sys\class\drm";
/// Card numbers looked at.
const LINUX_CARD_NUMBERS: usize = 16;

/// The open source of the figure.
pub(crate) enum GpuLoad {
    Counter(Counter),
    /// `gpu_busy_percent` of the card in use.
    Linux(PathBuf),
}

impl GpuLoad {
    /// Opens the source for the card `device` runs on (`None`: only the
    /// counter, over every card); the error names the refused step.
    pub(crate) fn open(device: Option<&ID3D12Device>) -> Result<GpuLoad, &'static str> {
        let linux = device.and_then(card_ids).and_then(|ids| linux_file(Path::new(LINUX_CARDS), ids));
        match linux {
            Some(file) => Ok(GpuLoad::Linux(file)),
            None => {
                // SAFETY: a live device; reads its adapter's id.
                let luid = device.map(|device| unsafe { device.GetAdapterLuid() });
                Counter::open(instances(std::process::id(), luid)).map(GpuLoad::Counter)
            }
        }
    }

    /// 3D, compute and copy in percent since the last call (the Linux figure
    /// is one for the card and stands in the first place); `None` when the
    /// system gives no reading or does not count this process's GPU time.
    pub(crate) fn read(&mut self) -> Option<[f64; 3]> {
        match self {
            GpuLoad::Counter(counter) => counter.read(),
            GpuLoad::Linux(file) => {
                let text = std::fs::read_to_string(file).ok()?;
                Some([text.trim().parse::<u8>().ok().filter(|v| *v <= 100)?.into(), 0.0, 0.0])
            }
        }
    }
}

/// The PCI vendor and device of the card `device` runs on.
fn card_ids(device: &ID3D12Device) -> Option<(u32, u32)> {
    // SAFETY: a live device; the factory and the adapter are owned here.
    let desc = unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(device.GetAdapterLuid()).ok()?; // card-check: allow(reads the ids of a live device's card)
        adapter.GetDesc1().ok()?
    };
    Some((desc.VendorId, desc.DeviceId))
}

/// The folders below `cards` of the cards with these PCI ids.
pub(crate) fn linux_cards(cards: &Path, (vendor, device): (u32, u32)) -> impl Iterator<Item = PathBuf> {
    let id = |file: PathBuf| u32::from_str_radix(std::fs::read_to_string(file).ok()?.trim().trim_start_matches("0x"), 16).ok();
    (0..LINUX_CARD_NUMBERS)
        .map(|n| cards.join(format!("card{n}")).join("device"))
        .filter(move |card| id(card.join("vendor")) == Some(vendor) && id(card.join("device")) == Some(device))
}

/// The load file of the card with these PCI ids below `cards`, when its
/// driver keeps one that reads.
fn linux_file(cards: &Path, ids: (u32, u32)) -> Option<PathBuf> {
    linux_cards(cards, ids).map(|card| card.join("gpu_busy_percent")).find(|file| std::fs::read_to_string(file).is_ok())
}

/// The open counter; a reading covers the time since the one before.
pub(crate) struct Counter {
    query: isize,
    counter: isize,
    prefix: String,
    buffer: Vec<u64>,
    /// [`title_fps::count`] at the last collect.
    presented: u64,
}

impl Counter {
    /// Opens the counter and primes it, to sum the instances whose names
    /// begin with `prefix`; the error names the refused step.
    fn open(prefix: String) -> Result<Counter, &'static str> {
        let mut query = 0isize;
        // SAFETY: a live out pointer; a null source names the live system.
        if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
            return Err("gpu-load-query");
        }
        let mut load = Counter { query, counter: 0, prefix, buffer: Vec::new(), presented: 0 };
        let path: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage\0".encode_utf16().collect();
        // SAFETY: a live query, a NUL-terminated path and a live out pointer.
        if unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut load.counter) } != 0 {
            return Err("gpu-load-counter");
        }
        // SAFETY: a live query (the first collect only primes the rate counter).
        unsafe { PdhCollectQueryData(query) };
        load.presented = title_fps::count();
        Ok(load)
    }

    /// 3D, compute and copy in percent since the last call; `None` when the
    /// system gives no reading or does not count this process's GPU time.
    fn read(&mut self) -> Option<[f64; 3]> {
        // The presenting path's own count: nothing is added there.
        let count = title_fps::count();
        let presents = count.saturating_sub(std::mem::replace(&mut self.presented, count));
        let mut sum = Sum::default();
        let prefix = std::mem::take(&mut self.prefix);
        let read = self.each(|name, status, value| add(&mut sum, name, &prefix, status, value));
        self.prefix = prefix;
        read?;
        let answer = counted(&sum, presents);
        // Said only where the system answered 0, not where it has no value yet.
        if answer.is_none() && sum.read && !sum.pending {
            static SAID: Once = Once::new();
            SAID.call_once(|| {
                tracing::warn!("Windows is not counting GPU time on this card (frames are presented, 3D and compute read 0): the performance panel shows the driver's own GPU load instead, where the driver tells it. A restart of the PC has brought it back before");
            });
        }
        answer
    }

    /// Collects, and hands out every instance's name, status and percent
    /// since the collect before; `None` when the system gives no reading.
    fn each(&mut self, mut instance: impl FnMut(&str, u32, f64)) -> Option<()> {
        // SAFETY: a live query.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        let (mut bytes, mut count) = (0u32, 0u32);
        let format = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;
        // SAFETY: a live counter; a null buffer asks the size.
        let status = unsafe { PdhGetFormattedCounterArrayW(self.counter, format, &mut bytes, &mut count, std::ptr::null_mut()) };
        if status != PDH_MORE_DATA {
            return None;
        }
        self.buffer.clear();
        self.buffer.resize((bytes as usize).div_ceil(8) + 1, 0);
        let items = self.buffer.as_mut_ptr().cast::<Item>();
        // SAFETY: a buffer of at least `bytes` bytes, 8-aligned.
        if unsafe { PdhGetFormattedCounterArrayW(self.counter, format, &mut bytes, &mut count, items) } != 0 {
            return None;
        }
        // SAFETY: PDH wrote `count` items at the buffer's start; their names
        // point into the same buffer.
        let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
        for item in items.iter().filter(|i| !i.name.is_null()) {
            // SAFETY: a NUL-terminated name inside the buffer.
            let len = (0..).take_while(|&k| unsafe { *item.name.add(k) } != 0).count();
            // SAFETY: as above, `len` units.
            let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(item.name, len) });
            instance(&name, item.status, item.value);
        }
        Some(())
    }
}

/// What the other programs took of the card between two readings: the
/// engines' percent summed per class, and the program that took most.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OthersTook {
    /// 3D, compute, copy, video (decode, encode and the codec engines).
    pub classes: [f64; 4],
    /// The process that took most over all classes, and how much.
    pub most: Option<(u32, f64)>,
}

impl OthersTook {
    fn add(&mut self, per: &mut Vec<(u32, f64)>, name: &str, own: u32, card: Option<&str>, value: f64) {
        let Some((pid, class)) = other(name, own, card) else { return };
        self.classes[class] += value;
        match per.iter_mut().find(|(known, _)| *known == pid) {
            Some((_, sum)) => *sum += value,
            None => per.push((pid, value)),
        }
    }

    /// All classes together.
    pub fn total(&self) -> f64 {
        self.classes.iter().sum()
    }

    /// The line of an interval `seconds` long, or `None` under [`TELLS`]: a
    /// late frame with the GPU held is theirs to explain before ours.
    pub fn line(&self, seconds: u64, name: impl FnOnce(u32) -> Option<String>) -> Option<String> {
        if self.total() < TELLS {
            return None;
        }
        let [three_d, compute, copy, video] = self.classes;
        let mut out = format!(
            "other programs on the GPU, last {seconds} s: 3D {three_d:.1} %, compute {compute:.1} %, copy {copy:.1} %, video {video:.1} %"
        );
        if let Some((pid, took)) = self.most {
            let who = name(pid).unwrap_or_else(|| format!("process {pid}"));
            out.push_str(&format!("; most by {who}, {took:.1} %"));
        }
        out.push_str(" (their work runs between ours: with it frames come late that nothing in the game explains)");
        Some(out)
    }
}

/// The least share of the card, percent over all classes, that is told.
const TELLS: f64 = 1.0;

/// The process and class (3D, compute, copy, video) of an instance that is
/// not `own`'s and, when the card is known, is on it.
fn other(name: &str, own: u32, card: Option<&str>) -> Option<(u32, usize)> {
    let rest = name.get(..4).filter(|head| head.eq_ignore_ascii_case("pid_")).map(|_| &name[4..])?;
    let (pid, rest) = rest.split_once('_')?;
    let pid: u32 = pid.parse().ok()?;
    if pid == own || card.is_some_and(|card| !rest.get(..card.len()).is_some_and(|head| head.eq_ignore_ascii_case(card))) {
        return None;
    }
    let kind = &rest[rest.find("engtype_")? + "engtype_".len()..];
    let kind = kind.strip_prefix("High Priority ").unwrap_or(kind);
    ["3D", "Compute", "Copy", "Video"].iter().position(|class| kind.starts_with(class)).map(|class| (pid, class))
}

/// The other programs' share of the card in use, for the minute's line.
pub(crate) struct Others {
    counter: Counter,
    own: u32,
    card: Option<String>,
    per: Vec<(u32, f64)>,
}

impl Others {
    /// Opens and primes the counter; `luid`: the card in use. The error names
    /// the refused step (under Wine there is no such counter).
    pub(crate) fn open(luid: Option<LUID>) -> Result<Others, &'static str> {
        let card = luid.map(|LUID { LowPart: low, HighPart: high }| format!("luid_0x{:08X}_0x{low:08X}_", high as u32));
        Ok(Others { counter: Counter::open(String::new())?, own: std::process::id(), card, per: Vec::new() })
    }

    /// What they took since the last call. Tens of system calls: once a
    /// minute, never on a thread of the frame.
    pub(crate) fn read(&mut self) -> Option<OthersTook> {
        let mut took = OthersTook::default();
        let Others { counter, own, card, per } = self;
        per.clear();
        counter.each(|name, status, value| {
            if matches!(status, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA) {
                took.add(per, name, *own, card.as_deref(), value);
            }
        })?;
        took.most = per.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1)).filter(|(_, most)| *most > 0.0);
        Some(took)
    }
}

/// How often the others' share is read and told.
const OTHERS_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Starts the thread that tells, once a minute, what other programs took of
/// the card `luid`; once. A thread of its own: opening the counter loads the
/// system's counter libraries and a reading walks every process's engines,
/// which no thread that serves the frame may wait for. It ends when the
/// device is lost, and at once where the system has no such counter.
pub(crate) fn watch_others(luid: Option<LUID>) {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let run = move || {
            let Ok(mut others) = Others::open(luid) else { return };
            loop {
                std::thread::sleep(OTHERS_EVERY);
                if crate::removal::lost() {
                    return;
                }
                if let Some(line) = others.read().and_then(|took| took.line(OTHERS_EVERY.as_secs(), program_name)) {
                    enginehook_contract::elog!(perf, info, "{line}");
                }
            }
        };
        if std::thread::Builder::new().name("gpu-others".into()).spawn(run).is_err() {
            tracing::warn!("other programs on the GPU: the reader's thread did not start");
        }
    });
}

/// The file name of process `pid`'s program, if the system tells it.
pub(crate) fn program_name(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    // SAFETY: plain call; the handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut path = [0u16; 512];
    let mut len = path.len() as u32;
    // SAFETY: a live handle, a buffer of `len` units and its live length.
    let told = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(path.as_mut_ptr()), &mut len) };
    // SAFETY: the handle opened above, closed once.
    let _ = unsafe { CloseHandle(process) };
    told.ok()?;
    let path = String::from_utf16_lossy(&path[..len as usize]);
    path.rsplit(['\\', '/']).next().filter(|name| !name.is_empty()).map(str::to_owned)
}

impl Drop for Counter {
    fn drop(&mut self) {
        // SAFETY: the query opened by `open`, closed once with its counter.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// How the names of the counted instances begin: the process's, on one card
/// when its id is known.
fn instances(pid: u32, luid: Option<LUID>) -> String {
    match luid {
        Some(LUID { LowPart: low, HighPart: high }) => format!("pid_{pid}_luid_0x{:08X}_0x{low:08X}_", high as u32),
        None => format!("pid_{pid}_"),
    }
}

/// The counted instances of one reading.
#[derive(Default)]
struct Sum {
    /// 3D, compute and copy in percent.
    engines: [f64; 3],
    /// A 3D or compute instance gave a value.
    read: bool,
    /// A 3D or compute instance has none yet (a new one has no rate).
    pending: bool,
}

/// Adds one instance to the sum of its engine class, when its value is usable
/// and it is one of the counted ones (`prefix`).
fn add(sum: &mut Sum, name: &str, prefix: &str, status: u32, value: f64) {
    let Some(class) = class(name, prefix) else { return };
    let usable = matches!(status, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA);
    if class < 2 {
        sum.read |= usable;
        sum.pending |= !usable;
    }
    if usable {
        sum.engines[class] += value;
    }
}

/// The answer of a reading over which `presents` frames were presented: none
/// when direct-queue work certainly ran and the system counted no 3D and no
/// compute time.
fn counted(sum: &Sum, presents: u64) -> Option<[f64; 3]> {
    let [three_d, compute, _] = sum.engines;
    (presents < PRESENTS_WITH_WORK || three_d != 0.0 || compute != 0.0).then_some(sum.engines)
}

/// The one figure of the three, as Task Manager's: the busiest engine class.
pub(crate) fn busiest_engine(engines: [f64; 3]) -> f64 {
    engines.into_iter().fold(0.0, f64::max).min(100.0)
}

/// The engine class of a counted instance name (`prefix`), if any.
fn class(name: &str, prefix: &str) -> Option<usize> {
    if !name.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix)) {
        return None;
    }
    let kind = &name[name.find("engtype_")? + "engtype_".len()..];
    // Some drivers name a second engine of a class after its priority.
    let kind = kind.strip_prefix("High Priority ").unwrap_or(kind);
    if kind.starts_with("3D") {
        Some(0)
    } else if kind.starts_with("Compute") {
        Some(1)
    } else if kind.starts_with("Copy") {
        Some(2)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_process_and_the_known_engines_count() {
        let of = |name| class(name, "pid_12_");
        assert_eq!(of("pid_12_luid_a_phys_0_eng_0_engtype_3D"), Some(0));
        assert_eq!(of("pid_12_luid_a_phys_0_eng_3_engtype_Compute 1"), Some(1));
        assert_eq!(of("pid_12_luid_a_phys_0_eng_5_engtype_Copy"), Some(2));
        assert_eq!(of("pid_12_luid_a_phys_0_eng_9_engtype_VideoDecode"), None);
        assert_eq!(of("pid_123_luid_a_phys_0_eng_0_engtype_3D"), None);
        assert_eq!(of("pid_12_luid_a_phys_0_eng_7_engtype_High Priority 3D"), Some(0));
        assert_eq!(of("pid_12_luid_a_phys_0_eng_6_engtype_High Priority Compute"), Some(1));
        assert_eq!(of("pid_12_luid_a_phys_0_eng_8_engtype_Video Codec 0"), None);
    }

    #[test]
    fn the_others_are_every_other_process_on_the_card_by_class() {
        let card = Some("luid_0x00000000_0x00001A2B_");
        let of = |name| other(name, 12, card);
        assert_eq!(of("pid_77_luid_0x00000000_0x00001A2B_phys_0_eng_0_engtype_3D"), Some((77, 0)));
        assert_eq!(of("pid_77_luid_0x00000000_0x00001a2b_phys_0_eng_7_engtype_High Priority Compute"), Some((77, 1)));
        assert_eq!(of("pid_77_luid_0x00000000_0x00001A2B_phys_0_eng_5_engtype_Copy"), Some((77, 2)));
        assert_eq!(of("pid_77_luid_0x00000000_0x00001A2B_phys_0_eng_9_engtype_Video Codec Engine"), Some((77, 3)));
        assert_eq!(of("pid_77_luid_0x00000000_0x00001A2B_phys_0_eng_9_engtype_Video Decode 1"), Some((77, 3)));
        assert_eq!(of("pid_77_luid_0x00000000_0x00001A2B_phys_0_eng_9_engtype_Timer 0"), None);
        assert_eq!(of("pid_12_luid_0x00000000_0x00001A2B_phys_0_eng_0_engtype_3D"), None, "our own");
        assert_eq!(of("pid_77_luid_0x00000000_0x00009999_phys_0_eng_0_engtype_3D"), None, "another card");
        assert_eq!(other("pid_77_luid_0x00000000_0x00009999_phys_0_eng_0_engtype_3D", 12, None), Some((77, 0)));
        assert_eq!(of("_Total"), None);
    }

    #[test]
    fn the_others_line_is_written_from_one_percent_and_names_who_took_most() {
        let card = Some("luid_a_");
        let (mut took, mut per) = (OthersTook::default(), Vec::new());
        for (name, value) in [
            ("pid_77_luid_a_phys_0_eng_0_engtype_3D", 3.25),
            ("pid_77_luid_a_phys_0_eng_9_engtype_Video Codec Engine", 0.5),
            ("pid_80_luid_a_phys_0_eng_0_engtype_3D", 0.25),
            ("pid_12_luid_a_phys_0_eng_0_engtype_3D", 96.0),
        ] {
            took.add(&mut per, name, 12, card, value);
        }
        took.most = per.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!((took.classes, took.most), ([3.5, 0.0, 0.0, 0.5], Some((77, 3.75))));
        let line = took.line(60, |pid| (pid == 77).then(|| "chat.exe".to_owned())).unwrap();
        assert!(line.starts_with("other programs on the GPU, last 60 s: 3D 3.5 %, compute 0.0 %, copy 0.0 %, video 0.5 %; most by chat.exe, 3.8 %"), "{line}");
        assert!(took.line(60, |_| None).unwrap().contains("most by process 77"));
        assert_eq!(OthersTook { classes: [0.5, 0.0, 0.25, 0.0], most: Some((77, 0.75)) }.line(60, |_| None), None);
    }

    #[test]
    fn with_a_device_only_its_card_counts() {
        let prefix = instances(12, Some(LUID { LowPart: 0x1a2b, HighPart: 0 }));
        assert_eq!(prefix, "pid_12_luid_0x00000000_0x00001A2B_");
        let of = |luid: &str| class(&format!("pid_12_luid_{luid}_phys_0_eng_0_engtype_3D"), &prefix);
        assert_eq!(of("0x00000000_0x00001A2B"), Some(0));
        assert_eq!(of("0x00000000_0x00001a2b"), Some(0));
        assert_eq!(of("0x00000000_0x00005C6D"), None);
        assert_eq!(of("0x00000001_0x00001A2B"), None);
        assert_eq!(class("pid_12_", &prefix), None);
        assert_eq!(instances(12, None), "pid_12_");
    }

    #[test]
    fn usable_values_are_summed_and_the_busiest_class_is_shown() {
        let mut sum = Sum::default();
        let mut put = |eng: &str, status, value| add(&mut sum, &format!("pid_12_luid_a_phys_0_{eng}"), "pid_12_", status, value);
        put("eng_0_engtype_3D", PDH_CSTATUS_VALID_DATA, 40.0);
        put("eng_7_engtype_High Priority 3D", PDH_CSTATUS_NEW_DATA, 50.0);
        put("eng_2_engtype_Compute 0", PDH_CSTATUS_NEW_DATA, 12.0);
        put("eng_1_engtype_Copy", PDH_CSTATUS_VALID_DATA, 3.0);
        // PDH_CSTATUS_INVALID_DATA.
        put("eng_3_engtype_Copy", 0xC000_0BBA, 90.0);
        assert_eq!(sum.engines, [90.0, 12.0, 3.0]);
        assert!(sum.read && !sum.pending);
        assert_eq!(busiest_engine(sum.engines), 90.0);
        assert_eq!(busiest_engine([0.0, 0.0, 2.8]), 2.8);
        assert_eq!(busiest_engine([130.0, 0.0, 0.0]), 100.0);
    }

    #[test]
    fn no_3d_and_no_compute_while_frames_are_presented_is_no_figure() {
        let of = |engines, presents| counted(&Sum { engines, ..Default::default() }, presents);
        assert_eq!(of([0.0, 0.0, 2.8], 72), None);
        assert_eq!(of([0.0, 0.0, 0.0], PRESENTS_WITH_WORK), None);
        assert_eq!(of([0.01, 0.0, 2.8], 72), Some([0.01, 0.0, 2.8]));
        assert_eq!(of([0.0, 0.01, 2.8], 72), Some([0.0, 0.01, 2.8]));
        // Nothing, or one frame whose work may be older: an idle 0 is true.
        assert_eq!(of([0.0, 0.0, 2.8], 1), Some([0.0, 0.0, 2.8]));
        assert_eq!(of([0.0, 0.0, 0.0], 0), Some([0.0, 0.0, 0.0]));
    }

    #[test]
    fn an_instance_without_a_value_yet_is_told_from_a_counted_zero() {
        let mut sum = Sum::default();
        add(&mut sum, "pid_12_eng_1_engtype_Copy", "pid_12_", 0xC000_0BBA, 0.0);
        assert!(!sum.read && !sum.pending);
        add(&mut sum, "pid_12_eng_0_engtype_3D", "pid_12_", 0xC000_0BBA, 0.0);
        assert!(!sum.read && sum.pending);
        add(&mut sum, "pid_12_eng_2_engtype_Compute 0", "pid_12_", PDH_CSTATUS_VALID_DATA, 0.0);
        assert!(sum.read);
    }

    #[test]
    fn the_linux_figure_is_the_one_of_the_card_in_use() {
        let cards = std::env::temp_dir().join(format!("eh-gpu-load-{}", std::process::id()));
        let card = |n: usize, device: &str, busy: Option<&str>| {
            let dir = cards.join(format!("card{n}")).join("device");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("vendor"), "0x1002\n").unwrap();
            std::fs::write(dir.join("device"), device).unwrap();
            if let Some(busy) = busy {
                std::fs::write(dir.join("gpu_busy_percent"), busy).unwrap();
            }
        };
        // The processor's own graphics come first; the third has no file.
        card(0, "0x164e\n", Some("3\n"));
        card(1, "0x744c\n", Some("97\n"));
        card(2, "0x73bf\n", None);
        let read = |device| linux_file(&cards, (0x1002, device)).and_then(|file| GpuLoad::Linux(file).read());
        assert_eq!(read(0x744c), Some([97.0, 0.0, 0.0]));
        assert_eq!(read(0x73bf), None);
        assert_eq!(read(0x1234), None);
        std::fs::write(cards.join("card1").join("device").join("gpu_busy_percent"), "busy").unwrap();
        assert_eq!(read(0x744c), None);
        std::fs::remove_dir_all(&cards).unwrap();
    }
}
