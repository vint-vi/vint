//! The tuning that is set on the card: clocks, voltage and power limit as the
//! player or a tool left them, with the default beside what differs from it.
//! A card can lose it, or be run outside what it bears, and the clocks alone
//! do not tell which.
//!
//! On Windows AMD's own library answers ([`adl`]), on Linux the files of
//! amdgpu. Read by the thread of [`super::card_clocks`] at the start and once a
//! minute, never written; the last answer stays in atomics for a report.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_contract::progress::now_ms;

use crate::machine::memory::last_seconds::Ring;

pub(super) mod adl;

const COUNT: usize = 9;

/// The places in [`ROWS`].
mod row {
    pub(super) const CORE_LEAST: usize = 0;
    pub(super) const CORE_MOST: usize = 1;
    pub(super) const CORE_OFFSET: usize = 2;
    pub(super) const VOLTAGE: usize = 3;
    pub(super) const VOLTAGE_OFFSET: usize = 4;
    pub(super) const MEMORY_MOST: usize = 5;
    pub(super) const MEMORY_TIMING: usize = 6;
    pub(super) const POWER_SHARE: usize = 7;
    pub(super) const POWER_WATTS: usize = 8;
}

/// How a value is written.
#[derive(Clone, Copy)]
enum Form {
    Plain,
    /// A change from the default: always with its sign.
    Signed,
    /// Kept in tenths.
    Tenths,
}

const ROWS: [(&str, &str, Form); COUNT] = [
    ("core minimum", " MHz", Form::Plain),
    ("core maximum", " MHz", Form::Plain),
    ("core offset", " MHz", Form::Signed),
    ("voltage", " mV", Form::Plain),
    ("voltage offset", " mV", Form::Signed),
    ("memory maximum", " MHz", Form::Plain),
    ("memory timing level", "", Form::Plain),
    ("power limit", " %", Form::Signed),
    ("power limit", " W", Form::Tenths),
];

/// One setting, and its default where the driver tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Setting {
    value: i64,
    default: Option<i64>,
}

/// The settings a card has, in the order of [`ROWS`].
pub(super) type Tuning = [Option<Setting>; COUNT];

/// The last answers: values, then defaults, as two's complement.
static KEPT: Ring<{ 2 * COUNT }> = Ring::new();
/// When the newest was read.
static READ_AT: AtomicU64 = AtomicU64::new(0);
const MISSING: u64 = i64::MIN as u64;

fn packed(tuning: &Tuning) -> [u64; 2 * COUNT] {
    std::array::from_fn(|cell| {
        let setting = tuning[cell % COUNT];
        let figure = if cell < COUNT { setting.map(|s| s.value) } else { setting.and_then(|s| s.default) };
        figure.map_or(MISSING, |figure| figure as u64)
    })
}

fn unpacked(cells: [u64; 2 * COUNT]) -> Tuning {
    let figure = |cell: usize| (cells[cell] != MISSING).then_some(cells[cell] as i64);
    std::array::from_fn(|row| figure(row).map(|value| Setting { value, default: figure(COUNT + row) }))
}

fn figure(form: Form, value: i64) -> String {
    match form {
        Form::Plain => format!("{value}"),
        Form::Signed => format!("{value:+}"),
        Form::Tenths => format!("{}.{}", value / 10, value % 10),
    }
}

/// `core minimum 500 MHz, core maximum 3100 MHz (default 3005), ...`.
fn words(tuning: &Tuning) -> String {
    let mut out = String::new();
    for ((name, unit, form), setting) in ROWS.iter().zip(tuning) {
        let Some(setting) = setting else { continue };
        let _ = write!(out, "{}{name} {}{unit}", if out.is_empty() { "" } else { ", " }, figure(*form, setting.value));
        if let Some(default) = setting.default.filter(|default| *default != setting.value) {
            let _ = write!(out, " (default {})", figure(*form, default));
        }
    }
    if tuning.iter().flatten().all(|setting| setting.default == Some(setting.value)) {
        out.push_str("; all at the default");
    }
    out
}

/// What is no longer as it was: each setting with its old and new value.
fn changes(before: &Tuning, now: &Tuning) -> Option<String> {
    let mut out = String::new();
    for ((name, unit, form), (before, now)) in ROWS.iter().zip(before.iter().zip(now)) {
        if before.map(|s| s.value) == now.map(|s| s.value) {
            continue;
        }
        let said = |setting: &Option<Setting>| setting.map_or_else(|| "not told".to_owned(), |s| format!("{}{unit}", figure(*form, s.value)));
        let _ = write!(out, "{}{name} was {}, now {}", if out.is_empty() { "" } else { ", " }, said(before), said(now));
    }
    (!out.is_empty()).then_some(out)
}

/// Keeps an answer; the line to write when a setting changed since the last
/// one. No answer leaves the last one in place.
pub(super) fn keep(tuning: Option<Tuning>) -> Option<String> {
    let tuning = tuning?;
    let before = KEPT.last().map(unpacked);
    KEPT.push(&packed(&tuning));
    READ_AT.store(now_ms(), Ordering::Relaxed);
    let changed = changes(&before?, &tuning)?;
    Some(format!("the card's tuning changed while the game runs: {changed}; set now: {}", words(&tuning)))
}

fn report_text(tuning: Option<Tuning>, age_ms: u64) -> String {
    tuning.map_or_else(|| "tuning: not told".to_owned(), |tuning| format!("tuning set (read {} s ago): {}", age_ms / 1_000, words(&tuning)))
}

/// The last tuning read, for a stop and the removal report; asks nobody.
#[cold]
pub(crate) fn report() -> String {
    report_text(KEPT.last().map(unpacked), now_ms().saturating_sub(READ_AT.load(Ordering::Relaxed)))
}

/// A tuning as the line at the start words it.
pub(super) fn start_text(tuning: Option<Tuning>) -> String {
    tuning.map_or_else(|| "tuning: not told".to_owned(), |tuning| format!("tuning set: {}", words(&tuning)))
}

/// The tuning for the line at the start.
pub(super) fn at_the_start() -> String {
    start_text(KEPT.last().map(unpacked))
}

/// What amdgpu's files tell: `pp_od_clk_voltage` in the card's folder, which
/// exists where tuning is enabled, and the power limit among the sensors, in
/// microwatts. The file gives no default for a clock; an offset's is 0.
pub(super) fn linux(card: &Path, sensors: &Path) -> Option<Tuning> {
    let text = |file: std::path::PathBuf| std::fs::read_to_string(file).ok();
    let mut out = text(card.join("pp_od_clk_voltage")).map_or([None; COUNT], |text| linux_table(&text));
    let tenths = |name: &str| text(sensors.join(name))?.trim().parse::<i64>().ok().map(|microwatts| microwatts / 100_000);
    out[row::POWER_WATTS] = tenths("power1_cap").map(|value| Setting { value, default: tenths("power1_cap_default") });
    out.iter().any(Option::is_some).then_some(out)
}

/// The sections of `pp_od_clk_voltage` that hold what is set; the ranges and
/// the curves are passed over.
fn linux_table(text: &str) -> Tuning {
    let mut out = [None; COUNT];
    let mut section = "";
    for line in text.lines().map(str::trim) {
        if line.starts_with("OD_") {
            section = line.trim_end_matches(':');
            continue;
        }
        let (level, value) = line.split_once(':').unwrap_or(("", line));
        let (row, default) = match (section, level) {
            ("OD_SCLK", "0") => (row::CORE_LEAST, None),
            ("OD_SCLK", "1") => (row::CORE_MOST, None),
            ("OD_MCLK", "1") => (row::MEMORY_MOST, None),
            ("OD_SCLK_OFFSET", "") => (row::CORE_OFFSET, Some(0)),
            ("OD_VDDGFX_OFFSET", "") => (row::VOLTAGE_OFFSET, Some(0)),
            _ => continue,
        };
        let number = value.trim().trim_end_matches(|c: char| c.is_ascii_alphabetic());
        out[row] = number.parse().ok().map(|value| Setting { value, default });
    }
    out
}

#[cfg(test)]
#[path = "tests/card_tuning.rs"]
mod tests;
