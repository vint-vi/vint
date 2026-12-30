//! For the removal report: the pipelines used for the first time in the last
//! seconds, by pass, and what the driver compiled then.
//!
//! Written on paths that are cold already: a pipeline object's first bind, the
//! first bind of each variant of it, and the end of a compile of
//! [`super::super::prepare::compiling::LONG`] or more. Two fixed rings of atomics, no lock and
//! no allocation; read only when the device is lost, where an entry being
//! written is left out.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering, fence};

use enginehook_contract::progress::now_ms;

use super::super::prepare::compiling::{self, Origin};
use crate::measure::gpu_trail::{Programs, write_pass};

/// The variant of a pipeline a bind took, as bits; 0: the pipeline itself.
pub(crate) const LIMITED: u8 = 1;
pub(crate) const MASKED: u8 = 2;

/// First uses kept: a loading burst has a few hundred a second.
const USES: usize = 512;
/// Long compiles kept.
const COMPILES: usize = 32;
/// Passes told, and pipelines of each, newest first.
const PASSES_TOLD: usize = 24;
const TOLD_A_PASS: usize = 8;

/// The last `N` records of `W` words.
struct Ring<const W: usize, const N: usize> {
    next: AtomicU64,
    /// Per slot `2n + 1` while record `n` is written, `2n + 2` once whole.
    slots: [(AtomicU64, [AtomicU64; W]); N],
}

impl<const W: usize, const N: usize> Ring<W, N> {
    const fn new() -> Self {
        Self { next: AtomicU64::new(0), slots: [const { (AtomicU64::new(0), [const { AtomicU64::new(0) }; W]) }; N] }
    }

    fn push(&self, record: [u64; W]) {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let (stamp, words) = &self.slots[n as usize % N];
        stamp.store(2 * n + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        for (word, value) in words.iter().zip(record) {
            word.store(value, Ordering::Relaxed);
        }
        stamp.store(2 * n + 2, Ordering::Release);
    }

    /// The whole records, newest first, and whether older ones are gone.
    fn read(&self) -> (Vec<[u64; W]>, bool) {
        let next = self.next.load(Ordering::Acquire);
        let whole = |back| {
            let n = next - back;
            let (stamp, words) = &self.slots[n as usize % N];
            let before = stamp.load(Ordering::Acquire);
            let record = words.each_ref().map(|word| word.load(Ordering::Relaxed));
            fence(Ordering::Acquire);
            (before == 2 * n + 2 && stamp.load(Ordering::Relaxed) == before).then_some(record)
        };
        ((1..=next.min(N as u64)).filter_map(whole).collect(), next > N as u64)
    }
}

/// `[front, pixel, pass | form << 32, ms]`.
static FIRST: Ring<4, USES> = Ring::new();
/// `[name, shader bytes | who << 56, ms it took, ms it ended at]`.
static COMPILED: Ring<4, COMPILES> = Ring::new();

/// A list whose pass marker is `pass` bound `form` of the pipeline of
/// `programs` for the first time.
#[cold]
pub(crate) fn note(programs: Programs, pass: u32, form: u8) {
    FIRST.push([programs.front, programs.pixel, u64::from(pass) | u64::from(form) << 32, now_ms()]);
}

/// The pixel stage and form of every record whose first stage is `front`.
#[cfg(test)]
pub(crate) fn forms_of(front: u64) -> Vec<(u64, u8)> {
    FIRST.read().0.iter().filter(|r| r[0] == front).map(|r| (r[1], (r[2] >> 32) as u8)).collect()
}

/// A compile of [`compiling::LONG`] or more ended.
#[cold]
pub(in crate::pipeline) fn compiled(name: u64, bytes: u64, took_ms: u64, by: Origin) {
    COMPILED.push([name, bytes | (by as u64) << 56, took_ms, now_ms()]);
}

/// The lines of a removal report, of the last `window_ms`.
#[cold]
pub(crate) fn report(window_ms: u64) -> Vec<String> {
    let now = now_ms();
    let mut out = uses(&FIRST.read(), now, window_ms);
    out.push(compiles(&COMPILED.read().0, &compiling::running(), now, window_ms));
    out
}

fn uses((records, overwritten): &(Vec<[u64; 4]>, bool), now: u64, window_ms: u64) -> Vec<String> {
    let since = now.saturating_sub(window_ms);
    let recent: Vec<&[u64; 4]> = records.iter().filter(|r| r[3] >= since).collect();
    let mut passes: Vec<(u32, Vec<&[u64; 4]>)> = Vec::new();
    for record in &recent {
        let pass = record[2] as u32;
        match passes.iter_mut().find(|(of, _)| *of == pass) {
            Some((_, uses)) => uses.push(record),
            None => passes.push((pass, vec![record])),
        }
    }
    let mut head = format!("pipelines used for the first time in the last {window_ms} ms: {} in {} passes", recent.len(), passes.len());
    if *overwritten && recent.len() == records.len() {
        head.push_str(", and older ones no longer kept");
    }
    if passes.len() > PASSES_TOLD {
        let _ = write!(head, "; the {PASSES_TOLD} passes with the newest follow");
    }
    let mut out = vec![head];
    for (pass, uses) in passes.iter().take(PASSES_TOLD) {
        let mut line = "first used in ".to_owned();
        write_pass(&mut line, *pass);
        for (at, [front, pixel, of, ms]) in uses.iter().take(TOLD_A_PASS).enumerate() {
            line.push_str(if at == 0 { ": " } else { ", " });
            Programs { front: *front, pixel: *pixel }.write(&mut line);
            line.push_str(match (of >> 32) as u8 {
                0 => "",
                LIMITED => " (limited variant)",
                MASKED => " (masked variant)",
                _ => " (limited masked variant)",
            });
            let _ = write!(line, " {} ms ago", now.saturating_sub(*ms));
        }
        if uses.len() > TOLD_A_PASS {
            let _ = write!(line, ", and {} more", uses.len() - TOLD_A_PASS);
        }
        out.push(line);
    }
    out
}

fn compiles(ended: &[[u64; 4]], running: &str, now: u64, window_ms: u64) -> String {
    let mut out = "driver compiles running now (key:shader bytes:ms so far): ".to_owned();
    out.push_str(if running.is_empty() { "none" } else { running });
    let since = now.saturating_sub(window_ms);
    let recent: Vec<String> = ended
        .iter()
        .filter(|r| r[3] >= since)
        .map(|[name, of, took, at]| {
            let by = Origin::of((of >> 56) as u8).label();
            format!("{name:016x} ({by}, {} bytes) took {took} ms, ended {} ms ago", of & !(0xFF << 56), now.saturating_sub(*at))
        })
        .collect();
    let _ = write!(out, "; ended in the last {window_ms} ms, those of {} ms or more: ", compiling::LONG.as_millis());
    out.push_str(&if recent.is_empty() { "none".to_owned() } else { recent.join(", ") });
    out
}

#[cfg(test)]
#[path = "tests/first_used.rs"]
mod tests;
