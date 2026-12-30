//! The steps of a compute stretch: which dispatch of a list the GPU was in.
//! Diagnostics builds only.
//!
//! A stretch names the first and the last program of a list part; between
//! them a compute list runs up to a hundred others. Here every dispatch and
//! indirect execute of a compute list has its own two cells, written like the
//! stretch's: started (`MARKER_IN`) and finished (`MARKER_OUT`). The report
//! lists the steps of the compute stretches the GPU has not finished.
//!
//! The group counts of an indirect execute are the GPU's: its 12-byte record
//! is copied into a readback of this module right before the execute, between
//! two barriers that move the title's buffer from argument to copy access and
//! back, as `gpu_time::indirect_groups` does. The CPU fills the slot with ones
//! when the step is recorded, so a record that never arrived is told from a
//! copied one.

use std::fmt::Write as _;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7, ID3D12Resource,
    D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_GROUP,
    D3D12_BARRIER_GROUP_0, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_TYPE_BUFFER,
    D3D12_BUFFER_BARRIER, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_IN, D3D12_WRITEBUFFERIMMEDIATE_PARAMETER,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use super::{write_out, Programs, Stretch, TrailBlock, Write, TRAIL_SECOND, TRAIL_SHAPE};

/// Steps the ring tells apart: a frame has a few hundred.
pub const STEPS: usize = 16384;
/// The buffer's size: a started and a finished cell per step.
pub const STEP_BYTES: u64 = STEPS as u64 * 8;
/// The bytes of one argument slot (a 12-byte `D3D12_DISPATCH_ARGUMENTS`).
const RECORD_SLOT: u64 = 16;
const RECORD_BYTES: u64 = 12;
/// Steps one report line holds.
const LISTED: usize = 128;

/// What a step runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    /// The group counts of a direct dispatch.
    Dispatch([u32; 3]),
    /// The GPU address of the first argument record.
    Indirect(u64),
}

struct Entry {
    seq: AtomicU32,
    stretch: AtomicU32,
    program: AtomicU64,
    /// 0 for an indirect execute, else 1 and the group counts.
    groups: [AtomicU32; 4],
    arguments: AtomicU64,
}

/// The copied argument records, one slot per step, mapped for the process.
struct Records {
    resource: ID3D12Resource,
    mapped: *mut u32,
}

// SAFETY: a slot is written by the CPU before the list that copies into it is
// closed and read by the report, which tolerates a torn read. The COM object
// is free-threaded.
unsafe impl Send for Records {}
// SAFETY: as above.
unsafe impl Sync for Records {}

static BLOCK: OnceLock<TrailBlock> = OnceLock::new();
/// Made with the first indirect step; `None` when the device refused it.
static RECORDS: OnceLock<Option<Records>> = OnceLock::new();
static NEXT: AtomicU32 = AtomicU32::new(1);
static ENTRIES: [Entry; STEPS] = [const {
    Entry {
        seq: AtomicU32::new(0),
        stretch: AtomicU32::new(0),
        program: AtomicU64::new(0),
        groups: [const { AtomicU32::new(0) }; 4],
        arguments: AtomicU64::new(0),
    }
}; STEPS];

/// Registers the booked buffer, which lives for the process; once per process.
pub fn register(block: TrailBlock) -> Result<(), &'static str> {
    if block.cpu == 0 || block.gpu_va == 0 || block.bytes != STEP_BYTES {
        return Err(TRAIL_SHAPE);
    }
    BLOCK.set(block).map_err(|_| TRAIL_SECOND)
}

fn cell_va(block: &TrailBlock, seq: u32) -> u64 {
    block.gpu_va + (seq as usize % STEPS) as u64 * 8
}

/// Begins a step of `stretch`: its number and the write to record before the
/// work. `None` before the buffer exists or outside a stretch.
pub(crate) fn begin(stretch: u32, programs: Programs, work: Work) -> Option<(u32, Write)> {
    let block = BLOCK.get().filter(|_| stretch != 0)?;
    let seq = match NEXT.fetch_add(1, Relaxed) {
        0 => NEXT.fetch_add(1, Relaxed),
        seq => seq,
    };
    let entry = &ENTRIES[seq as usize % STEPS];
    entry.seq.store(seq, Relaxed);
    entry.stretch.store(stretch, Relaxed);
    entry.program.store(programs.front, Relaxed);
    let (groups, arguments) = match work {
        Work::Dispatch([x, y, z]) => ([1, x, y, z], 0),
        Work::Indirect(at) => ([0; 4], at),
    };
    for (cell, value) in entry.groups.iter().zip(groups) {
        cell.store(value, Relaxed);
    }
    entry.arguments.store(arguments, Relaxed);
    let parameter = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER { Dest: cell_va(block, seq), Value: seq };
    Some((seq, (parameter, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_IN)))
}

impl Records {
    fn create(list: &ID3D12GraphicsCommandList) -> windows::core::Result<Self> {
        let bytes = STEPS as u64 * RECORD_SLOT;
        let mut device: Option<ID3D12Device> = None;
        let mut resource: Option<ID3D12Resource> = None;
        let mut mapped = std::ptr::null_mut();
        // SAFETY: a live list, plain descriptors, live out pointers; the
        // buffer is mapped once for the process.
        unsafe {
            list.GetDevice(&mut device)?;
            device.ok_or_else(windows::core::Error::empty)?.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: bytes,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut resource,
            )?;
            let resource = resource.ok_or_else(windows::core::Error::empty)?;
            #[cfg(feature = "diagnostics")]
            crate::measure::debug_name::set(&resource, format_args!("hang report indirect records"));
            resource.Map(0, None, Some(&mut mapped))?;
            Ok(Self { resource, mapped: mapped.cast() })
        }
    }

    /// The mapped words of the slot of step `seq`.
    fn words(&self, seq: u32) -> *mut u32 {
        // SAFETY: inside the mapping: the slot is below `STEPS`.
        unsafe { self.mapped.add(seq as usize % STEPS * (RECORD_SLOT as usize / 4)) }
    }

    /// The record of step `seq`, `None` when its copy has not arrived.
    fn read(&self, seq: u32) -> Option<[u32; 3]> {
        // SAFETY: inside the mapping; the GPU may write it, hence volatile.
        let record = [0, 1, 2].map(|word| unsafe { self.words(seq).add(word).read_volatile() });
        (record != [u32::MAX; 3]).then_some(record)
    }
}

/// Records the copy of the indirect record at `arguments` + `offset` into the
/// slot of step `seq`. The buffer is in argument access, as the execute that
/// follows needs it, and is left so.
pub(crate) fn copy_record(
    list: &ID3D12GraphicsCommandList,
    list7: &ID3D12GraphicsCommandList7,
    seq: u32,
    arguments: &ID3D12Resource,
    offset: u64,
) {
    let records = RECORDS.get_or_init(|| {
        Records::create(list)
            .inspect_err(|e| tracing::warn!(error = %e, "GPU trail: no readback for the indirect records"))
            .ok()
    });
    let Some(records) = records else { return };
    let words = records.words(seq);
    for word in 0..3 {
        // SAFETY: inside the mapping; the slot's step was just
        // taken, the GPU writes it only when this list runs.
        unsafe { words.add(word).write_volatile(u32::MAX) };
    }
    let argument = (D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT);
    let copy = (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_COPY_SOURCE);
    let mut turn = [(argument, copy), (copy, argument)].into_iter().map(|(before, after)| D3D12_BUFFER_BARRIER {
        SyncBefore: before.0,
        SyncAfter: after.0,
        AccessBefore: before.1,
        AccessAfter: after.1,
        // SAFETY: a borrowed interface pointer; `ManuallyDrop` never releases it.
        pResource: ManuallyDrop::new(Some(unsafe { std::mem::transmute_copy::<ID3D12Resource, ID3D12Resource>(arguments) })),
        Offset: 0,
        Size: u64::MAX,
    });
    let mut barrier = || {
        let Some(one) = turn.next() else { return };
        let group = D3D12_BARRIER_GROUP {
            Type: D3D12_BARRIER_TYPE_BUFFER,
            NumBarriers: 1,
            Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: &one },
        };
        // SAFETY: an open list; the borrowed resource lives for the call.
        unsafe { list7.Barrier(std::slice::from_ref(&group)) };
    };
    barrier();
    let slot = (seq as usize % STEPS) as u64 * RECORD_SLOT;
    // SAFETY: an open list; the readback is a copy destination for its whole
    // life; the execute reads the same 12 bytes.
    unsafe { list.CopyBufferRegion(&records.resource, slot, arguments, offset, RECORD_BYTES) };
    barrier();
}

/// The write to record after the work of step `seq`.
pub(crate) fn end(seq: u32) -> Option<Write> {
    BLOCK.get().map(|block| write_out(cell_va(block, seq) + 4, seq))
}

/// One step as the report reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub seq: u32,
    pub stretch: u32,
    pub program: u64,
    pub work: Work,
    /// The (started, finished) cells of its slot.
    pub cells: (u32, u32),
    /// The record the GPU copied for an indirect execute.
    pub record: Option<[u32; 3]>,
}

/// The line of one stretch: its steps in recording order, each `done`,
/// `RUNNING` (started, not finished) or `not-reached`. `newest` is the newest
/// step number taken. `None` when the ring holds none of its steps.
pub fn line(stretch: &Stretch, steps: &[Step], newest: u32) -> Option<String> {
    let mut own: Vec<&Step> = steps.iter().filter(|s| s.seq != 0 && s.stretch == stretch.seq).collect();
    if own.is_empty() {
        return None;
    }
    own.sort_by_key(|s| std::cmp::Reverse(newest.wrapping_sub(s.seq)));
    let mut out = format!("steps of compute seq={} ({}):", stretch.seq, own.len());
    // The steps up to the first unfinished one matter less than what follows.
    let first = own.iter().position(|s| s.cells.1 != s.seq).unwrap_or(0).saturating_sub(4);
    if first != 0 {
        let _ = write!(out, " {first} done;");
    }
    for (at, s) in own.iter().enumerate().skip(first).take(LISTED) {
        let state = match s.cells {
            (_, finished) if finished == s.seq => "done",
            (started, _) if started == s.seq => "RUNNING",
            _ => "not-reached",
        };
        let _ = write!(out, " {}:{state} cs:{:016x} ", at + 1, s.program);
        let _ = match s.work {
            Work::Dispatch([x, y, z]) => write!(out, "{x}x{y}x{z};"),
            Work::Indirect(at) => match s.record {
                Some([x, y, z]) => write!(out, "indirect@{at:#x}={x}x{y}x{z};"),
                None => write!(out, "indirect@{at:#x}=record-not-copied;"),
            },
        };
    }
    if own.len() > first + LISTED {
        let _ = write!(out, " and {} more", own.len() - first - LISTED);
    }
    Some(out)
}

/// The lines of the compute stretches in flight. Allocates; only for a stop.
#[cold]
pub fn report(in_flight: &[Stretch]) -> Vec<String> {
    if in_flight.is_empty() {
        return Vec::new();
    }
    let Some(block) = BLOCK.get() else {
        return vec!["no steps of compute: the step buffer was never registered".to_owned()];
    };
    let records = RECORDS.get().and_then(Option::as_ref);
    let steps: Vec<Step> = ENTRIES
        .iter()
        .enumerate()
        .map(|(slot, e)| {
            let at = (block.cpu as usize + slot * 8) as *const u32;
            // SAFETY: inside the registered mapping, which lives for the
            // process; the GPU may write it, hence volatile.
            let cells = unsafe { (at.read_volatile(), at.add(1).read_volatile()) };
            let [direct, x, y, z] = [0, 1, 2, 3].map(|i| e.groups[i].load(Relaxed));
            let work = match direct {
                0 => Work::Indirect(e.arguments.load(Relaxed)),
                _ => Work::Dispatch([x, y, z]),
            };
            Step {
                seq: e.seq.load(Relaxed),
                stretch: e.stretch.load(Relaxed),
                program: e.program.load(Relaxed),
                work,
                cells,
                record: records.and_then(|r| r.read(slot as u32)),
            }
        })
        .collect();
    let newest = NEXT.load(Relaxed).wrapping_sub(1);
    in_flight.iter().take(super::LISTED).filter_map(|s| line(s, &steps, newest)).collect()
}

#[cfg(test)]
#[path = "tests_steps.rs"]
mod tests;
