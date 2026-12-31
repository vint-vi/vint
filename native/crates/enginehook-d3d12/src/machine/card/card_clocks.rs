//! The card's clocks, core voltage, power and temperature, in every build:
//! once at the start with the tuning that is set, once a minute, in every
//! stop, and second by second in the removal report. A card held at a low
//! clock looks like a slow program in every other figure of the log, and one
//! run outside what it bears can stop answering like a fault of ours.
//!
//! On Windows the graphics kernel passes the question to the driver
//! (`D3DKMTQueryAdapterInfo`, what Task Manager reads). Under Wine the files of
//! the kernel's sensor interface are read, which amdgpu fills. The tuning, and
//! the board's power on Windows, come from [`super::card_tuning`]. A figure the
//! source does not give is named as missing, never written as 0; a driver
//! answers 0 for what it does not know, so 0 is no figure.
//!
//! One reading a second on a thread of its own: the driver is inside the call,
//! and one that hangs with the card must hold up neither the heap reserve nor
//! the other figures of a removal report. The thread ends when the device is
//! lost. What it read stays in atomics; a report asks nobody. AMD's library
//! also tells the load of the graphics engine, kept for the performance panel
//! ([`busy`]) when Windows does not count it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use enginehook_contract::progress::now_ms;
use windows::Wdk::Graphics::Direct3D::D3DKMTOpenAdapterFromLuid;
use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERADDRESS, D3DKMT_NODE_PERFDATA, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO,
    D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERADDRESS, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_NODEPERFDATA, KMTQUERYADAPTERINFOTYPE,
};
use windows::Win32::Foundation::LUID;

use super::card_tuning::adl::{Library, Sensed};
use super::card_tuning::{self, Tuning};
use crate::machine::memory::last_seconds::Ring;
use crate::measure::gpu_load::{LINUX_CARDS, linux_cards};
use crate::residency::Budget;

/// How often the card is asked.
const EVERY: Duration = Duration::from_secs(1);
/// Readings between two of the tuning: a minute.
const TUNING_EVERY: u32 = 60;
/// AMD's PCI vendor number.
const AMD: u32 = 0x1002;
/// Readings without one figure before the thread gives up at the start.
const FIRST_TRIES: usize = 5;
/// Sensor folders looked at below a card.
const LINUX_SENSORS: usize = 64;

const COUNT: usize = 6;
/// Name, unit, and whether the figure is kept in tenths. The power is in
/// watts where AMD's library or Linux tells it, else a share of the limit.
const ROWS: [(&str, &str, bool); COUNT] = [
    ("core", "MHz", false),
    ("core voltage", "mV", false),
    ("memory", "MHz", false),
    ("power", "%", true),
    ("power", "W", true),
    ("temperature", "C", false),
];

/// One reading, in the order of [`ROWS`].
type Figures = [Option<u64>; COUNT];

/// A missing figure in the ring.
const MISSING: u64 = u64::MAX;
static RING: Ring<COUNT> = Ring::new();
/// When the newest reading of the ring was made.
static READ_AT: AtomicU64 = AtomicU64::new(0);
/// The longest a reading took since the last line a minute, in microseconds:
/// the driver is inside the call, and on some cards the sensors answer slowly.
static SLOWEST_US: AtomicU64 = AtomicU64::new(0);

/// The newest load of the graphics engine that AMD's library told: when it was
/// read in the high bits, the percent in the low [`BUSY_BITS`]. One cell, so
/// a value never goes with another's time. 0: none yet.
static BUSY: AtomicU64 = AtomicU64::new(0);
const BUSY_BITS: u32 = 8;
/// The oldest load still told: a driver that no longer answers leaves none.
const BUSY_FRESH_MS: u64 = 3_000;

fn busy_packed(percent: u64, at_ms: u64) -> u64 {
    // From 1 on: a reading in the first millisecond is one too.
    (at_ms + 1) << BUSY_BITS | percent
}

fn busy_told(cell: u64, now_ms: u64) -> Option<f64> {
    let at_ms = (cell >> BUSY_BITS).checked_sub(1)?;
    let percent = cell & ((1 << BUSY_BITS) - 1);
    (now_ms.saturating_sub(at_ms) <= BUSY_FRESH_MS).then_some(percent as f64)
}

/// How busy the card's graphics engine is with every program, in percent, by
/// the driver's own count; `None` without a fresh one. Asks nobody.
pub(crate) fn busy() -> Option<f64> {
    busy_told(BUSY.load(Ordering::Relaxed), now_ms())
}

fn packed(figures: &Figures) -> [u64; COUNT] {
    figures.map(|figure| figure.unwrap_or(MISSING))
}

fn unpacked(cells: [u64; COUNT]) -> Figures {
    cells.map(|cell| (cell != MISSING).then_some(cell))
}

/// Keeps a reading with at least one figure; a card that no longer answers
/// leaves the last good seconds where they are.
fn keep(ring: &Ring<COUNT>, figures: &Figures) -> bool {
    let any = figures.iter().any(Option::is_some);
    if any {
        ring.push(&packed(figures));
    }
    any
}

/// Where the figures come from.
enum Source {
    /// The graphics kernel's handle of the adapter, kept for the process, and
    /// AMD's library on such a card.
    Kernel(u32, Option<Library>),
    /// The sensor folder of the card in use.
    Linux(PathBuf),
}

impl Source {
    fn open(luid: LUID, ids: (u32, u32)) -> Option<Source> {
        if let Some(folder) = linux_sensors(Path::new(LINUX_CARDS), ids) {
            return Some(Source::Linux(folder));
        }
        let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, hAdapter: 0 };
        // SAFETY: a live structure.
        let opened = unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }; // card-check: allow(reads the clocks, makes no device)
        opened.ok().ok()?;
        let mut address = D3DKMT_ADAPTERADDRESS::default();
        let library = (ids.0 == AMD && ask(open.hAdapter, KMTQAITYPE_ADAPTERADDRESS, &mut address))
            .then(|| Library::open(address.BusNumber, ids))
            .flatten();
        Some(Source::Kernel(open.hAdapter, library))
    }

    fn read(&self) -> Figures {
        match self {
            Source::Kernel(adapter, library) => {
                let (node, card) = kernel(*adapter);
                let Sensed { watts, busy } = library.as_ref().map(Library::sensed).unwrap_or_default();
                if let Some(busy) = busy {
                    BUSY.store(busy_packed(busy, now_ms()), Ordering::Relaxed);
                }
                kernel_figures(&node, &card, watts)
            }
            Source::Linux(folder) => linux_figures(folder),
        }
    }

    /// The tuning set on the card.
    fn tuning(&self) -> Option<Tuning> {
        match self {
            Source::Kernel(_, library) => library.as_ref()?.tuning(),
            Source::Linux(sensors) => card_tuning::linux(sensors.parent()?.parent()?, sensors),
        }
    }
}

fn ask<T>(adapter: u32, kind: KMTQUERYADAPTERINFOTYPE, value: &mut T) -> bool {
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: kind,
        pPrivateDriverData: std::ptr::from_mut(value).cast(),
        PrivateDriverDataSize: size_of::<T>() as u32,
    };
    // SAFETY: every caller names the kind with its own structure, live for the call.
    unsafe { D3DKMTQueryAdapterInfo(&mut query) }.is_ok()
}

/// The first engine's figures (3D) and the adapter's; one refused is all 0.
fn kernel(adapter: u32) -> (D3DKMT_NODE_PERFDATA, D3DKMT_ADAPTER_PERFDATA) {
    let (mut node, mut card) = (D3DKMT_NODE_PERFDATA::default(), D3DKMT_ADAPTER_PERFDATA::default());
    if !ask(adapter, KMTQAITYPE_NODEPERFDATA, &mut node) {
        node = Default::default();
    }
    if !ask(adapter, KMTQAITYPE_ADAPTERPERFDATA, &mut card) {
        card = Default::default();
    }
    (node, card)
}

fn told(figure: u64) -> Option<u64> {
    (figure != 0).then_some(figure)
}

fn mhz(hertz: u64) -> Option<u64> {
    told(hertz / 1_000_000)
}

fn kernel_figures(node: &D3DKMT_NODE_PERFDATA, card: &D3DKMT_ADAPTER_PERFDATA, watts: Option<u64>) -> Figures {
    [
        mhz(node.Frequency),
        told(node.Voltage.into()),
        mhz(card.MemoryFrequency),
        // Tenths of a percent.
        told(card.Power.into()).filter(|_| watts.is_none()),
        watts.map(|watts| watts * 10),
        // Tenths of a degree.
        told(u64::from(card.Temperature) / 10),
    ]
}

fn number(file: PathBuf) -> Option<u64> {
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

/// The sensor folder of the card with these PCI ids below `cards`.
fn linux_sensors(cards: &Path, ids: (u32, u32)) -> Option<PathBuf> {
    linux_cards(cards, ids)
        .flat_map(|card| (0..LINUX_SENSORS).map(move |n| card.join("hwmon").join(format!("hwmon{n}"))))
        .find(|folder| linux_figures(folder).iter().any(Option::is_some))
}

/// The figures of a sensor folder: hertz, millivolts, microwatts and
/// thousandths of a degree. Which of the two power files exists depends on the
/// card.
fn linux_figures(folder: &Path) -> Figures {
    let of = |name: &str| number(folder.join(name));
    [
        of("freq1_input").and_then(mhz),
        of("in0_input").and_then(told),
        of("freq2_input").and_then(mhz),
        None,
        of("power1_average").or_else(|| of("power1_input")).and_then(|microwatts| told(microwatts / 100_000)),
        of("temp1_input").and_then(|thousandths| told(thousandths / 1_000)),
    ]
}

fn figure(out: &mut String, value: u64, tenths: bool) {
    let _ = if tenths { write!(out, " {}.{}", value / 10, value % 10) } else { write!(out, " {value}") };
}

/// Names what none of `readings` has.
fn missing(out: &mut String, readings: &[Figures]) {
    let has = |name: &str| ROWS.iter().enumerate().any(|(i, row)| row.0 == name && readings.iter().any(|r| r[i].is_some()));
    let mut names: Vec<&str> = ROWS.iter().map(|row| row.0).filter(|name| !has(name)).collect();
    names.dedup();
    if !names.is_empty() {
        let _ = write!(out, "; not told: {}", names.join(", "));
    }
}

/// One reading: `core 2480 MHz, core voltage 1010 mV, ...`.
fn words(figures: &Figures) -> String {
    let mut out = String::new();
    for ((name, unit, tenths), value) in ROWS.iter().zip(figures) {
        if let Some(value) = value {
            out.push_str(if out.is_empty() { "" } else { ", " });
            out.push_str(name);
            figure(&mut out, *value, *tenths);
            let _ = write!(out, " {unit}");
        }
    }
    missing(&mut out, std::slice::from_ref(figures));
    out
}

fn report_text(last: Option<Figures>, age_ms: u64) -> String {
    last.map_or_else(|| "card clocks: not read".to_owned(), |last| format!("card clocks (read {age_ms} ms ago): {}", words(&last)))
}

fn seconds_text(seconds: &[Figures], age_ms: u64) -> String {
    if seconds.is_empty() {
        return report_text(None, 0);
    }
    let mut out = format!("the card's last {} answers, one a second, oldest first, the newest {age_ms} ms before:", seconds.len());
    for (row, (name, unit, tenths)) in ROWS.iter().enumerate() {
        if seconds.iter().all(|second| second[row].is_none()) {
            continue;
        }
        let _ = write!(out, " {name} {unit}");
        for second in seconds {
            match second[row] {
                Some(value) => figure(&mut out, value, *tenths),
                None => out.push_str(" -"),
            }
        }
        out.push(';');
    }
    out.pop();
    missing(&mut out, seconds);
    out
}

fn age_ms() -> u64 {
    now_ms().saturating_sub(READ_AT.load(Ordering::Relaxed))
}

/// The last reading, for every stop; asks nobody.
pub(crate) fn report() -> String {
    report_text(RING.last().map(unpacked), age_ms())
}

fn minute_text(report: String, slowest_us: u64) -> String {
    format!("{report}; the slowest reading since the last line took {}.{} ms", slowest_us / 1_000, slowest_us % 1_000 / 100)
}

/// The last reading and the longest one took, for the line a minute, which
/// begins the next minute's longest; asks nobody.
pub(crate) fn minute() -> String {
    minute_text(report(), SLOWEST_US.swap(0, Ordering::Relaxed))
}

/// The seconds before a device loss; asks nobody.
#[cold]
pub(crate) fn seconds() -> String {
    let seconds: Vec<Figures> = RING.kept().into_iter().map(unpacked).collect();
    seconds_text(&seconds, age_ms())
}

/// The first device's card: its adapter and PCI ids.
static CARD: OnceLock<(LUID, (u32, u32))> = OnceLock::new();

/// The frame limits set in the driver's panel for every program, asked now;
/// `None`: none is on, or the driver does not tell (only AMD's does). For the
/// benchmark: the call goes into the driver.
pub fn driver_frame_limits() -> Option<String> {
    let (luid, ids) = *CARD.get()?;
    match Source::open(luid, ids)? {
        Source::Kernel(_, library) => library?.frame_limits(),
        Source::Linux(_) => None,
    }
}

/// The newest reading, for the blocks of an A/B trial: atomics only.
#[cfg(feature = "telemetry")]
fn newest() -> Figures {
    RING.last().map_or([None; COUNT], unpacked)
}

/// Starts the reader for the first device's card.
pub(crate) fn started(budget: &Budget) {
    let Some((luid, ids)) = budget.luid().zip(budget.pci_ids()) else { return };
    #[cfg(feature = "telemetry")]
    enginehook_telemetry::ab::set_sampler((newest, ["core_mhz", "core_mv", "memory_mhz", "power_pct_x10", "power_w_x10", "temperature_c"]));
    CARD.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("card-clocks".into()).spawn(move || match Source::open(luid, ids) {
            Some(source) => run(&source),
            None => none_told(),
        });
        if spawned.is_err() {
            tracing::warn!("card clocks: the reader's thread did not start");
        }
        (luid, ids)
    });
}

fn none_told() {
    enginehook_contract::elog!(perf, info, "card clocks: neither the system nor the driver tells them");
}

/// Asks and keeps; `None` once the device is lost, also when it went during
/// the call: that answer may be the reset card's.
fn round(source: &Source) -> Option<bool> {
    if crate::removal::lost() {
        return None;
    }
    let began = std::time::Instant::now();
    let figures = source.read();
    SLOWEST_US.fetch_max(began.elapsed().as_micros() as u64, Ordering::Relaxed);
    if crate::removal::lost() {
        return None;
    }
    let kept = keep(&RING, &figures);
    if kept {
        READ_AT.store(now_ms(), Ordering::Relaxed);
    }
    Some(kept)
}

/// Reads the tuning; a change is a line at once.
fn tuning(source: &Source) {
    let tuning = source.tuning();
    if !crate::removal::lost()
        && let Some(line) = card_tuning::keep(tuning)
    {
        enginehook_contract::elog!(perf, warn, "{line}");
    }
}

/// Reads until the device is lost, or for good when the first readings had
/// nothing at all.
fn run(source: &Source) {
    let mut tries = 0;
    loop {
        match round(source) {
            None => return,
            Some(true) => break,
            Some(false) => tries += 1,
        }
        if tries == FIRST_TRIES {
            return none_told();
        }
        std::thread::sleep(EVERY);
    }
    tuning(source);
    if let Some(first) = RING.last() {
        enginehook_contract::elog!(perf, info, "card clocks at the start: {}; {}", words(&unpacked(first)), card_tuning::at_the_start());
    }
    for second in 1u32.. {
        std::thread::sleep(EVERY);
        if round(source).is_none() {
            return;
        }
        if second % TUNING_EVERY == 0 {
            tuning(source);
        }
    }
}

#[cfg(test)]
#[path = "tests/card_clocks.rs"]
mod tests;
