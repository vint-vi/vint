//! The GPU trail: which pass each engine queue was executing when the GPU
//! hung or the device was removed.
//!
//! A **stretch** is the part of one list from its first pipeline bind (or
//! acceleration-structure build) to the title's next pass marker, or from one
//! marker to the next, ended by the list's close, by a label cut or after
//! every 128 draws, 16 in a measuring build (the next goes on in the same pass). Every
//! stretch has a sequence number and two `u32` cells in one booked readback
//! buffer: the GPU writes the number into the first when it reaches the
//! stretch (`MARKER_IN`) and into the second when all of its work has
//! finished (`MARKER_OUT`). Started and not finished is what the GPU is
//! executing, whatever order the lists ran in.
//!
//! The CPU keeps what a number means in a fixed ring: the title's marker
//! value, the first and the last program, the work count, the list and the
//! frame. Recording takes one counter add, one 64-byte line and one or two
//! host calls per stretch (about 100 per frame, and one more per 128 draws); nothing per draw or
//! dispatch, except the compute lists of a diagnostics build (`steps`). The
//! cells are read and formatted only by [`report`].

use std::fmt::Write as _;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList2, D3D12_WRITEBUFFERIMMEDIATE_MODE,
    D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_IN, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT,
    D3D12_WRITEBUFFERIMMEDIATE_PARAMETER,
};
use windows::core::Interface;

pub mod names;
#[cfg(any(test, feature = "diagnostics"))]
pub mod steps;
mod title;
pub use title::{title_frames, title_line, FrameMarks, CELLS, WORDS};

/// Stretches the ring tells apart: more than twenty frames of them, against
/// the three the engine keeps in flight.
pub const STRETCHES: usize = 4096;
/// The buffer's size: a started and a finished cell per stretch.
pub const TRAIL_BYTES: u64 = STRETCHES as u64 * 8;

/// A block with a null pointer, a null GPU address or another size.
pub const TRAIL_SHAPE: &str = "gpu-trail-shape";
/// A second registration.
pub const TRAIL_SECOND: &str = "gpu-trail-second";

/// Stretches in flight the report lists per queue.
const LISTED: usize = 8;

/// The booked buffer: its mapped CPU base, its GPU address, its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrailBlock {
    pub cpu: u64,
    pub gpu_va: u64,
    pub bytes: u64,
}

static BLOCK: OnceLock<TrailBlock> = OnceLock::new();

/// The shape [`register`] takes: a mapped, addressable block of
/// [`TRAIL_BYTES`].
pub fn check_block(block: &TrailBlock) -> Result<(), &'static str> {
    if block.cpu == 0 || block.gpu_va == 0 || block.bytes != TRAIL_BYTES {
        return Err(TRAIL_SHAPE);
    }
    Ok(())
}

/// Registers the booked buffer; once per process. Lists recorded before it
/// (none of the title's frames) have no stretches. A cell counts only when it
/// holds its own stretch's number, so the memory needs no clearing.
pub fn register(block: TrailBlock) -> Result<(), &'static str> {
    check_block(&block)?;
    BLOCK.set(block).map_err(|_| TRAIL_SECOND)
}

/// Whether the buffer is registered.
pub fn registered() -> bool {
    BLOCK.get().is_some()
}

/// The id the shader catalog and the log give a title container: FNV-1a 64 of
/// its bytes. A name, not a cache key.
pub(crate) fn stage_id(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3))
}

/// The programs of one pipeline as the log names them: the stage ids of the
/// shader catalog (FNV-1a of the container), 0 for none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Programs {
    /// The compute stage, or the first stage before the pixel one.
    pub front: u64,
    /// The pixel stage; [`Programs::COMPUTE`] marks a compute pipeline.
    pub pixel: u64,
}

impl Programs {
    const COMPUTE: u64 = u64::MAX;

    pub const fn compute(id: u64) -> Self {
        Self { front: id, pixel: Self::COMPUTE }
    }

    /// Whether these are a compute pipeline's.
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    pub const fn is_compute(self) -> bool {
        self.pixel == Self::COMPUTE
    }

    pub(crate) fn write(self, out: &mut String) {
        let _ = match (self.front, self.pixel) {
            (0, 0) => write!(out, "none"),
            (cs, Self::COMPUTE) => write!(out, "cs:{cs:016x}"),
            (front, 0) => write!(out, "front:{front:016x}"),
            (front, ps) => write!(out, "front:{front:016x}+ps:{ps:016x}"),
        };
    }
}

/// What a stretch is recorded for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The title's own list.
    Title { compute: bool },
    /// The present lane's list on the direct queue.
    Present,
}

const COMPUTE_QUEUE: u32 = 1;
const PRESENT: u32 = 2;
const ACCEL: u32 = 4;
const CLOSED: u32 = 8;

/// One ring entry, alone on its cache line: written by the thread recording
/// the list, read by the report.
#[repr(align(64))]
struct Entry {
    seq: AtomicU32,
    flags: AtomicU32,
    marker: AtomicU32,
    work: AtomicU32,
    frame: AtomicU64,
    list: AtomicUsize,
    first: [AtomicU64; 2],
    last: [AtomicU64; 2],
}

const _: () = assert!(size_of::<Entry>() == 64);

static ENTRIES: [Entry; STRETCHES] = [const {
    Entry {
        seq: AtomicU32::new(0),
        flags: AtomicU32::new(0),
        marker: AtomicU32::new(0),
        work: AtomicU32::new(0),
        frame: AtomicU64::new(0),
        list: AtomicUsize::new(0),
        first: [const { AtomicU64::new(0) }; 2],
        last: [const { AtomicU64::new(0) }; 2],
    }
}; STRETCHES];

static NEXT: AtomicU32 = AtomicU32::new(1);

fn put(at: &[AtomicU64; 2], programs: Programs) {
    at[0].store(programs.front, Relaxed);
    at[1].store(programs.pixel, Relaxed);
}

/// One immediate write of the trail (or of the title's own marker).
pub(crate) type Write = (D3D12_WRITEBUFFERIMMEDIATE_PARAMETER, D3D12_WRITEBUFFERIMMEDIATE_MODE);

pub(crate) fn write_out(va: u64, value: u32) -> Write {
    (D3D12_WRITEBUFFERIMMEDIATE_PARAMETER { Dest: va, Value: value }, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT)
}

fn slot_of(seq: u32) -> usize {
    seq as usize % STRETCHES
}

fn cell_va(block: &TrailBlock, seq: u32) -> u64 {
    block.gpu_va + slot_of(seq) as u64 * 8
}

/// Begins a stretch: takes its number, fills its entry and answers the
/// number with the write to record. `None` before the buffer exists.
pub(crate) fn begin(what: What, list: usize, marker: u32, first: Programs) -> Option<(u32, Write)> {
    let block = BLOCK.get()?;
    // 0 means "no stretch": the number that wraps to it takes the next one.
    let seq = match NEXT.fetch_add(1, Relaxed) {
        0 => NEXT.fetch_add(1, Relaxed),
        seq => seq,
    };
    let entry = &ENTRIES[slot_of(seq)];
    let flags = match what {
        What::Title { compute } => u32::from(compute) * COMPUTE_QUEUE,
        What::Present => PRESENT,
    };
    entry.seq.store(seq, Relaxed);
    entry.flags.store(flags, Relaxed);
    entry.marker.store(marker, Relaxed);
    entry.work.store(0, Relaxed);
    entry.frame.store(crate::present::lane::title_fps::count(), Relaxed);
    entry.list.store(list, Relaxed);
    put(&entry.first, first);
    put(&entry.last, Programs::default());
    let parameter = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER { Dest: cell_va(block, seq), Value: seq };
    Some((seq, (parameter, D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_IN)))
}

/// The entry of `seq`, unless the ring has passed it.
fn entry_of(seq: u32) -> Option<&'static Entry> {
    let entry = &ENTRIES[slot_of(seq)];
    (entry.seq.load(Relaxed) == seq).then_some(entry)
}

/// Names the first program of a stretch a marker began.
pub(crate) fn first_program(seq: u32, programs: Programs) {
    if let Some(entry) = entry_of(seq) {
        put(&entry.first, programs);
    }
}

/// Acceleration-structure work was recorded in the stretch.
pub(crate) fn accel(seq: u32) {
    if let Some(entry) = entry_of(seq) {
        entry.flags.store(entry.flags.load(Relaxed) | ACCEL, Relaxed);
    }
}

/// Ends a stretch with its last program and work count; answers the write
/// to record.
pub(crate) fn end(seq: u32, last: Programs, work: u32) -> Option<Write> {
    let block = BLOCK.get()?;
    if let Some(entry) = entry_of(seq) {
        put(&entry.last, last);
        entry.work.store(work, Relaxed);
        entry.flags.store(entry.flags.load(Relaxed) | CLOSED, Relaxed);
    }
    Some(write_out(cell_va(block, seq) + 4, seq))
}

/// Records one write on a host list of ours; `false` when the runtime has no
/// `ID3D12GraphicsCommandList2` (the device seam needs it already).
fn record(list: &ID3D12GraphicsCommandList, write: Write) -> bool {
    let Ok(list) = list.cast::<ID3D12GraphicsCommandList2>() else { return false };
    // SAFETY: a recording list; one-element arrays that outlive the call.
    unsafe { list.WriteBufferImmediate(1, &write.0, Some(&write.1)) };
    true
}

/// Begins the present lane's stretch on its open list.
pub(crate) fn present_begin(list: &ID3D12GraphicsCommandList) -> Option<u32> {
    let (seq, write) = begin(What::Present, list.as_raw() as usize, 0, Programs::default())?;
    record(list, write).then_some(seq)
}

/// Ends [`present_begin`]'s stretch before the list closes.
pub(crate) fn present_end(list: &ID3D12GraphicsCommandList, seq: Option<u32>) {
    if let Some(write) = seq.and_then(|seq| end(seq, Programs::default(), 0)) {
        record(list, write);
    }
}

/// One stretch as the report reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stretch {
    pub seq: u32,
    pub flags: u32,
    pub marker: u32,
    pub work: u32,
    pub frame: u64,
    pub list: usize,
    pub first: Programs,
    pub last: Programs,
}

impl Stretch {
    fn queue(&self) -> usize {
        usize::from(self.flags & COMPUTE_QUEUE != 0)
    }
}

/// One queue kind's side of the trail.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueueTrail {
    /// Started and not finished, by recording order.
    pub in_flight: Vec<Stretch>,
    /// The newest finished stretch by recording order.
    pub finished: Option<Stretch>,
    /// Recorded and closed, not reached by the GPU.
    pub waiting: usize,
}

/// Sorts `stretches` by what the GPU wrote: `cells` holds the (started,
/// finished) pair of each ring slot, `newest` the newest number taken. A
/// cell counts only when it holds its stretch's own number: anything else is
/// an earlier lap of the ring or a cell never written. Index 0 is the direct
/// queue, 1 the compute queues.
pub fn decode(stretches: &[Stretch], cells: &[(u32, u32)], newest: u32) -> [QueueTrail; 2] {
    let mut queues = [QueueTrail::default(), QueueTrail::default()];
    let age = |s: &Stretch| newest.wrapping_sub(s.seq);
    for s in stretches.iter().filter(|s| s.seq != 0) {
        let Some(&(started, finished)) = cells.get(slot_of(s.seq)) else { continue };
        let queue = &mut queues[s.queue()];
        if finished == s.seq {
            if queue.finished.as_ref().is_none_or(|f| age(s) < age(f)) {
                queue.finished = Some(*s);
            }
        } else if started == s.seq {
            queue.in_flight.push(*s);
        } else if s.flags & CLOSED != 0 {
            queue.waiting += 1;
        }
    }
    for queue in &mut queues {
        queue.in_flight.sort_by_key(|s| std::cmp::Reverse(age(s)));
    }
    queues
}

/// The pass of the title's marker value `marker`; 0: a list before its first.
pub(crate) fn write_pass(out: &mut String, marker: u32) {
    match marker {
        0 => out.push_str("before-first-marker"),
        value => names::write(out, value),
    }
}

fn write_stretch(out: &mut String, s: &Stretch) {
    out.push_str("pass=");
    if s.flags & PRESENT != 0 {
        out.push_str("enginehook-present");
    } else {
        write_pass(out, s.marker);
    }
    let _ = write!(out, " programs=");
    s.first.write(out);
    if s.last != s.first {
        out.push_str("..");
        s.last.write(out);
    }
    if s.flags & ACCEL != 0 {
        out.push_str(" accel-build=true");
    }
    let _ = write!(out, " work={} frame={} list={:#x} seq={}", s.work, s.frame, s.list, s.seq);
}

/// The report's lines, one queue after the other.
pub fn lines(queues: &[QueueTrail; 2]) -> Vec<String> {
    let mut out = Vec::new();
    for (name, queue) in ["direct", "compute"].into_iter().zip(queues) {
        let count = queue.in_flight.len();
        for (at, s) in queue.in_flight.iter().take(LISTED).enumerate() {
            let mut line = format!("queue={name} executing {}/{count}: ", at + 1);
            write_stretch(&mut line, s);
            out.push(line);
        }
        let mut line = format!("queue={name} executing={count} not-reached={} last-finished: ", queue.waiting);
        match &queue.finished {
            Some(s) => write_stretch(&mut line, s),
            None => line.push_str("none"),
        }
        if count == 0 {
            line.push_str(" (idle, in a queue wait, or in a list with no pipeline: barriers, copies, clears)");
        }
        out.push(line);
    }
    out
}

/// Reads the buffer and the ring: the lines of the hang report, the title's
/// own markers last. Allocates; only for a stop or a stall's report.
#[cold]
pub fn report() -> Vec<String> {
    let Some(block) = BLOCK.get() else {
        return vec!["no trail: the device was lost before the title made its marker block".to_owned()];
    };
    let cells: Vec<(u32, u32)> = (0..STRETCHES)
        .map(|slot| {
            let at = (block.cpu as usize + slot * 8) as *const u32;
            // SAFETY: inside the registered mapping, which lives for the
            // process; the GPU may write it, hence volatile.
            unsafe { (at.read_volatile(), at.add(1).read_volatile()) }
        })
        .collect();
    let get = |at: &[AtomicU64; 2]| Programs { front: at[0].load(Relaxed), pixel: at[1].load(Relaxed) };
    let stretches: Vec<Stretch> = ENTRIES
        .iter()
        .map(|e| Stretch {
            seq: e.seq.load(Relaxed),
            flags: e.flags.load(Relaxed),
            marker: e.marker.load(Relaxed),
            work: e.work.load(Relaxed),
            frame: e.frame.load(Relaxed),
            list: e.list.load(Relaxed),
            first: get(&e.first),
            last: get(&e.last),
        })
        .collect();
    let queues = decode(&stretches, &cells, NEXT.load(Relaxed).wrapping_sub(1));
    let mut out = lines(&queues);
    #[cfg(any(test, feature = "diagnostics"))]
    out.extend(steps::report(&queues[1].in_flight));
    if let Some(words) = crate::console::list::marker_words() {
        out.push(title_line(&title_frames(&words)));
    }
    out
}

/// [`report`] as stop detail, one `gpu-trail` line each.
#[cold]
pub(crate) fn write_detail(out: &mut String) {
    for line in report() {
        let _ = writeln!(out, "gpu-trail {line}");
    }
}

/// Logs [`report`] at a point that saw the GPU stuck or the device removed.
#[cold]
pub fn log(at: &'static str) {
    // What each queue was handed and waits for, before what it executed.
    crate::console::queue::ledger::log(at);
    for line in report() {
        tracing::error!(at, "GPU trail: {line}");
    }
}

#[cfg(test)]
mod tests;
