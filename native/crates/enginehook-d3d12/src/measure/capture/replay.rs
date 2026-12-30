//! One capture run alone: variants of its programs over the same inputs,
//! timed in turns and compared byte for byte. Used by the `shader_replay`
//! example and by this module's tests.
//!
//! The card is left clean: one queue that never waits on a fence, one
//! submission in flight at a time, each short; after a removed device or a
//! submission that does not end, nothing more is submitted.

use std::time::Instant;

use crate::descriptor::immediate::slots::{self, IMMEDIATE_SAMPLER_BASE, ImmediateSampler};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use super::copies::full_barrier;
use super::file::Capture;
use super::instrument::Touched;
use super::programs::{Instrumented, build};
use super::roots::Source;
use super::run::{Record, buffer};
use super::scene::{QUEUE, Scene, expected};
use crate::pipeline::measure::captured;

/// The device is gone: the tool stops, nothing is tried again.
pub const REMOVED: &str = "replay-device-removed";
/// A submission did not end in time: the tool stops.
pub const HUNG: &str = "replay-gpu-timeout";
/// The host refused the replay's own list, queue or query.
pub const HOST: &str = "replay-host-refused";
/// A variant reads through something the captured program did not.
pub const NOT_CAPTURED: &str = "replay-input-not-captured";
/// The immediate samplers of the capture clash with this process's.
pub const SAMPLERS: &str = "replay-immediate-samplers-clash";

/// The most calls one submission holds.
const MAX_CALLS: u32 = 64;

/// One set of programs to run.
#[derive(Clone, Debug)]
pub struct Variant {
    pub name: String,
    /// Stage kind and DXIL.
    pub stages: Vec<(String, Vec<u8>)>,
}

impl Variant {
    /// The programs the pipeline was created with in the captured run.
    pub fn captured(c: &Capture) -> Self {
        Self { name: "captured".to_owned(), stages: c.stages.iter().map(|s| (s.kind.clone(), s.dxil.clone())).collect() }
    }

    /// The title's programs through this build's translator.
    pub fn translated(c: &Capture) -> Result<Self, String> {
        claim_samplers(c)?;
        Ok(Self { name: "translated".to_owned(), stages: captured::translate(&c.stages, c.raster.as_ref().map(|r| &r.fixed))? })
    }

    /// The captured programs with some stages given.
    pub fn given(c: &Capture, name: &str, stages: Vec<(String, Vec<u8>)>) -> Result<Self, String> {
        let mut out = Self::captured(c);
        name.clone_into(&mut out.name);
        for (kind, dxil) in stages {
            let held = out.stages.iter_mut().find(|(k, _)| *k == kind).ok_or_else(|| format!("{NOT_CAPTURED}: stage {kind}"))?;
            held.1 = dxil;
        }
        Ok(out)
    }
}

/// Books the capture's literal samplers in this process, so a translation
/// names the slots the capture has.
fn claim_samplers(c: &Capture) -> Result<(), String> {
    match slots::restore(&c.immediates).1 {
        0 => Ok(()),
        clash => Err(format!("{SAMPLERS}: {clash}")),
    }
}

/// How long and how often.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Rounds kept, after `warm` more.
    pub rounds: usize,
    pub warm: usize,
    /// Card time one submission aims at.
    pub submit_ms: f64,
    /// The longest one call may take before the capture is refused.
    pub call_ms: f64,
    /// The longest wait for one submission.
    pub wait_ms: u32,
    /// The software device takes seconds for a call the card does in a
    /// fraction of a millisecond: its queue has no time-out of Windows.
    pub queue: D3D12_COMMAND_QUEUE_FLAGS,
    /// Fix the card's clocks for the run (the caller made sure Windows allows
    /// it: the call removes the device where it does not).
    pub stable: bool,
}

impl Limits {
    pub const GPU: Self = Self { rounds: 40, warm: 6, submit_ms: 8.0, call_ms: 100.0, wait_ms: 1500, queue: D3D12_COMMAND_QUEUE_FLAG_NONE, stable: false };
    pub const WARP: Self = Self { rounds: 6, warm: 1, submit_ms: 8.0, call_ms: 20_000.0, wait_ms: 60_000, queue: D3D12_COMMAND_QUEUE_FLAG_DISABLE_GPU_TIMEOUT, stable: false };
}

/// One difference between two sets of results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    pub place: String,
    pub bytes: usize,
    pub first: usize,
    /// The 32-bit words that hold the first differing byte.
    pub words: (u32, u32),
    /// The same 32-bit words in another order: a list that many lanes append
    /// to is written differently at each run.
    pub reordered: bool,
}

/// `a` against `b`, byte for byte.
pub fn compare(names: &[String], a: &[Vec<u8>], b: &[Vec<u8>]) -> Vec<Difference> {
    let word = |d: &[u8], at: usize| {
        let at = at & !3;
        (0..4).fold(0, |w, i| w | u32::from(d.get(at + i).copied().unwrap_or(0)) << (8 * i))
    };
    let mut out = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let (a, b) = (a.get(index).map_or(&[][..], Vec::as_slice), b.get(index).map_or(&[][..], Vec::as_slice));
        if a == b {
            continue;
        }
        let differs = |at: &usize| a.get(*at) != b.get(*at);
        let longest = a.len().max(b.len());
        let bytes = (0..longest).filter(differs).count();
        let first = (0..longest).find(differs).unwrap_or(0);
        let sorted = |d: &[u8]| {
            let mut words: Vec<u32> = (0..d.len()).step_by(4).map(|at| word(d, at)).collect();
            words.sort_unstable();
            words
        };
        let reordered = a.len() == b.len() && sorted(a) == sorted(b);
        out.push(Difference { place: name.clone(), bytes, first, words: (word(a, first), word(b, first)), reordered });
    }
    out
}

/// Middle value; the order-statistic interval that holds the true median at
/// about 95 %.
pub fn median(values: &[f64]) -> (f64, f64, f64) {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n == 0 {
        return (0.0, 0.0, 0.0);
    }
    let mid = if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
    let half = 0.98 * (n as f64).sqrt();
    let low = ((n as f64 / 2.0 - half).floor().max(0.0)) as usize;
    let high = ((n as f64 / 2.0 + half).ceil() as usize).min(n - 1);
    (mid, v[low], v[high])
}

/// One variant's result.
#[derive(Clone, Debug)]
pub struct Lane {
    pub name: String,
    /// Microseconds a call: median, 10th and 90th percentile of the rounds.
    pub us: f64,
    pub spread: (f64, f64),
    /// Against the first lane, paired by round, in percent: median, interval.
    pub change: (f64, f64, f64),
    pub against_reference: Vec<Difference>,
    pub against_first: Vec<Difference>,
}

/// The whole answer for one capture.
#[derive(Clone, Debug)]
pub struct Report {
    pub program: String,
    pub calls: u32,
    /// The first lane run twice writes the same bytes.
    pub repeatable: bool,
    /// The smallest change this run tells from noise, in percent: how far a
    /// second lane of the very same program strays, or the widest interval.
    pub resolves: f64,
    /// Lane 0, then the others.
    pub lanes: Vec<Lane>,
}

impl Report {
    /// The verdict on lane `index` in one word or two.
    pub fn verdict(&self, index: usize) -> &'static str {
        let lane = &self.lanes[index];
        let (mid, low, high) = lane.change;
        if !lane.against_first.is_empty() {
            return if self.repeatable { "OUTPUT DIFFERS" } else { "not repeatable" };
        }
        match () {
            () if mid.abs() <= self.resolves || (low <= 0.0 && high >= 0.0) => "same",
            () if mid < 0.0 => "faster",
            () => "slower",
        }
    }
}

struct Queue {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList7,
    fence: ID3D12Fence,
    event: HANDLE,
    value: u64,
    wait_ms: u32,
    /// A submission failed: nothing more is submitted.
    dead: bool,
}

fn host<T>(result: windows::core::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("{HOST}: {e}"))
}

impl Queue {
    fn new(device: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE, flags: D3D12_COMMAND_QUEUE_FLAGS, wait_ms: u32) -> Result<Self, String> {
        if ![D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_LIST_TYPE_COMPUTE].contains(&kind) {
            return Err(QUEUE.to_owned());
        }
        // SAFETY: a live device and complete descriptions.
        unsafe {
            let allocator: ID3D12CommandAllocator = host(device.CreateCommandAllocator(kind))?;
            let list: ID3D12GraphicsCommandList7 = host(device.CreateCommandList(0, kind, &allocator, None))?;
            host(list.Close())?;
            Ok(Self {
                queue: host(device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, Flags: flags, ..Default::default() }))?,
                allocator,
                list,
                fence: host(device.CreateFence(0, D3D12_FENCE_FLAG_NONE))?,
                event: host(CreateEventW(None, false, false, None))?,
                value: 0,
                wait_ms,
                dead: false,
            })
        }
    }

    /// Records with `record`, submits and waits.
    fn run(&mut self, device: &ID3D12Device, record: impl FnOnce(&ID3D12GraphicsCommandList7) -> Result<(), String>) -> Result<(), String> {
        if self.dead {
            return Err(HUNG.to_owned());
        }
        // SAFETY: no submission of this allocator is in flight (each `run`
        // waits, and a failed one marks the queue dead).
        unsafe {
            host(self.allocator.Reset())?;
            host(self.list.Reset(&self.allocator, None))?;
        }
        let recorded = record(&self.list);
        // SAFETY: the list is open either way.
        host(unsafe { self.list.Close() })?;
        recorded?;
        self.dead = true;
        self.value += 1;
        // SAFETY: a closed list; the event lives as long as `self`.
        let done = unsafe {
            self.queue.ExecuteCommandLists(&[Some(host(self.list.cast())?)]);
            host(self.queue.Signal(&self.fence, self.value))?;
            host(self.fence.SetEventOnCompletion(self.value, self.event))?;
            WaitForSingleObject(self.event, self.wait_ms) == WAIT_OBJECT_0
        };
        // SAFETY: a live device interface.
        if let Err(e) = unsafe { device.GetDeviceRemovedReason() } {
            return Err(format!("{REMOVED}: {e}"));
        }
        if !done {
            // Windows resets a hung card after some seconds; leaving before
            // the work ended would hand it to the next process.
            // SAFETY: as above.
            let ended = unsafe { WaitForSingleObject(self.event, 15_000) } == WAIT_OBJECT_0;
            if !ended {
                // The card still uses our memory: no destructor may run.
                eprintln!("{HUNG}: the submission is still running; the process ends here");
                std::process::exit(3);
            }
            return Err(format!("{HUNG}: over {} ms", self.wait_ms));
        }
        self.dead = false;
        Ok(())
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        // Every submission was waited for in `run`: the queue is idle, and it
        // was never told to wait on a fence.
        // SAFETY: our own event.
        let _ = unsafe { CloseHandle(self.event) };
    }
}

struct Ready {
    name: String,
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

/// Runs a capture's variants. The first is the baseline.
pub struct Replay<'a> {
    device: ID3D12Device,
    capture: &'a Capture,
    scene: Scene,
    queue: Queue,
    lanes: Vec<Ready>,
    same: Vec<Option<u32>>,
}

impl<'a> Replay<'a> {
    pub fn new(device: &ID3D12Device, capture: &'a Capture, variants: &[Variant], limits: &Limits) -> Result<Self, String> {
        // Literal samplers a new translation booked, at their slots.
        let point_mip = crate::descriptor::sampler::aniso_point_mip(device);
        let samplers = slots::snapshot()
            .1
            .into_iter()
            .map(|(slot, bits)| {
                let sampler = ImmediateSampler::from_bits(bits);
                Ok((IMMEDIATE_SAMPLER_BASE + slot, crate::descriptor::immediate::sampler_desc(&sampler, point_mip)?))
            })
            .collect::<Result<Vec<_>, &'static str>>()?;
        let samplers: Vec<_> = samplers.into_iter().filter(|(slot, _)| *slot < capture.sampler_slots).collect();
        let (scene, fill) = Scene::new(device, capture, &samplers)?;
        let mut queue = Queue::new(device, D3D12_COMMAND_LIST_TYPE(capture.queue), limits.queue, limits.wait_ms)?;
        if limits.stable {
            // SAFETY: a live device; the caller checked that Windows allows it.
            host(unsafe { device.SetStablePowerState(true) })?;
        }
        queue.run(device, |list| {
            scene.fill(list, &fill);
            Ok(())
        })?;
        drop(fill);
        let mut out = Self { device: device.clone(), capture, scene, queue, lanes: Vec::new(), same: (0..64).map(Some).collect() };
        let allowed: Vec<u32> = samplers.iter().map(|(slot, _)| *slot).collect();
        for v in variants {
            out.admit(v, &allowed)?;
        }
        Ok(out)
    }

    /// Checks on the card that `v` reads only what was captured, then makes
    /// its plain pipeline.
    fn admit(&mut self, v: &Variant, samplers: &[u32]) -> Result<(), String> {
        let c = self.capture;
        let fixed = c.raster.as_ref().map(|r| &r.fixed);
        let stages: Vec<(&str, &[u8])> = v.stages.iter().map(|(kind, dxil)| (kind.as_str(), dxil.as_slice())).collect();
        let form: Instrumented = build(&self.device, &c.root, fixed, &stages, (c.view_slots, c.sampler_slots)).map_err(|e| format!("{}: {e}", v.name))?;
        // SAFETY: a live device and the capture's serialized signature.
        let root: ID3D12RootSignature = host(unsafe { self.device.CreateRootSignature(0, &c.root) })?;
        // Root arguments first: a missing one must not reach the card.
        for source in &form.reduced.sources {
            let set = |param: u32| {
                self.scene.state.root.iter().any(|set| match set {
                    super::bound::RootSet::Constants { param: p, .. } | super::bound::RootSet::View { param: p, .. } | super::bound::RootSet::Table { param: p, .. } => *p == param,
                })
            };
            let (Source::Constants { param } | Source::View { param } | Source::Table { param, .. }) = source;
            if !set(*param) {
                return Err(format!("{NOT_CAPTURED}: {}: root parameter {param}", v.name));
            }
        }
        let record = Record::new(&self.device)?;
        let scene = &self.scene;
        self.queue.run(&self.device, |list| {
            scene.heaps(list);
            scene.restore(list);
            record.clear(list);
            scene.state.apply(list, &form.root, &form.pso, &form.reduced.map);
            record.bind(list, !scene.raster, form.reduced.record);
            scene.issue(list);
            record.copy(list);
            Ok(())
        })?;
        let touched = Touched::read(&record.read()?);
        let tables = form.reduced.sources.iter().enumerate().filter(|(bit, _)| touched.bound(*bit)).filter_map(|(_, s)| match s {
            Source::Table { param, offset } => c.args.iter().find_map(|a| match a {
                super::file::Arg::Table { param: p, slot } if p == param => Some(slot + offset),
                super::file::Arg::Constants { param: p, words, .. } if p == param => words.first().map(|w| (w >> 5) + offset),
                _ => None,
            }),
            _ => None,
        });
        let view = touched.views.iter().copied().chain(tables).find(|slot| c.views.binary_search_by_key(slot, |v| v.slot).is_err());
        let sampler = touched.samplers.iter().find(|slot| !samplers.contains(slot) && !c.samplers.iter().any(|(at, _)| at == *slot));
        if !touched.odd.is_empty() || view.is_some() || sampler.is_some() {
            return Err(format!("{NOT_CAPTURED}: {}: view slot {view:?} sampler slot {sampler:?} past the heap {:?}", v.name, touched.odd));
        }
        let pso = captured::create(&self.device, &root, fixed, &stages)?;
        self.lanes.push(Ready { name: v.name.clone(), root, pso });
        Ok(())
    }

    /// One run of lane `index`: what it wrote.
    fn output(&mut self, index: usize) -> Result<Vec<Vec<u8>>, String> {
        let mut copies = self.scene.results();
        let (scene, lane, device, same) = (&self.scene, &self.lanes[index], &self.device, &self.same);
        self.queue.run(&self.device, |list| {
            scene.heaps(list);
            scene.restore(list);
            scene.state.apply(list, &lane.root, &lane.pso, same);
            scene.issue(list);
            copies.record(device, list)
        })?;
        copies.read()
    }

    /// Microseconds of each of `calls` calls of lane `index`.
    fn time(&mut self, index: usize, calls: u32, clock: &Clock) -> Result<Vec<f64>, String> {
        let (scene, lane, same) = (&self.scene, &self.lanes[index], &self.same);
        self.queue.run(&self.device, |list| {
            scene.heaps(list);
            for call in 0..calls {
                scene.restore(list);
                scene.state.apply(list, &lane.root, &lane.pso, same);
                clock.stamp(list, call * 2);
                scene.issue(list);
                full_barrier(list);
                clock.stamp(list, call * 2 + 1);
            }
            clock.resolve(list, calls * 2);
            Ok(())
        })?;
        clock.read(calls)
    }

    /// Compares and times every lane.
    pub fn run(&mut self, limits: &Limits) -> Result<Report, String> {
        let clock = Clock::new(&self.device, &self.queue.queue)?;
        // One call of each, alone, before any batch.
        for index in 0..self.lanes.len() {
            let us = self.time(index, 1, &clock)?[0];
            if us > limits.call_ms * 1000.0 {
                return Err(format!("{}: {} takes {us:.0} us", super::scene::UNBOUNDED, self.lanes[index].name));
            }
        }
        let expected = expected(self.capture);
        let names: Vec<String> = expected.iter().map(|(name, _)| name.clone()).collect();
        let reference: Vec<Vec<u8>> = expected.iter().map(|(_, d)| d.to_vec()).collect();
        let outputs = (0..self.lanes.len()).map(|i| self.output(i)).collect::<Result<Vec<_>, _>>()?;
        let repeatable = self.output(0)? == outputs[0];

        // Lane 0 again as the last lane: its distance from itself is the noise.
        let lanes = self.lanes.len();
        let lane_of = |turn: usize| if turn == lanes { 0 } else { turn };
        let started = Instant::now();
        let slowest = (0..lanes).map(|i| self.time(i, 1, &clock).map(|t| t[0])).collect::<Result<Vec<_>, _>>()?.into_iter().fold(0.0, f64::max);
        // The restores count too: they are part of the submission.
        let whole = (started.elapsed().as_secs_f64() * 1000.0 / lanes as f64).max(slowest / 1000.0);
        let calls = ((limits.submit_ms / whole.max(0.001)) as u32).clamp(1, MAX_CALLS);
        let mut times = vec![Vec::new(); lanes + 1];
        for round in 0..limits.warm + limits.rounds {
            for turn in 0..=lanes {
                // Each round starts at another lane, and every other round
                // goes backwards: no lane keeps a place.
                let turn = (turn + round / 2) % (lanes + 1);
                let turn = if round % 2 == 0 { turn } else { lanes - turn };
                let us = median(&self.time(lane_of(turn), calls, &clock)?).0;
                if round >= limits.warm {
                    times[turn].push(us);
                }
            }
        }
        let change = |lane: usize| {
            let paired: Vec<f64> = times[lane].iter().zip(&times[0]).map(|(b, a)| if *a > 0.0 { (b / a - 1.0) * 100.0 } else { 0.0 }).collect();
            median(&paired)
        };
        let noise = change(lanes);
        let widest = (1..lanes).map(change).chain([noise]).map(|(_, low, high)| (high - low) / 2.0).fold(0.0, f64::max);
        let resolves = widest.max(noise.0.abs()).max(noise.1.abs()).max(noise.2.abs());
        let percentile = |v: &[f64], p: f64| {
            let mut v = v.to_vec();
            v.sort_by(f64::total_cmp);
            v[((v.len() - 1) as f64 * p).round() as usize]
        };
        Ok(Report {
            program: self.capture.program.clone(),
            calls,
            repeatable,
            resolves,
            lanes: (0..lanes)
                .map(|i| Lane {
                    name: self.lanes[i].name.clone(),
                    us: median(&times[i]).0,
                    spread: (percentile(&times[i], 0.1), percentile(&times[i], 0.9)),
                    change: if i == 0 { (0.0, 0.0, 0.0) } else { change(i) },
                    against_reference: compare(&names, &outputs[i], &reference),
                    against_first: compare(&names, &outputs[i], &outputs[0]),
                })
                .collect(),
        })
    }
}

/// Timestamps of one submission.
struct Clock {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    us: f64,
}

impl Clock {
    fn new(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> Result<Self, String> {
        let count = MAX_CALLS * 2;
        let mut heap: Option<ID3D12QueryHeap> = None;
        // SAFETY: live objects, a complete description, a local out slot.
        unsafe {
            host(device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count, NodeMask: 0 }, &mut heap))?;
            Ok(Self {
                heap: heap.ok_or(HOST)?,
                back: buffer(device, D3D12_HEAP_TYPE_READBACK, u64::from(count) * 8, D3D12_RESOURCE_FLAG_NONE)?,
                us: 1e6 / host(queue.GetTimestampFrequency())? as f64,
            })
        }
    }

    fn stamp(&self, list: &ID3D12GraphicsCommandList7, index: u32) {
        // SAFETY: an open list; `index` is below the heap's count.
        unsafe { list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, index) };
    }

    fn resolve(&self, list: &ID3D12GraphicsCommandList7, count: u32) {
        // SAFETY: as in `stamp`; the readback buffer holds every query.
        unsafe { list.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, count, &self.back, 0) };
    }

    fn read(&self, calls: u32) -> Result<Vec<f64>, String> {
        let mut at = std::ptr::null_mut();
        // SAFETY: a readback buffer of `MAX_CALLS` pairs, written by the list
        // that has run.
        let stamps = unsafe {
            host(self.back.Map(0, None, Some(&mut at)))?;
            let out = std::slice::from_raw_parts(at.cast::<u64>(), calls as usize * 2).to_vec();
            self.back.Unmap(0, None);
            out
        };
        Ok(stamps.chunks_exact(2).map(|p| p[1].saturating_sub(p[0]) as f64 * self.us).collect())
    }
}
