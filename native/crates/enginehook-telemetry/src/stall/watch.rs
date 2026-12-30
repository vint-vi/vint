//! The watchdog thread: reads the heartbeat, samples on a stall, writes
//! `stalls.tsv` and one log line per stall.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{
    Action, Causes, Detector, HEADER, HELD, Places, Sampler, StallConfig, doing, early_row, end_row, frame_threads, late_row, role,
    sample_row, summary,
};
use crate::perf::Heartbeat;

static STOPPED: AtomicBool = AtomicBool::new(false);

/// Starts the watchdog writing `path` (`stalls.tsv`). `title` names a title
/// address (`title+0x<rva> va=0x<va>`); `emit` writes one log line. Call
/// once.
pub fn start(path: &Path, title: fn(usize) -> Option<String>, emit: fn(&str)) {
    let config = StallConfig::default();
    let file = match std::fs::File::create(path) {
        Ok(file) => file,
        Err(error) => {
            emit(&format!("stall watchdog not started: {}: {error}", path.display()));
            return;
        }
    };
    let spawned = std::thread::Builder::new().name("telemetry-stall".into()).spawn(move || {
        let mut out = enginehook_contract::privacy::Lines::new(std::io::BufWriter::new(file));
        watch(&config, &crate::perf::heartbeat, &mut out, title, &STOPPED, &|line| emit(line));
    });
    match spawned {
        Ok(_) => emit(&format!(
            "stall watchdog on: threshold={}ms samples={} every {}ms, frame threads alone at {}ms",
            config.threshold.as_millis(),
            config.max_samples,
            config.interval.as_millis(),
            config.early.map_or(0, |early| early.as_millis())
        )),
        Err(error) => emit(&format!("stall watchdog not started: {error}")),
    }
}

/// Ends the watchdog (the title is ending: its last frames are no stall).
pub fn stop() {
    STOPPED.store(true, Ordering::Release);
}

/// One stall being written: each thread's last chain and switch count.
#[derive(Default)]
struct Seen {
    chains: HashMap<u32, String>,
    switches: HashMap<u32, u64>,
    frame_thread: Option<(u32, String)>,
    causes: Causes,
    /// Hard page faults of the process at the first sample.
    faults: Option<u32>,
}

/// The joined parts of a note that are not empty.
fn joined(parts: [&str; 2]) -> String {
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The watchdog loop until `stop`: polls `beat` every
/// [`StallConfig::poll`], samples every thread on a stall and writes the
/// rows to `out` (flushed per sample, so a run killed mid-freeze keeps
/// them).
pub fn watch(
    config: &StallConfig,
    beat: &dyn Fn() -> Heartbeat,
    out: &mut dyn Write,
    title: fn(usize) -> Option<String>,
    stop: &AtomicBool,
    emit: &dyn Fn(&str),
) {
    let _ = out.write_all(HEADER.as_bytes());
    let _ = out.flush();
    let mut detector = Detector::new(config);
    let mut sampler = Sampler::new();
    let mut places = Places::new(title);
    let started = Instant::now();
    let clock = (started, crate::clock::ticks());
    // The small sample's words for the log, until its frame ends.
    let mut early_line = String::new();
    let mut seen = Seen::default();
    let mut capped = false;
    let mut presents = 0;
    while !stop.load(Ordering::Acquire) {
        let before = Instant::now();
        std::thread::sleep(config.poll);
        seen.causes.late = seen.causes.late.max(before.elapsed().saturating_sub(config.poll));
        let now = started.elapsed();
        let heartbeat = beat();
        let presented = std::mem::replace(&mut presents, heartbeat.presents) != heartbeat.presents;
        match detector.poll(now.as_nanos() as u64, heartbeat.presents) {
            // A frame without a stall: its delays belong to no stall.
            Action::Nothing if presented => seen.causes.late = Duration::ZERO,
            Action::Nothing => {}
            Action::Sample { stall, index, stalled_ns } => {
                if stall > config.max_stalls {
                    if !capped {
                        capped = true;
                        emit(&format!("stall #{stall}: the per-run sample cap ({}) is reached; later stalls get only their end row", config.max_stalls));
                    }
                    continue;
                }
                if index == 0 {
                    seen = Seen { causes: Causes { late: seen.causes.late, ..Causes::default() }, ..Seen::default() };
                    places.refresh();
                    seen.faults = sampler.hard_faults();
                }
                let t_s = now.as_secs_f64();
                let pass = Instant::now();
                let at = crate::clock::ticks();
                let threads = sampler.sample(config.frames, &frame_threads(&heartbeat));
                seen.causes.pass = seen.causes.pass.max(pass.elapsed());
                // After the sample: every thread runs again.
                let rate = crate::clock::rate(clock, (pass, at));
                let note = super::sample_note();
                let mut rows = String::new();
                for thread in &threads {
                    let start = if thread.start == 0 { "-".to_string() } else { places.describe(thread.start, false) };
                    let role = role(thread.tid, &heartbeat, &start, places.exe_name());
                    let chain = places.chain(&thread.stack.frames);
                    let shown = if seen.chains.get(&thread.tid) == Some(&chain) { "=".to_string() } else { chain.clone() };
                    let held = thread.stack.held;
                    if held >= HELD && seen.causes.held.as_ref().is_none_or(|(most, ..)| *most < held) {
                        seen.causes.held = Some((held, thread.tid, chain.clone()));
                    }
                    let switches = thread.sched.map(|s| s.switches);
                    let delta = switches.zip(seen.switches.get(&thread.tid)).map(|(now, before)| now.saturating_sub(*before));
                    let note = joined([&doing(thread.tid, at, rate), &note]);
                    rows.push_str(&sample_row(stall, index, t_s, stalled_ns as f64 / 1e6, thread, role, &start, delta, &shown, &note));
                    if matches!(role, "frame" | "present") || (role == "begin" && seen.frame_thread.is_none()) {
                        seen.frame_thread = Some((thread.tid, chain.clone()));
                    }
                    seen.chains.insert(thread.tid, chain);
                    if let Some(n) = switches {
                        seen.switches.insert(thread.tid, n);
                    }
                }
                let _ = out.write_all(rows.as_bytes());
                let _ = out.flush();
            }
            Action::End { stall, since_ns, duration_ns, samples } => {
                let t_s = since_ns as f64 / 1e9;
                let ms = duration_ns as f64 / 1e6;
                let sampled = stall <= config.max_stalls;
                let samples = if sampled { samples } else { 0 };
                let _ = out.write_all(end_row(stall, samples, t_s, ms).as_bytes());
                let _ = out.flush();
                let frame = seen.frame_thread.as_ref().filter(|_| sampled).map(|(tid, chain)| (*tid, chain.as_str()));
                seen.causes.faults = seen.faults.zip(sampler.hard_faults()).map(|(before, now)| now.wrapping_sub(before));
                emit(&format!("{} {}", summary(stall, t_s, ms, samples, frame, 8), seen.causes.line(12)));
                if sampled && !early_line.is_empty() {
                    emit(&format!("stall #{stall} before it, {early_line}"));
                }
                early_line.clear();
                seen.causes = Causes::default();
            }
            Action::Early { early, stalled_ns } => {
                let at = crate::clock::ticks();
                let moment = Instant::now();
                let threads = sampler.sample_of(&frame_threads(&heartbeat), config.frames);
                let rate = crate::clock::rate(clock, (moment, at));
                let stalled_ms = stalled_ns as f64 / 1e6;
                places.refresh();
                let mut rows = String::new();
                early_line = format!("at {stalled_ms:.0}ms:");
                for thread in &threads {
                    let start = if thread.start == 0 { "-".to_string() } else { places.describe(thread.start, false) };
                    let role = role(thread.tid, &heartbeat, &start, places.exe_name());
                    let chain = places.chain(&thread.stack.frames);
                    let note = doing(thread.tid, at, rate);
                    let row = early_row(early, now.as_secs_f64(), stalled_ms, thread, role, &start, &chain, &note);
                    // The log names each thread by the row's own words.
                    let field = |n: usize| row.trim_end().split('\t').nth(n).unwrap_or("-").to_string();
                    let top: Vec<&str> = chain.split(" < ").take(4).collect();
                    early_line.push_str(&format!(" [{} {} {} {} {}: {}]", thread.tid, role, field(9), field(10), field(12), top.join(" < ")));
                    rows.push_str(&row);
                }
                let _ = out.write_all(rows.as_bytes());
                let _ = out.flush();
            }
            Action::Late { early, since_ns, duration_ns } => {
                let (t_s, ms) = (since_ns as f64 / 1e9, duration_ns as f64 / 1e6);
                let _ = out.write_all(late_row(early, t_s, ms).as_bytes());
                let _ = out.flush();
                emit(&format!("late frame #{early} t={t_s:.2}s {ms:.0}ms, its threads {early_line} (stalls.tsv)"));
                early_line.clear();
                seen.causes.late = Duration::ZERO;
            }
        }
    }
}
