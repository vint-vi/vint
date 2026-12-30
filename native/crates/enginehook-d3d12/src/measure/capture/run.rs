//! The capture at the queue: the listed program's native list part comes up
//! in a submission, and our own list runs in its place.
//!
//! Our list copies what the call can write (as far as it is known), runs the
//! same call under the same state with the instrumented program, and copies
//! the written memory and the record. The queue thread then waits for it,
//! bounded, and compares the record with what was copied: every slot the
//! program went through must be known, live and, when writable, copied before
//! the call. Inputs the call cannot have written are copied by a second list.
//! If the first list cannot be recorded, the title's own part runs as it is;
//! once it ran, the title's part is skipped (its work is done).

use std::collections::{BTreeMap, BTreeSet};
use std::mem::ManuallyDrop;
use std::sync::Mutex;

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use super::bound::{Call, RootSet, State};
use super::copies::{Copies, Print, full_barrier};
use super::extent::{self, Extent, Piece};
use super::file::{self, Arg, Capture, Target, View};
use super::instrument::{RECORD_BYTES, SAMPLER_SLOTS, Touched, VIEW_SLOTS};
use super::programs::{self, Instrumented, Learned, Pending, Pso};
use super::registry::{self, Descriptor, Kind, Resource, lock, raw};
use super::roots::Source;
use crate::resource::buffer::committed_buffer;

/// The heaps or the device interfaces a capture needs are not there.
pub const NOT_READY: &str = "capture-device-not-ready";
/// The capture's list was refused by the host.
pub const LIST: &str = "capture-list-refused";
/// The card did not finish the capture's list in time.
pub const TIMEOUT: &str = "capture-gpu-timeout";
/// The program used a descriptor index past the heap.
pub const OVERFLOW: &str = "capture-slot-out-of-heap";
/// Call after call wrote through slots the ones before had not named.
pub const UNPREDICTED: &str = "capture-writes-not-predicted";
/// A texture whose layout is not known, or that a compute queue cannot copy.
pub const LAYOUT: &str = "capture-texture-layout";
/// The inputs are more than one capture may hold.
pub const TOO_LARGE: &str = "capture-too-large";
/// A root argument the program reads was never set.
pub const ARGUMENT: &str = "capture-root-argument-unset";
/// The call's own list part holds more than the call.
pub const NOT_ALONE: &str = "capture-call-not-alone";
/// The indirect arguments are empty, or past their buffer.
pub const INDIRECT: &str = "capture-indirect-arguments";

/// Bytes one capture may copy.
const MAX_BYTES: u64 = 4 << 30;
/// The longest wait for one list of ours.
const WAIT_MS: u32 = 4000;
/// Calls tried for one capture before it is given up.
pub const TRIES: u32 = 24;
/// How far past a table's start a slot still counts as the table's.
const TABLE_REACH: u32 = 4096;

/// The two shader-visible heaps the title's lists bind.
pub struct Heaps {
    pub views: ID3D12DescriptorHeap,
    pub samplers: ID3D12DescriptorHeap,
    pub view_cpu: usize,
    pub view_gpu: u64,
    pub view_count: u32,
    pub view_step: u32,
    pub sampler_cpu: usize,
    pub sampler_count: u32,
    pub sampler_step: u32,
}

impl Heaps {
    pub(super) fn product() -> Option<Self> {
        let views = crate::descriptor::identity::get()?;
        let (range, samplers) = crate::descriptor::heaps::visible_sampler()?;
        Self::of(views.visible_heap(), samplers, range.cpu_start)
    }

    /// The heaps' own addresses.
    pub fn of(views: &ID3D12DescriptorHeap, samplers: &ID3D12DescriptorHeap, sampler_cpu: usize) -> Option<Self> {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY (all): live shader-visible heaps and a local out slot.
        unsafe {
            views.GetDevice(&mut device).ok()?;
            let device = device?;
            Some(Self {
                view_cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                view_gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                view_count: views.GetDesc().NumDescriptors,
                view_step: device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV),
                sampler_cpu,
                sampler_count: samplers.GetDesc().NumDescriptors,
                sampler_step: device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER),
                views: views.clone(),
                samplers: samplers.clone(),
            })
        }
    }

    fn view(&self, slot: u32) -> Option<Descriptor> {
        (slot < self.view_count).then(|| registry::descriptor(self.view_cpu + slot as usize * self.view_step as usize)).flatten()
    }

    fn sampler(&self, slot: u32) -> Option<Descriptor> {
        (slot < self.sampler_count).then(|| registry::descriptor(self.sampler_cpu + slot as usize * self.sampler_step as usize)).flatten()
    }

    fn bind(&self, list: &ID3D12GraphicsCommandList7) {
        // SAFETY: an open list and two live shader-visible heaps.
        unsafe { list.SetDescriptorHeaps(&[Some(self.views.clone()), Some(self.samplers.clone())]) };
    }
}

/// One capture at a time, whichever queue it is on.
static ONE: Mutex<()> = Mutex::new(());

/// Runs a submission's lists, with captures in place of the parts that hold a
/// listed call. Also moves the texture layouts the lists changed, in
/// submission order.
pub fn execute(
    queue: &ID3D12CommandQueue,
    lists: &[Option<ID3D12CommandList>],
    run: &mut dyn FnMut(&[Option<ID3D12CommandList>]) -> crate::Result<()>,
) -> crate::Result<()> {
    if programs::dir().is_none() {
        return run(lists);
    }
    let ids: Vec<usize> = lists.iter().map(|l| l.as_ref().map_or(0, registry::identity)).collect();
    let mut start = 0;
    for (at, id) in ids.iter().enumerate() {
        let Some(pending) = programs::pending(*id) else { continue };
        if start < at {
            run(&lists[start..at])?;
            ids[start..at].iter().for_each(|id| registry::submitted(*id));
        }
        start = at;
        if registry::moved(*id) {
            pending.pso.program.refuse(NOT_ALONE);
            continue;
        }
        let taken = Heaps::product().is_some_and(|heaps| attempt(queue, &heaps, &pending));
        if taken {
            start = at + 1;
        }
    }
    if start < lists.len() {
        run(&lists[start..])?;
        ids[start..].iter().for_each(|id| registry::submitted(*id));
    }
    Ok(())
}

/// Runs `pending` in our own list. `false`: it did not run, the title's part must.
fn attempt(queue: &ID3D12CommandQueue, heaps: &Heaps, pending: &Pending) -> bool {
    let _one = lock(&ONE);
    let program = &pending.pso.program;
    let learned = {
        let mut state = lock(&program.state);
        if state.refused.is_some() || state.left == 0 {
            return false;
        }
        state.tries += 1;
        state.learned.clone()
    };
    let shot = Shot { queue, heaps, pso: &pending.pso, form: &pending.form, state: &pending.state, call: &pending.call };
    match shot.take(&learned) {
        Outcome::NotRun(why) => {
            if why.starts_with(LIST) || why.starts_with(NOT_READY) {
                program.refuse(&why);
            } else {
                program.retry(&why, TRIES);
            }
            false
        }
        Outcome::Refused(why) if why.starts_with(TIMEOUT) || why.starts_with(LIST) => {
            program.refuse(&why);
            true
        }
        Outcome::Refused(why) => {
            program.retry(&why, TRIES);
            true
        }
        Outcome::Learned(more) => {
            let why = format!("{UNPREDICTED}: {} writable slots learned", more.len());
            lock(&program.state).learned.extend(more);
            program.retry(&why, TRIES);
            true
        }
        Outcome::Taken(capture) => {
            let number = {
                let mut state = lock(&program.state);
                (state.left, state.taken, state.tries) = (state.left - 1, state.taken + 1, 0);
                state.taken
            };
            let (name, dir) = (program.name.clone(), programs::dir().unwrap_or_default().join(&program.name).join(number.to_string()));
            // Written aside: the queue goes on.
            std::thread::spawn(move || match capture.save(&dir) {
                Ok(()) => tracing::info!(target: "enginehook::capture", program = %name, number, "[capture] written"),
                Err(e) => tracing::error!(target: "enginehook::capture", program = %name, number, error = %e, "[capture] not written"),
            });
            true
        }
    }
}

/// How one attempt ended.
pub enum Outcome {
    /// Nothing ran: the title's own part must.
    NotRun(String),
    /// The call ran, the capture is refused.
    Refused(String),
    /// The call ran and wrote through slots nobody had copied.
    Learned(Vec<Learned>),
    Taken(Box<Capture>),
}

/// One call about to be taken.
pub struct Shot<'a> {
    pub queue: &'a ID3D12CommandQueue,
    pub heaps: &'a Heaps,
    pub pso: &'a Pso,
    pub form: &'a Instrumented,
    pub state: &'a State,
    pub call: &'a Call,
}

/// The extents of one side of the capture, with the copies that take them.
#[derive(Default)]
struct Side {
    copies: Copies,
    /// Copy index, buffer, range in it.
    buffers: Vec<(usize, Resource, u64, u64)>,
    /// Copy index, texture, subresource.
    textures: Vec<(usize, Resource, u32)>,
    /// Heap ranges already taken, by heap (merged).
    held: BTreeMap<usize, Vec<(u64, u64)>>,
    held_subresources: BTreeSet<(usize, u32)>,
}

struct Lists {
    device: ID3D12Device,
    list: ID3D12GraphicsCommandList7,
    _allocator: ID3D12CommandAllocator,
    fence: ID3D12Fence,
    /// The same list, as the queue takes it.
    plain: ID3D12CommandList,
}

impl Side {
    /// Adds what `extent` reaches and nothing here holds yet.
    fn add(&mut self, device: &ID3D12Device, compute_queue: bool, extent: &Extent) -> Result<(), String> {
        match extent {
            Extent::Null => {}
            Extent::Buffer { resource, start, end, .. } => {
                let held = self.held.entry(resource.heap).or_default();
                let base = resource.heap_offset;
                let new = extent::without(&[(base + start, base + end)], held);
                let object = resource.object().ok_or(extent::DEAD)?;
                for (from, to) in new {
                    let at = self.copies.buffer(&object, from - base, to - from);
                    self.buffers.push((at, resource.clone(), from - base, to - base));
                    held.push((from, to));
                }
                *held = extent::merged(std::mem::take(held));
            }
            Extent::Texture { resource, subresources } => {
                let object = resource.object().ok_or(extent::DEAD)?;
                for index in subresources {
                    if !self.held_subresources.insert((resource.object, *index)) {
                        continue;
                    }
                    let layout = registry::layout(resource, *index).filter(|l| !compute_queue || on_compute(*l)).ok_or(LAYOUT)?;
                    let print = Print::of(device, &resource.desc, *index);
                    let at = self.copies.texture(&object, *index, layout, print);
                    self.textures.push((at, resource.clone(), *index));
                }
            }
        }
        if self.copies.bytes() > MAX_BYTES { Err(TOO_LARGE.to_owned()) } else { Ok(()) }
    }
}

/// Whether a compute list may take a texture out of `layout` and back.
fn on_compute(layout: D3D12_BARRIER_LAYOUT) -> bool {
    [
        D3D12_BARRIER_LAYOUT_COMMON,
        D3D12_BARRIER_LAYOUT_GENERIC_READ,
        D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
        D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
        D3D12_BARRIER_LAYOUT_COPY_SOURCE,
        D3D12_BARRIER_LAYOUT_COPY_DEST,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COMMON,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_GENERIC_READ,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_UNORDERED_ACCESS,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_SHADER_RESOURCE,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COPY_SOURCE,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COPY_DEST,
    ]
    .contains(&layout)
}

fn host<T>(result: windows::core::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("{LIST}: {e}"))
}

impl Shot<'_> {
    fn kind(&self) -> D3D12_COMMAND_LIST_TYPE {
        // SAFETY: a live queue.
        unsafe { self.queue.GetDesc() }.Type
    }

    fn lists(&self) -> Result<Lists, String> {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: live objects and local out slots.
        unsafe {
            host(self.queue.GetDevice(&mut device))?;
            let device = device.ok_or(NOT_READY)?;
            let allocator: ID3D12CommandAllocator = host(device.CreateCommandAllocator(self.kind()))?;
            let list: ID3D12GraphicsCommandList7 = host(device.CreateCommandList(0, self.kind(), &allocator, None))?;
            // All that can fail is made here: past this, only the card can.
            Ok(Lists { fence: host(device.CreateFence(0, D3D12_FENCE_FLAG_NONE))?, plain: host(list.cast())?, device, list, _allocator: allocator })
        }
    }

    /// Executes the closed list and waits for it. `Err` after a timeout: the
    /// list may still run, so everything it names is kept for good.
    fn wait(&self, lists: Lists, keep: impl Sized) -> Result<(), String> {
        // SAFETY: a closed list of this queue's kind; the fence and event
        // live for the wait. The queue only ever signals: it never waits on
        // anything of ours.
        let done = unsafe {
            self.queue.ExecuteCommandLists(&[Some(lists.plain.clone())]);
            let signalled = self.queue.Signal(&lists.fence, 1).is_ok();
            let event = CreateEventW(None, false, false, None);
            event.is_ok_and(|event| {
                let done = signalled && lists.fence.SetEventOnCompletion(1, event).is_ok() && WaitForSingleObject(event, WAIT_MS) == WAIT_OBJECT_0;
                if done {
                    let _ = CloseHandle(event);
                }
                done
            })
        };
        if !done {
            std::mem::forget((lists, keep));
            return Err(TIMEOUT.to_owned());
        }
        // SAFETY: a live device. A removed one signals every fence.
        host(unsafe { lists.device.GetDeviceRemovedReason() })
    }

    /// The tables bound at the call: parameter and first view slot.
    fn tables(&self) -> Vec<(u32, u32)> {
        let slot = |handle: u64| {
            let offset = handle.checked_sub(self.heaps.view_gpu)?;
            u32::try_from(offset / u64::from(self.heaps.view_step)).ok().filter(|slot| *slot < self.heaps.view_count)
        };
        self.state
            .root
            .iter()
            .filter_map(|set| match set {
                RootSet::Table { param, handle } => slot(*handle).map(|slot| (*param, slot)),
                // A table's base word is its byte offset in 32-byte console slots.
                RootSet::Constants { param, offset: 0, words } if words.len() == 1 => Some((*param, words[0] >> 5)),
                _ => None,
            })
            .filter(|(_, slot)| *slot < self.heaps.view_count)
            .collect()
    }

    /// The writable slots this call is expected to use.
    fn predicted(&self, learned: &BTreeSet<Learned>) -> BTreeMap<u32, (Descriptor, Extent)> {
        let tables = self.tables();
        let mut out = BTreeMap::new();
        for l in learned {
            let slot = match l {
                Learned::Slot(slot) => Some(*slot),
                Learned::Table { param, offset } => tables.iter().find(|(p, _)| p == param).map(|(_, base)| base + offset),
            };
            let found = slot.and_then(|slot| Some((slot, self.heaps.view(slot)?))).filter(|(_, d)| d.kind == Kind::Uav);
            // A stale slot is no error: only what the call reads must be known.
            if let Some((slot, d)) = found
                && let Ok(extent) = extent::extent(&d)
            {
                out.insert(slot, (d, extent));
            }
        }
        out
    }

    /// What `slot` is to the call, for a refusal: the kind of view it holds and
    /// the entry of the nearest bound table it is.
    fn entry(&self, slot: u32, d: &Descriptor) -> String {
        let near = self.tables().into_iter().filter(|(_, base)| *base <= slot && slot - base < TABLE_REACH).max_by_key(|(_, base)| *base);
        match near {
            Some((param, base)) => format!("{:?}, entry {} of the table of root parameter {param}", d.kind, slot - base),
            None => format!("{:?}, in no table of the call", d.kind),
        }
    }

    fn learn(&self, slots: &[u32]) -> Vec<Learned> {
        let tables = self.tables();
        slots
            .iter()
            .flat_map(|slot| {
                let near = tables.iter().filter(|(_, base)| base <= slot && slot - base < TABLE_REACH).max_by_key(|(_, base)| *base);
                [Some(Learned::Slot(*slot)), near.map(|(param, base)| Learned::Table { param: *param, offset: slot - base })]
            })
            .flatten()
            .collect()
    }

    fn view_of(&self, param: u32) -> Option<(bool, u64)> {
        self.state.root.iter().find_map(|set| match set {
            RootSet::View { param: p, uav, va } if *p == param => Some((*uav, *va)),
            _ => None,
        })
    }

    /// The targets a draw writes: colour views in order, then depth.
    fn targets(&self, device: &ID3D12Device) -> Result<Vec<(Descriptor, Extent)>, String> {
        let Some(raster) = &self.state.raster else { return Ok(Vec::new()) };
        let step = registry::increment(device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
        let handles = raster
            .colors
            .iter()
            .enumerate()
            .map(|(index, ptr)| if raster.single { raster.colors[0] + index * step } else { *ptr })
            .chain(raster.depth);
        handles
            .map(|at| {
                let d = registry::descriptor(at).ok_or(extent::UNKNOWN_SLOT)?;
                let extent = extent::extent(&d)?;
                Ok((d, extent))
            })
            .collect()
    }

    /// Runs the call and decides what became of it.
    pub fn take(&self, learned: &BTreeSet<Learned>) -> Outcome {
        let prepared = (|| {
            let lists = self.lists()?;
            let compute_queue = self.kind() == D3D12_COMMAND_LIST_TYPE_COMPUTE;
            let device = lists.device.clone();
            let predicted = self.predicted(learned);
            let targets = self.targets(&device)?;
            let (mut before, mut after) = (Side::default(), Side::default());
            let mut writes: Vec<Extent> = predicted.values().map(|(_, e)| e.clone()).chain(targets.iter().map(|(_, e)| e.clone())).collect();
            for set in &self.state.root {
                if let RootSet::View { param, uav: true, va } = set
                    && self.form.reduced.map.get(*param as usize).copied().flatten().is_some()
                {
                    writes.push(extent::address(*va, None, 16)?);
                }
            }
            for extent in &writes {
                before.add(&device, compute_queue, extent)?;
                after.add(&device, compute_queue, extent)?;
            }
            let indirect = self.indirect(&mut before)?;
            let record = Record::new(&device)?;
            self.heaps.bind(&lists.list);
            before.copies.record(&device, &lists.list)?;
            record.clear(&lists.list);
            let arguments = self.arguments(&device, &lists.list)?;
            self.state.apply(&lists.list, &self.form.root, &self.form.pso, &self.form.reduced.map);
            record.bind(&lists.list, self.state.raster.is_none(), self.form.reduced.record);
            self.issue(&lists.list, arguments.as_ref());
            after.copies.record(&device, &lists.list)?;
            record.copy(&lists.list);
            // SAFETY: the open list recorded above.
            host(unsafe { lists.list.Close() })?;
            Ok::<_, String>((lists, device, predicted, targets, before, after, indirect, record, arguments))
        })();
        let (lists, device, predicted, targets, before, after, indirect, record, arguments) = match prepared {
            Ok(ready) => ready,
            Err(why) => return Outcome::NotRun(why),
        };
        let keep = ManuallyDrop::new((before, after, record, arguments));
        if let Err(why) = self.wait(lists, ()) {
            // `keep` stays: the card may still use it.
            return Outcome::Refused(why);
        }
        let (before, after, record, _) = ManuallyDrop::into_inner(keep);
        let finish = || -> Result<Outcome, String> {
            let touched = Touched::read(&record.read()?);
            self.inside(&touched)?;
            let mut views = BTreeMap::new();
            let mut unknown = Vec::new();
            for (bit, source) in self.form.reduced.sources.iter().enumerate().filter(|(bit, _)| touched.bound(*bit)) {
                let _ = bit;
                if let Source::Table { param, offset } = source {
                    let base = self.tables().iter().find(|(p, _)| p == param).map(|(_, base)| *base).ok_or_else(|| format!("{ARGUMENT}: {param}"))?;
                    views.insert(base + offset, ());
                }
            }
            views.extend(touched.views.iter().map(|slot| (*slot, ())));
            let mut found: BTreeMap<u32, (Descriptor, Extent)> = BTreeMap::new();
            for slot in views.into_keys() {
                let d = self.heaps.view(slot).ok_or_else(|| format!("{}: slot {slot}", extent::UNKNOWN_SLOT))?;
                if d.kind == Kind::Uav && !predicted.get(&slot).is_some_and(|(p, _)| p.desc == d.desc && p.resource == d.resource) {
                    unknown.push(slot);
                }
                found.insert(slot, (d, extent::extent(&d).map_err(|why| format!("{why}: slot {slot}, {}", self.entry(slot, &d)))?));
            }
            if !unknown.is_empty() {
                return Ok(Outcome::Learned(self.learn(&unknown)));
            }
            self.compose(&device, &touched, found, &targets, before, after, indirect).map(|c| Outcome::Taken(Box::new(c)))
        };
        finish().unwrap_or_else(Outcome::Refused)
    }

    /// Refuses a call that used an index past its heap, naming each.
    fn inside(&self, touched: &Touched) -> Result<(), String> {
        let (views, samplers) = (self.heaps.view_count, self.heaps.sampler_count);
        let sites = &self.form.legend.sites;
        let name = |site: u32| sites.get(site as usize).map_or("?", |s| s.text.as_str());
        let odd = touched.odd.iter().map(|(site, slot)| format!("slot {slot} ({})", name(*site)));
        let all: Vec<String> = odd.collect();
        if all.is_empty() {
            return Ok(());
        }
        Err(format!("{OVERFLOW}: {} of heaps {views}/{samplers}: {}", all.len(), all[..all.len().min(6)].join("; ")))
    }

    /// Plans the copies of an indirect call's records: argument copy, count copy.
    fn indirect(&self, side: &mut Side) -> Result<Option<(usize, Option<usize>)>, String> {
        let Call::Indirect { work, stride, max, arguments, count, first_word, .. } = self.call else { return Ok(None) };
        let bytes = if *first_word { 4 } else { u64::from(*stride) * u64::from(max.saturating_sub(1)) + work.words() as u64 * 4 };
        // SAFETY: live buffers the title passed.
        let width = |r: &ID3D12Resource| unsafe { r.GetDesc() }.Width;
        if *max == 0 || bytes > 1 << 24 || arguments.1 + bytes > width(&arguments.0) || count.as_ref().is_some_and(|(r, at)| at + 4 > width(r)) {
            return Err(INDIRECT.to_owned());
        }
        let records = side.copies.buffer(&arguments.0, arguments.1, bytes);
        Ok(Some((records, count.as_ref().map(|(r, at)| side.copies.buffer(r, *at, 4)))))
    }

    /// The record of a mesh execute whose later words are no counts: our own.
    fn arguments(&self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList7) -> Result<Option<(ID3D12Resource, ID3D12Resource)>, String> {
        let Call::Indirect { arguments, first_word: true, .. } = self.call else { return Ok(None) };
        let ones = upload(device, &[1u32.to_le_bytes(), 1u32.to_le_bytes()].concat())?;
        let own = buffer(device, D3D12_HEAP_TYPE_DEFAULT, 256, D3D12_RESOURCE_FLAG_NONE)?;
        // SAFETY: an open list; live buffers; ranges inside them.
        unsafe {
            list.CopyBufferRegion(&own, 0, &arguments.0, arguments.1, 4);
            list.CopyBufferRegion(&own, 4, &ones, 0, 8);
        }
        full_barrier(list);
        Ok(Some((own, ones)))
    }

    fn issue(&self, list: &ID3D12GraphicsCommandList7, own: Option<&(ID3D12Resource, ID3D12Resource)>) {
        // SAFETY: an open list with the call's whole state; the title's own
        // counts and live objects.
        unsafe {
            match self.call {
                Call::Dispatch([x, y, z]) => list.Dispatch(*x, *y, *z),
                Call::DispatchMesh([x, y, z]) => list.DispatchMesh(*x, *y, *z),
                Call::Draw([a, b, c, d]) => list.DrawInstanced(*a, *b, *c, *d),
                Call::DrawIndexed([a, b, c, d, e]) => list.DrawIndexedInstanced(*a, *b, *c, *d as i32, *e),
                Call::Indirect { signature, max, arguments, count, .. } => match own {
                    Some((own, _)) => list.ExecuteIndirect(signature, *max, own, 0, None::<&ID3D12Resource>, 0),
                    None => {
                        list.ExecuteIndirect(signature, *max, &arguments.0, arguments.1, count.as_ref().map(|c| &c.0), count.as_ref().map_or(0, |c| c.1));
                    }
                },
            }
        }
    }

    /// Copies the inputs the call did not write and puts the capture together.
    #[allow(clippy::too_many_arguments)]
    fn compose(
        &self,
        device: &ID3D12Device,
        touched: &Touched,
        views: BTreeMap<u32, (Descriptor, Extent)>,
        targets: &[(Descriptor, Extent)],
        before: Side,
        after: Side,
        indirect: Option<(usize, Option<usize>)>,
    ) -> Result<Capture, String> {
        // Root views the program read. A root view has no size: all that
        // follows it in its buffer is taken.
        let mut roots = Vec::new();
        for (bit, source) in self.form.reduced.sources.iter().enumerate() {
            let Source::View { param } = source else { continue };
            if !touched.bound(bit) {
                continue;
            }
            let (uav, va) = self.view_of(*param).ok_or_else(|| format!("{ARGUMENT}: {param}"))?;
            roots.push((*param, uav, extent::address(va, None, 16)?));
        }
        let mut geometry = Vec::new();
        if let Some(raster) = &self.state.raster {
            let indexed = matches!(self.call, Call::DrawIndexed(_) | Call::Indirect { work: file::Work::DrawIndexed, .. });
            if let Some(v) = raster.index.filter(|v| indexed && v.SizeInBytes > 0) {
                geometry.push((u32::MAX, extent::address(v.BufferLocation, Some(u64::from(v.SizeInBytes)), 4)?));
            }
            let slots: BTreeSet<u32> = self.pso.fixed.iter().flat_map(|f| f.elements.iter().map(|e| e.fields[2])).collect();
            for (slot, v) in raster.vertex.iter().filter(|(slot, v)| slots.contains(slot) && v.SizeInBytes > 0) {
                geometry.push((*slot, extent::address(v.BufferLocation, Some(u64::from(v.SizeInBytes)), 4)?));
            }
        }
        // Late copies: everything but what was taken before the call.
        let lists = self.lists()?;
        let compute_queue = self.kind() == D3D12_COMMAND_LIST_TYPE_COMPUTE;
        let mut late = Side { held: before.held.clone(), held_subresources: before.held_subresources.clone(), ..Side::default() };
        let all = || views.values().map(|(_, e)| e).chain(roots.iter().map(|(_, _, e)| e)).chain(geometry.iter().map(|(_, e)| e));
        for extent in all() {
            late.add(device, compute_queue, extent)?;
        }
        late.copies.record(device, &lists.list)?;
        // SAFETY: the open list recorded above.
        host(unsafe { lists.list.Close() })?;
        let late = ManuallyDrop::new(late);
        self.wait(lists, ())?;
        let late = ManuallyDrop::into_inner(late);

        let mut pieces: Vec<Piece> = Vec::new();
        for (extent, written) in all().map(|e| (e, false)).chain(before.buffers.iter().map(|_| (&Extent::Null, false))) {
            if let Extent::Buffer { resource, start, end, element } = extent
                && start < end
            {
                let base = resource.heap_offset;
                pieces.push(Piece { heap: resource.heap, start: base + start, end: base + end, element: *element, written });
            }
        }
        for (_, resource, start, end) in &before.buffers {
            let base = resource.heap_offset;
            pieces.push(Piece { heap: resource.heap, start: base + start, end: base + end, element: 1, written: true });
        }
        let clusters = extent::clusters(&pieces)?;
        let mut capture = Capture {
            program: self.pso.program.name.clone(),
            queue: self.kind().0,
            stages: self.pso.stages.clone(),
            root: self.pso.root.clone(),
            args: Vec::new(),
            call: file::Call::Dispatch([0; 3]),
            view_slots: self.heaps.view_count.min(VIEW_SLOTS),
            sampler_slots: self.heaps.sampler_count.min(SAMPLER_SLOTS),
            buffers: clusters
                .iter()
                .map(|c| file::Buffer { uav: c.written, before: vec![0; (c.end as i64 - c.base) as usize], ..file::Buffer::default() })
                .collect(),
            textures: Vec::new(),
            views: Vec::new(),
            samplers: Vec::new(),
            immediates: crate::descriptor::immediate::slots::snapshot().1,
            raster: None,
        };
        let place = |r: &Resource, at: u64| extent::locate(&clusters, r.heap, r.heap_offset + at);
        let mut textures: Vec<(usize, u64)> = Vec::new();
        for (side, is_after) in [(&before, false), (&late, false), (&after, true)] {
            let data = side.copies.read()?;
            for (copy, resource, start, _) in &side.buffers {
                let (buffer, offset) = place(resource, *start).ok_or(extent::ADDRESS)?;
                let kept = &mut capture.buffers[buffer];
                kept.heap = [resource.props.Type.0, resource.props.CPUPageProperty.0, resource.props.MemoryPoolPreference.0];
                let bytes = &data[*copy];
                if is_after {
                    kept.after.push((offset, bytes.clone()));
                } else {
                    kept.before[offset as usize..offset as usize + bytes.len()].copy_from_slice(bytes);
                }
            }
            for (copy, resource, index) in &side.textures {
                let key = (resource.object, resource.generation);
                let at = textures.iter().position(|t| *t == key).unwrap_or_else(|| {
                    textures.push(key);
                    capture.textures.push(file::Texture {
                        desc: raw(&resource.desc),
                        layouts: (0..resource.subresources()).map(|s| registry::layout(resource, s).unwrap_or_default().0).collect(),
                        cast: resource.cast,
                        before: Vec::new(),
                        after: Vec::new(),
                    });
                    textures.len() - 1
                });
                let kept = &mut capture.textures[at];
                let side = if is_after { &mut kept.after } else { &mut kept.before };
                side.push((*index, data[*copy].clone()));
            }
            if !is_after && let (Some((records, count)), Call::Indirect { work, stride, max, first_word, .. }) = (indirect, self.call)
                && std::ptr::eq(side, &before)
            {
                let mut records = data[records].clone();
                if *first_word {
                    records.extend([1u32.to_le_bytes(), 1u32.to_le_bytes()].concat());
                }
                let count = count.and_then(|c| data[c].as_slice().try_into().ok()).map_or(*max, |c| u32::from_le_bytes(c).min(*max));
                capture.call = file::Call::Indirect { work: *work, stride: *stride, count, records };
            }
        }
        match self.call {
            Call::Dispatch(n) => capture.call = file::Call::Dispatch(*n),
            Call::DispatchMesh(n) => capture.call = file::Call::DispatchMesh(*n),
            Call::Draw(n) => capture.call = file::Call::Draw(*n),
            Call::DrawIndexed(n) => capture.call = file::Call::DrawIndexed(*n),
            Call::Indirect { .. } => {}
        }
        let view = |slot: u32, d: &Descriptor, extent: &Extent| -> Result<View, String> {
            let mut view = View { slot, kind: d.kind as u32, target: Target::Null, desc: d.desc };
            match extent {
                Extent::Buffer { resource, start, end, element } if start < end => {
                    let (buffer, offset) = place(resource, *start).ok_or(extent::ADDRESS)?;
                    view.target = Target::Buffer(buffer as u32);
                    rebase(&mut view, offset, (end - start) / element, *element);
                }
                Extent::Texture { resource, .. } => {
                    let at = textures.iter().position(|t| *t == (resource.object, resource.generation)).ok_or(extent::DEAD)?;
                    view.target = Target::Texture(at as u32);
                }
                _ => {}
            }
            Ok(view)
        };
        for (slot, (d, extent)) in &views {
            capture.views.push(view(*slot, d, extent)?);
        }
        for slot in &touched.samplers {
            let d = self.heaps.sampler(*slot).filter(|d| d.kind == Kind::Sampler).ok_or_else(|| format!("{}: sampler {slot}", extent::UNKNOWN_SLOT))?;
            capture.samplers.push((*slot, d.desc));
        }
        self.root_arguments(&mut capture, &roots, &place)?;
        if let Some(r) = &self.state.raster {
            let fixed = self.pso.fixed.clone().ok_or(NOT_READY)?;
            let (depth, colors) = targets.split_at(targets.len() - usize::from(r.depth.is_some()));
            let (colors, depth) = (depth, colors);
            let mut index = None;
            let mut vertex = Vec::new();
            for (slot, extent) in &geometry {
                let Extent::Buffer { resource, start, end, .. } = extent else { continue };
                let (buffer, offset) = place(resource, *start).ok_or(extent::ADDRESS)?;
                let bytes = (end - start) as u32;
                if *slot == u32::MAX {
                    index = Some((buffer as u32, offset, bytes, r.index.map_or(0, |v| v.Format.0)));
                } else {
                    let stride = r.vertex.iter().find(|(s, _)| s == slot).map_or(0, |(_, v)| v.StrideInBytes);
                    vertex.push((*slot, buffer as u32, offset, bytes, stride));
                }
            }
            capture.raster = Some(file::Raster {
                fixed,
                topology: r.topology,
                viewports: r.viewports.iter().map(|v| [v.TopLeftX, v.TopLeftY, v.Width, v.Height, v.MinDepth, v.MaxDepth]).collect(),
                scissors: r.scissors.iter().map(|s| [s.left, s.top, s.right, s.bottom]).collect(),
                blend_factor: r.blend,
                stencil: r.stencil,
                bounds: r.depth_bounds.map(|(a, b)| [a, b]),
                colors: colors.iter().enumerate().map(|(at, (d, e))| view(at as u32, d, e)).collect::<Result<_, _>>()?,
                depth: depth.first().map(|(d, e)| view(0, d, e)).transpose()?,
                index,
                vertex,
            });
        }
        Ok(capture)
    }

    /// Every root argument the call had: constants as they are, tables as
    /// slots, the views the program read as captured buffers.
    fn root_arguments(&self, capture: &mut Capture, roots: &[(u32, bool, Extent)], place: &dyn Fn(&Resource, u64) -> Option<(usize, u64)>) -> Result<(), String> {
        let tables = self.tables();
        for set in &self.state.root {
            match set {
                RootSet::Constants { param, offset, words } => {
                    capture.args.push(Arg::Constants { param: *param, offset: *offset, words: words.clone() });
                }
                RootSet::Table { param, .. } => {
                    if let Some((_, slot)) = tables.iter().find(|(p, _)| p == param) {
                        capture.args.push(Arg::Table { param: *param, slot: *slot });
                    }
                }
                RootSet::View { param, uav, .. } => {
                    if let Some((_, _, Extent::Buffer { resource, start, .. })) = roots.iter().find(|(p, _, _)| p == param) {
                        let (buffer, offset) = place(resource, *start).ok_or(extent::ADDRESS)?;
                        capture.args.push(Arg::View { param: *param, class: u32::from(*uav), buffer: buffer as u32, offset });
                    }
                }
            }
        }
        Ok(())
    }
}

/// Moves a buffer view's description to its captured buffer: `offset` bytes
/// in, over `count` elements.
fn rebase(view: &mut View, offset: u64, count: u64, element: u64) {
    // SAFETY: the kind names the type the bytes were noted from; the target
    // is a buffer, so the buffer arm is the live one.
    unsafe {
        match Kind::of(view.kind) {
            Some(Kind::Srv) => {
                let mut desc: D3D12_SHADER_RESOURCE_VIEW_DESC = registry::unraw(&view.desc);
                desc.Anonymous.Buffer.FirstElement = offset / element;
                desc.Anonymous.Buffer.NumElements = count as u32;
                view.desc = raw(&desc);
            }
            Some(Kind::Uav) => {
                let mut desc: D3D12_UNORDERED_ACCESS_VIEW_DESC = registry::unraw(&view.desc);
                desc.Anonymous.Buffer.FirstElement = offset / element;
                desc.Anonymous.Buffer.NumElements = count as u32;
                view.desc = raw(&desc);
            }
            Some(Kind::Cbv) => {
                let mut desc: D3D12_CONSTANT_BUFFER_VIEW_DESC = registry::unraw(&view.desc);
                desc.BufferLocation = offset;
                view.desc = raw(&desc);
            }
            _ => {}
        }
    }
}

/// One committed buffer.
pub fn buffer(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> Result<ID3D12Resource, String> {
    let state = match heap {
        D3D12_HEAP_TYPE_UPLOAD => D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_HEAP_TYPE_READBACK => D3D12_RESOURCE_STATE_COPY_DEST,
        _ => D3D12_RESOURCE_STATE_COMMON,
    };
    committed_buffer(device, heap, state, bytes, flags).map_err(|e| format!("{}: {e}", super::copies::STAGING))
}

/// An upload buffer that holds `bytes`.
pub fn upload(device: &ID3D12Device, bytes: &[u8]) -> Result<ID3D12Resource, String> {
    let made = buffer(device, D3D12_HEAP_TYPE_UPLOAD, (bytes.len() as u64).max(256), D3D12_RESOURCE_FLAG_NONE)?;
    let mut at = std::ptr::null_mut();
    // SAFETY: an upload buffer at least `bytes` long, mapped for the copy.
    unsafe {
        host(made.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut at)))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast::<u8>(), bytes.len());
        made.Unmap(0, None);
    }
    Ok(made)
}

/// The record of one run: the UAV, its zeros and where the CPU reads it.
pub struct Record {
    uav: ID3D12Resource,
    zeros: ID3D12Resource,
    back: ID3D12Resource,
}

impl Record {
    pub fn new(device: &ID3D12Device) -> Result<Self, String> {
        let bytes = u64::from(RECORD_BYTES);
        Ok(Self {
            uav: buffer(device, D3D12_HEAP_TYPE_DEFAULT, bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)?,
            zeros: upload(device, &vec![0; bytes as usize])?,
            back: buffer(device, D3D12_HEAP_TYPE_READBACK, bytes, D3D12_RESOURCE_FLAG_NONE)?,
        })
    }

    pub fn clear(&self, list: &ID3D12GraphicsCommandList7) {
        // SAFETY: an open list; buffers of the same size.
        unsafe { list.CopyBufferRegion(&self.uav, 0, &self.zeros, 0, u64::from(RECORD_BYTES)) };
        full_barrier(list);
    }

    pub fn bind(&self, list: &ID3D12GraphicsCommandList7, compute: bool, param: u32) {
        // SAFETY: an open list whose signature has the UAV at `param`.
        unsafe {
            let va = self.uav.GetGPUVirtualAddress();
            if compute { list.SetComputeRootUnorderedAccessView(param, va) } else { list.SetGraphicsRootUnorderedAccessView(param, va) }
        }
    }

    pub fn copy(&self, list: &ID3D12GraphicsCommandList7) {
        full_barrier(list);
        // SAFETY: as in `clear`.
        unsafe { list.CopyBufferRegion(&self.back, 0, &self.uav, 0, u64::from(RECORD_BYTES)) };
    }

    /// The record, once the list has run.
    pub fn read(&self) -> Result<Vec<u8>, String> {
        let mut at = std::ptr::null_mut();
        let bytes = RECORD_BYTES as usize;
        // SAFETY: a readback buffer of `bytes`, mapped for the copy.
        unsafe {
            host(self.back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: bytes }), Some(&mut at)))?;
            let out = std::slice::from_raw_parts(at.cast::<u8>(), bytes).to_vec();
            self.back.Unmap(0, None);
            Ok(out)
        }
    }
}
