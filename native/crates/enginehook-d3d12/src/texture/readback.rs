//! Readback children of GPU-written textures the engine reads on the CPU.
//!
//! The texture stays in VRAM. Its child is one `Purpose::Readback` buffer the
//! book owns (the adapter books it and ties the keys,
//! `enginehook_core::resources::ReadbackChildren`), laid out as the engine's
//! reader expects: one subresource, rows of exactly `width * texel` bytes
//! (the engine reads pitch = width; [`footprint`] refuses any other row as
//! `texture-readback-pitch`). Three kinds of child, by who records the copy:
//!
//! - **produced** ([`register_produced`]): the pair and group textures the
//!   readiness gate waits for. Only the engine decisions the adapter hooks
//!   write them; each records the copy at its own end (a write-end hook on
//!   the context's current list, direct or async compute, or the barrier of
//!   the UAV writer's own read-state request, [`writer_opened`]). A barrier
//!   by itself neither opens nor ends a write of them.
//! - **write end** ([`Child::at_write_end`]): copied at the engine's own
//!   write-end call; barriers are recorded as they are.
//! - **barrier** ([`register_latest`]): the engine's own texture barrier
//!   that leaves the write layout records the copy
//!   (`console::list::barrier_readback`).
//!
//! The list notes the entry ([`ListCopies`]) and its submission stamps the
//! queue clock and the value it was submitted at on the noted entries only
//! ([`stamp_on`]); the engine's readiness gate takes the copy and waits for
//! that value on that queue's fence ([`take`]).
//!
//! A copy is recorded on one thread while another list is submitted on
//! another, so which copy is the latest, the recording it is in, its submit
//! value and what the gate took are one state per entry ([`Copies`]) behind
//! the entry's own lock: a submission either sees the recording it names or
//! the newer one, never the newer one with its own value half written. The
//! lock is taken once per recorded copy, stamp and take (tens a frame), never
//! per draw; the fixed facts of a child (buffer, format, pitch) stay plain
//! loads.
//!
//! The console layer sees only the native `ID3D12Resource*` (the engine
//! record's `+0x20`), so the live children are published here, keyed by that
//! pointer, in a table that grows with them (`ptr_table`): a lookup is one
//! counter load while none is live, else a hash and a short probe.
//! Registered after the book created the child, removed at the parent's
//! release before the book retires it.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use enginehook_contract::refusal::Refusal;

use super::ptr_table::PtrTable;
use crate::fence::FenceTimeline;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DIMENSION_TEXTURE2D, ID3D12Device, ID3D12Resource,
};

/// Live children at most: the indices of the table. Measured in the open
/// world: 82 texture children and 57 to 66 slot buffers. The children are made
/// by systems at their init, not by streamed content.
pub const CHILDREN: usize = super::ptr_table::MAX_KEYS;
/// More live children than [`CHILDREN`].
pub const FULL: Refusal = Refusal::new("texture-readback-full");
/// A parent registered twice.
pub const TWICE: Refusal = Refusal::new("texture-readback-twice");
/// The engine reads rows of `width * texel` bytes; the copy's row pitch
/// (256-byte aligned) differs, so the reader would read the wrong texels.
pub const PITCH: Refusal = Refusal::new("texture-readback-pitch");
/// A parent that is not a one-mip, one-slice, single-sample 2D texture.
pub const SHAPE: Refusal = Refusal::new("texture-readback-shape");
/// A buffer child's copy recorded while the previous one sits in another
/// console list that is not submitted yet: a read could not tell which copy
/// the child holds.
pub const OVERLAP: Refusal = Refusal::new("buffer-readback-copy-overlap");

enginehook_telemetry::counters! {
    // Entries stamped at a list's submission (only lists that noted one).
    pub READBACK_STAMPS = "texture/readback-stamps";
}

/// Copy targets of a latest-completed child ([`register_latest`]): the newest
/// completed copy, which no copy overwrites, the oldest one in flight, which
/// is left to complete, and the one the next copy takes ([`next_target`]).
/// Hence once a copy completed (or the create wrote content) a read always
/// finds the last completed content, however far behind the GPU is: what the
/// console's one buffer holds until the next copy lands.
pub const TARGETS: usize = 3;

/// Who holds a produced child's write open ([`opened_by`]): none.
pub const OPENED_NONE: u32 = 0;
/// The UAV writer ([`writer_opened`]): its own request of the read state after
/// its Dispatch ends the write, at the barrier that leaves the UAV layout
/// (`console::list::barrier_readback`).
pub const OPENED_WRITER: u32 = 1;

/// The engine decision whose barriers the diagnostics cross-check knows are
/// no write ([`non_writer`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NonWriter {
    FirstUseResolve,
    /// The async compute section end (a flush of the compute
    /// context's pending barriers, no Dispatch or draw).
    AsyncSectionEnd,
}

#[cfg(feature = "diagnostics")]
const SCOPE_PRODUCER: u8 = 1;
#[cfg(feature = "diagnostics")]
const SCOPE_FIRST_USE: u8 = 2;
#[cfg(feature = "diagnostics")]
const SCOPE_SECTION_END: u8 = 3;

std::thread_local! {
    /// The hooked engine call the thread runs (0: none): a producer or a
    /// known non-writer ([`producing`], [`non_writer`]).
    #[cfg(feature = "diagnostics")]
    static SCOPE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "diagnostics")]
fn scoped<R>(scope: u8, f: impl FnOnce() -> R) -> R {
    struct Restore(u8);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPE.with(|s| s.set(self.0));
        }
    }
    let _restore = Restore(SCOPE.with(|s| s.replace(scope)));
    f()
}

/// Runs `f`, a hooked producer's own engine call (a write of a produced
/// child's texture). Diagnostics build: the barriers recorded on this thread
/// meanwhile are that producer's ([`trace::into_write`]); product build: `f()`.
#[inline]
pub fn producing<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(feature = "diagnostics")]
    {
        scoped(SCOPE_PRODUCER, f)
    }
    #[cfg(not(feature = "diagnostics"))]
    f()
}

/// Runs `f`, the engine call of a known non-writer `kind`. Diagnostics build
/// only (its rows are patched only there): the barriers recorded meanwhile
/// are counted by kind, not reported as write candidates.
#[inline]
pub fn non_writer<R>(kind: NonWriter, f: impl FnOnce() -> R) -> R {
    #[cfg(feature = "diagnostics")]
    {
        let scope = match kind {
            NonWriter::FirstUseResolve => SCOPE_FIRST_USE,
            NonWriter::AsyncSectionEnd => SCOPE_SECTION_END,
        };
        scoped(scope, f)
    }
    #[cfg(not(feature = "diagnostics"))]
    {
        let _ = kind;
        f()
    }
}

/// Diagnostics build only: one `readback-trace` line per event on a barrier
/// child (not a write-end child), so a stop's order can be read from the
/// log alone (`grep readback-trace`, then the stop's `resource`). Bounded.
#[cfg(feature = "diagnostics")]
pub mod trace {
    use super::{Entry, Ordering};
    use std::collections::HashSet;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    const CAP: u64 = 200_000;
    /// Distinct chains / parents reported at most (each once).
    const DISTINCT: usize = 4096;
    static LINES: AtomicU64 = AtomicU64::new(0);
    static CHAINS: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    static PARENTS: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

    enginehook_telemetry::counters! {
        // Barriers into a write layout on a produced child, by scope: outside
        // every hooked producer and known non-writer (a write candidate),
        // inside the first-use resolve, inside the async section end.
        pub CANDIDATES = "texture/readback-write-layout-candidates";
        pub FIRST_USE_INTO_WRITE = "texture/readback-write-layout-first-use";
        pub SECTION_END_INTO_WRITE = "texture/readback-write-layout-section-end";
        // Gate takes of a produced child after a candidate since its latest copy.
        pub UNOWNED_TAKES = "texture/readback-unowned-write-layout";
    }

    fn room() -> bool {
        LINES.fetch_add(1, Relaxed) < CAP
    }

    /// Whether `key` is new in `set` (bounded: past [`DISTINCT`] nothing is
    /// new any more).
    fn first<T: std::hash::Hash + Eq>(set: &Mutex<Option<HashSet<T>>>, key: T) -> bool {
        let mut set = set.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let set = set.get_or_insert_with(HashSet::new);
        set.len() < DISTINCT && set.insert(key)
    }

    /// One event on entry `e` with two event fields.
    pub(super) fn event(e: &Entry, what: &'static str, a: u64, b: u64) {
        if e.at_write_end.load(Ordering::Acquire) || !room() {
            return;
        }
        let copies = e.copies().clone();
        tracing::info!(
            what,
            parent = format_args!("{:#x}", e.parent.load(Ordering::Acquire)),
            a = format_args!("{a:#x}"),
            b,
            scope = super::SCOPE.with(std::cell::Cell::get),
            recorded = copies.recorded,
            taken = copies.taken,
            value = copies.value,
            open = e.open.load(Ordering::Acquire),
            by = e.opened_by.load(Ordering::Acquire),
            thread = ?std::thread::current().id(),
            "readback-trace"
        );
    }

    /// A barrier on entry `at`'s parent recorded on console list `list`
    /// (recording `generation`): `layout` before and after, list kind.
    pub fn barrier(at: usize, layout: [u32; 2], list: usize, generation: u64, direct: bool) {
        if let Some(e) = super::PARENTS.at(at) {
            let kind = if direct { "barrier-direct" } else { "barrier-compute" };
            event(e, kind, list as u64, (u64::from(layout[0]) << 32) | u64::from(layout[1]));
            let _ = generation;
            // The engine call chain that flushed it (title RVAs, innermost
            // first): names the decision that flushed a barrier.
            if !e.at_write_end.load(Ordering::Acquire) && room() {
                let chain = enginehook_seam::stack::title_chain_here(8);
                tracing::info!(what = "barrier-chain", parent = format_args!("{:#x}", e.parent.load(Ordering::Acquire)), chain = %chain, "readback-trace");
            }
        }
    }

    /// A barrier into a write layout (`layout` before and after) on produced
    /// entry `at`. Inside a hooked producer: its own. Inside a known
    /// non-writer: counted by kind. Otherwise a write candidate: the entry is
    /// marked for the next take, and each distinct flushing chain is logged
    /// once (`readback-write-candidate`).
    pub fn into_write(at: usize, layout: [u32; 2]) {
        let Some(e) = super::PARENTS.at(at) else { return };
        match super::SCOPE.with(std::cell::Cell::get) {
            super::SCOPE_PRODUCER => {}
            super::SCOPE_FIRST_USE => enginehook_telemetry::count!(FIRST_USE_INTO_WRITE),
            super::SCOPE_SECTION_END => enginehook_telemetry::count!(SECTION_END_INTO_WRITE),
            _ => {
                enginehook_telemetry::count!(CANDIDATES);
                e.unowned.store(true, Ordering::Release);
                let chain = enginehook_seam::stack::title_chain_here(8);
                let key = format!("{}>{}:{chain}", layout[0], layout[1]);
                if first(&CHAINS, key) {
                    tracing::warn!(
                        parent = format_args!("{:#x}", e.parent.load(Ordering::Acquire)),
                        before = layout[0],
                        after = layout[1],
                        chain = %chain,
                        "readback-write-candidate: a barrier into a write layout on a produced child outside every hooked producer and known non-writer (first time for this chain)"
                    );
                }
            }
        }
    }

    /// A producer's copy on `list`.
    pub fn copy(at: usize, what: &'static str, list: usize) {
        if let Some(e) = super::PARENTS.at(at) {
            event(e, what, list as u64, 0);
        }
    }

    /// The gate takes produced entry `e` after a write candidate since its
    /// latest copy: counted, logged once per parent.
    pub(super) fn unowned_at_take(e: &Entry) {
        if e.produced.load(Ordering::Acquire) && e.unowned.swap(false, Ordering::AcqRel) {
            enginehook_telemetry::count!(UNOWNED_TAKES);
            let parent = e.parent.load(Ordering::Acquire);
            if first(&PARENTS, parent) {
                tracing::warn!(
                    parent = format_args!("{parent:#x}"),
                    recorded = e.copies().recorded,
                    "readback-unowned-write-layout: taken after a write candidate since the latest copy (first time for this parent; grep readback-write-candidate)"
                );
            }
        }
    }
}

/// What the copy needs: the child buffer and the texture's one footprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Child {
    /// The `Purpose::Readback` buffer (borrowed; the book owns it).
    pub buffer: *mut c_void,
    /// Host `DXGI_FORMAT` of the parent.
    pub format: u32,
    pub width: u32,
    pub height: u32,
    /// Bytes per row in the buffer (= `width * texel` for a packed reader,
    /// the 256-byte aligned footprint pitch for a padded one).
    pub row_pitch: u32,
    /// The copy is recorded at the engine's own write-end call
    /// ([`crate::console::list::record_write_end_copy`]), not at the barrier
    /// that leaves the write layout: the barrier path records such a
    /// texture's barriers as they are ([`of`] does not answer it).
    pub at_write_end: bool,
    /// Bytes between the copy targets of a latest-completed child
    /// ([`register_latest`]); 0 for a child of one target.
    pub slot_stride: u32,
    /// Where in the buffer the next copy lands ([`next_target`] times
    /// `slot_stride`; 0 for a child of one target). Filled by [`of`]; the
    /// recorder hands it back to [`recorded_target`].
    pub offset: u64,
    /// The buffer's persistent mapping (0 where the CPU reads it elsewhere).
    pub mapped: usize,
}

/// The readiness of a child's latest copy, as the engine's gate takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    /// No child is registered for the texture.
    Unregistered,
    /// No copy was recorded since the last take.
    NotRecorded,
    /// The copy's list has not been submitted.
    NotSubmitted,
    /// The copy is in the direct queue at this fence value.
    Submitted(u64),
    /// The copy is in the async compute queue whose clock index is `clock`
    /// (`QueueUse`: 1.. the compute queues) at `value` on that clock.
    Compute { clock: usize, value: u64 },
}

struct Entry {
    parent: AtomicUsize,
    buffer: AtomicUsize,
    format: AtomicU32,
    width: AtomicU32,
    height: AtomicU32,
    row_pitch: AtomicU32,
    at_write_end: std::sync::atomic::AtomicBool,
    /// Which copy is the latest, where it is and what the gate took.
    copies: Mutex<Copies>,
    /// Latest-completed children ([`register_latest`]): bytes between the
    /// [`TARGETS`] targets (0: a child of one target).
    slot_stride: AtomicU32,
    mapped: AtomicUsize,
    /// The highest direct queue value a read of the child saw completed.
    seen: AtomicU64,
    /// The targets hold the engine's creation content before any copy.
    initial: std::sync::atomic::AtomicBool,
    /// The child's writes are the hooked producers' ([`register_produced`]):
    /// barriers neither open nor end them.
    produced: AtomicBool,
    /// A producer began a write whose copy is not recorded yet
    /// ([`writer_opened`]); a copy clears it.
    open: AtomicBool,
    /// Who opened the write ([`OPENED_WRITER`]).
    opened_by: AtomicU32,
    /// Diagnostics: a write candidate since the latest copy
    /// ([`trace::into_write`]).
    #[cfg(feature = "diagnostics")]
    unowned: AtomicBool,
}

/// The copies of one child: every field changes with the others, so they are
/// read and written together under the entry's lock (module doc).
#[derive(Clone, Debug)]
struct Copies {
    /// The console list and recording generation the latest copy is in.
    list: usize,
    list_generation: u64,
    /// The queue value that list was submitted at (0: not yet).
    value: u64,
    /// The clock index (`QueueUse`) of the queue `value` is on: 0 the direct
    /// queue, 1.. the compute queues. Only a texture child's barrier copy is
    /// recorded on a compute list; every other copy is direct-only.
    clock: usize,
    /// The submit value of the copy before the latest (0: none submitted).
    /// Write-end buffer children only ([`recorded_buffer`], [`settled`]).
    prev: u64,
    /// Copies recorded / taken by the gate.
    recorded: u64,
    taken: u64,
    /// The number of the latest copy taken right after a whole clear of the
    /// texture to its own clear value (0: none; [`holds_clear`]).
    cleared: u64,
    /// Per target: the copy's number (0: no copy yet, the bytes the create
    /// wrote), its console list and recording, and its submit value (0: not
    /// submitted).
    slot_copy: [u64; TARGETS],
    slot_list: [usize; TARGETS],
    slot_generation: [u64; TARGETS],
    slot_value: [u64; TARGETS],
    /// The direct queue value the child's first copy was submitted at (0:
    /// not yet). Copies run in order on that queue: once it completed, a
    /// copy has completed.
    first_value: u64,
}

impl Copies {
    const fn new() -> Self {
        Self {
            list: 0,
            list_generation: 0,
            value: 0,
            clock: 0,
            prev: 0,
            recorded: 0,
            taken: 0,
            cleared: 0,
            slot_copy: [0; TARGETS],
            slot_list: [0; TARGETS],
            slot_generation: [0; TARGETS],
            slot_value: [0; TARGETS],
            first_value: 0,
        }
    }

    /// A copy was recorded into `list`'s recording `generation`: it is the
    /// latest and not submitted. Answers its number.
    fn note(&mut self, list: usize, generation: u64) -> u64 {
        self.value = 0;
        self.list = list;
        self.list_generation = generation;
        self.recorded += 1;
        self.recorded
    }

    fn targets(&self) -> [Target; TARGETS] {
        std::array::from_fn(|s| Target { copy: self.slot_copy[s], value: self.slot_value[s] })
    }
}

impl Default for Entry {
    fn default() -> Self {
        Self::new()
    }
}

impl Entry {
    const fn new() -> Self {
        Self {
            parent: AtomicUsize::new(0),
            buffer: AtomicUsize::new(0),
            format: AtomicU32::new(0),
            width: AtomicU32::new(0),
            height: AtomicU32::new(0),
            row_pitch: AtomicU32::new(0),
            at_write_end: std::sync::atomic::AtomicBool::new(false),
            copies: Mutex::new(Copies::new()),
            slot_stride: AtomicU32::new(0),
            mapped: AtomicUsize::new(0),
            seen: AtomicU64::new(0),
            initial: std::sync::atomic::AtomicBool::new(false),
            produced: AtomicBool::new(false),
            open: AtomicBool::new(false),
            opened_by: AtomicU32::new(OPENED_NONE),
            #[cfg(feature = "diagnostics")]
            unowned: AtomicBool::new(false),
        }
    }

    /// The copies' state. A panic while it was held leaves plain numbers:
    /// the lock is taken all the same.
    fn copies(&self) -> std::sync::MutexGuard<'_, Copies> {
        self.copies.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn targets(&self) -> [Target; TARGETS] {
        self.copies().targets()
    }

    /// No write is open any more: its copy was recorded.
    fn write_ended(&self) {
        self.open.store(false, Ordering::Release);
        self.opened_by.store(OPENED_NONE, Ordering::Release);
        #[cfg(feature = "diagnostics")]
        self.unowned.store(false, Ordering::Release);
    }

    /// Where the next copy lands: 0 for a child of one target.
    fn next_offset(&self, slot_stride: u32) -> u64 {
        if slot_stride == 0 {
            return 0;
        }
        let now = DIRECT_CLOCK.get().and_then(|clock| clock.completed().ok()).unwrap_or(0);
        let completed = now.max(self.seen.load(Ordering::Acquire));
        next_target(self.targets(), self.initial.load(Ordering::Acquire), completed) as u64 * u64::from(slot_stride)
    }

    fn child(&self) -> Child {
        let slot_stride = self.slot_stride.load(Ordering::Acquire);
        Child {
            slot_stride,
            mapped: self.mapped.load(Ordering::Acquire),
            offset: self.next_offset(slot_stride),
            buffer: self.buffer.load(Ordering::Acquire) as *mut c_void,
            format: self.format.load(Ordering::Acquire),
            width: self.width.load(Ordering::Acquire),
            height: self.height.load(Ordering::Acquire),
            row_pitch: self.row_pitch.load(Ordering::Acquire),
            at_write_end: self.at_write_end.load(Ordering::Acquire),
        }
    }
}

/// The entry of each live parent.
static PARENTS: PtrTable<Entry> = PtrTable::new();
/// The direct queue's clock ([`set_direct_clock`]).
static DIRECT_CLOCK: std::sync::OnceLock<std::sync::Arc<dyn FenceTimeline>> = std::sync::OnceLock::new();

/// Publishes the direct queue's clock, read when a copy of a
/// latest-completed child picks its target. The first one stays (one direct
/// queue per process).
pub fn set_direct_clock(clock: std::sync::Arc<dyn FenceTimeline>) {
    let _ = DIRECT_CLOCK.set(clock);
}

/// Whether any child is live (one load: the barrier path's fast exit).
#[inline]
pub fn any() -> bool {
    PARENTS.any()
}

#[inline]
fn find(parent: usize) -> Option<(usize, &'static Entry)> {
    PARENTS.find(parent)
}

/// The entry at an index [`find`] answered.
#[inline]
fn entry(at: usize) -> &'static Entry {
    PARENTS.at(at).expect("an index of a registered child")
}

/// The child of the live texture `parent` (the native resource pointer)
/// whose copy the barrier that ends the write records; `None` for a child
/// copied at the write-end call ([`at_write_end`]).
#[inline]
pub fn of(parent: *mut c_void) -> Option<(usize, Child)> {
    find(parent as usize).map(|(at, e)| (at, e.child())).filter(|(_, child)| !child.at_write_end)
}

/// The child of the live texture `parent` copied at the engine's write-end
/// call; `None` for none or a barrier-copied child.
#[inline]
pub fn at_write_end(parent: *mut c_void) -> Option<(usize, Child)> {
    find(parent as usize).map(|(at, e)| (at, e.child())).filter(|(_, child)| child.at_write_end)
}

/// The rows the engine's reader expects in the child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rows {
    /// Rows of exactly `width * texel` bytes (the reader's pitch is the
    /// width): any other host row pitch is [`PITCH`].
    Packed,
    /// Rows at the host footprint's own (256-byte aligned) pitch: the reader
    /// states its pitch at its own call and checks it there.
    Footprint,
}

/// The one copy footprint of `parent`, refused unless the engine's reader
/// layout (`rows`, one subresource at offset 0) is the host's.
pub fn footprint(device: &ID3D12Device, parent: &ID3D12Resource, rows_of: Rows) -> Result<(Child, u64), Refusal> {
    // SAFETY: a live resource.
    let desc = unsafe { parent.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.MipLevels != 1
        || desc.DepthOrArraySize != 1
        || desc.SampleDesc.Count != 1
    {
        return Err(SHAPE);
    }
    let mut placed = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let (mut rows, mut row_bytes, mut total) = (0u32, 0u64, 0u64);
    // SAFETY: out pointers for one subresource.
    unsafe {
        device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut placed), Some(&mut rows), Some(&mut row_bytes), Some(&mut total))
    };
    let f = placed.Footprint;
    let packed = u64::from(f.RowPitch) == row_bytes;
    if (rows_of == Rows::Packed && !packed) || u64::from(f.RowPitch) < row_bytes || rows != f.Height || placed.Offset != 0 {
        return Err(PITCH);
    }
    let child = Child {
        buffer: std::ptr::null_mut(),
        format: f.Format.0 as u32,
        width: f.Width,
        height: f.Height,
        row_pitch: f.RowPitch,
        at_write_end: false,
        slot_stride: 0,
        offset: 0,
        mapped: 0,
    };
    Ok((child, total))
}

/// Publishes `child` for the live texture `parent`.
pub fn register(parent: *mut c_void, child: Child) -> Result<(), Refusal> {
    publish(parent, Child { slot_stride: 0, offset: 0, ..child }, false, false)
}

/// Publishes `child` for the live texture `parent`, written only by the
/// engine decisions the adapter hooks: each producer records the copy at
/// its own end (its write-end hook, or, for the UAV writer, the barrier of
/// its own read-state request it opened with [`writer_opened`]). A barrier
/// alone neither opens nor ends a write of it.
pub fn register_produced(parent: *mut c_void, child: Child) -> Result<(), Refusal> {
    if child.at_write_end {
        return Err(SHAPE);
    }
    publish(parent, Child { slot_stride: 0, offset: 0, ..child }, false, true)
}

/// Publishes a latest-completed `child` for the live texture `parent`:
/// [`TARGETS`] copy targets `child.slot_stride` bytes apart, each copy into
/// the one [`next_target`] picks; a read takes the newest target whose copy
/// completed ([`read_offset`]). `initial`: every target holds the content the
/// engine's create wrote, readable until a newer copy completes. Without it a
/// read declines until the first copy completed ([`declines`]): the engine's
/// own lock failure, which every such reader handles.
pub fn register_latest(parent: *mut c_void, child: Child, initial: bool) -> Result<(), Refusal> {
    if child.slot_stride == 0 || child.at_write_end {
        return Err(SHAPE);
    }
    publish(parent, Child { offset: 0, ..child }, initial, false)
}

fn publish(parent: *mut c_void, child: Child, initial: bool, produced: bool) -> Result<(), Refusal> {
    let parent = parent as usize;
    if find(parent).is_some() {
        return Err(TWICE);
    }
    let fill = |e: &Entry| {
        e.buffer.store(child.buffer as usize, Ordering::Release);
        e.format.store(child.format, Ordering::Release);
        e.width.store(child.width, Ordering::Release);
        e.height.store(child.height, Ordering::Release);
        e.row_pitch.store(child.row_pitch, Ordering::Release);
        e.at_write_end.store(child.at_write_end, Ordering::Release);
        *e.copies() = Copies::new();
        e.slot_stride.store(child.slot_stride, Ordering::Release);
        e.mapped.store(child.mapped, Ordering::Release);
        e.seen.store(0, Ordering::Release);
        e.initial.store(initial, Ordering::Release);
        e.produced.store(produced, Ordering::Release);
        e.open.store(false, Ordering::Release);
        e.opened_by.store(OPENED_NONE, Ordering::Release);
        #[cfg(feature = "diagnostics")]
        e.unowned.store(false, Ordering::Release);
        e.parent.store(parent, Ordering::Release);
    };
    if PARENTS.insert(parent, fill) { Ok(()) } else { Err(FULL) }
}

/// Removes `parent`'s child (its release); `false` when none was live.
pub fn unregister(parent: *mut c_void) -> bool {
    PARENTS.remove(parent as usize, |e| {
        e.buffer.store(0, Ordering::Release);
        e.parent.store(0, Ordering::Release);
    })
}

/// A copy into entry `at`'s child was recorded into console list `list`
/// (its recording `generation`). A latest-completed child's copy also names
/// its target: [`recorded_target`].
pub fn recorded(at: usize, list: usize, generation: u64) {
    let e = entry(at);
    #[cfg(feature = "diagnostics")]
    trace::event(e, "copy-recorded", list as u64, generation);
    e.write_ended();
    e.copies().note(list, generation);
}

/// A copy into the target of entry `at`'s child at byte `offset` (the
/// [`Child::offset`] the recorder copied to) was recorded into console list
/// `list` (its recording `generation`); [`recorded`] for a one-target child.
pub fn recorded_target(at: usize, offset: u64, list: usize, generation: u64) {
    let e = entry(at);
    #[cfg(feature = "diagnostics")]
    trace::event(e, "copy-recorded", list as u64, generation);
    e.write_ended();
    let stride = u64::from(e.slot_stride.load(Ordering::Acquire));
    let mut copies = e.copies();
    let copy = copies.note(list, generation);
    let Some(slot) = offset.checked_div(stride).map(|s| s as usize).filter(|s| *s < TARGETS) else { return };
    // The target's old content stops counting (value 0) with its new copy's
    // name: one step under the lock.
    copies.slot_value[slot] = 0;
    copies.slot_list[slot] = list;
    copies.slot_generation[slot] = generation;
    copies.slot_copy[slot] = copy;
}

/// The copy just recorded of entry `at` holds a whole clear of the texture to
/// the clear value the engine keeps for it.
pub fn recorded_clear(at: usize) {
    let mut copies = entry(at).copies();
    copies.cleared = copies.recorded;
}

/// Whether entry `at`'s child already holds what a whole clear of the texture
/// to its own clear value would copy into it: the latest copy was one of such
/// a clear, its list is submitted, and no producer opened a write since. The
/// copy need not be complete: a gate that has not taken it still waits for it
/// ([`take`]).
pub fn holds_clear(at: usize) -> bool {
    let e = entry(at);
    if e.open.load(Ordering::Acquire) {
        return false;
    }
    let copies = e.copies();
    copies.cleared != 0 && copies.cleared == copies.recorded && copies.value != 0
}

/// The produced child of the live texture `parent`; `None` for none or a
/// child of another kind.
#[inline]
pub fn produced(parent: *mut c_void) -> Option<(usize, Child)> {
    find(parent as usize).filter(|(_, e)| e.produced.load(Ordering::Acquire)).map(|(at, e)| (at, e.child()))
}

/// Whether entry `at`'s child is a produced one ([`register_produced`]).
#[inline]
pub fn is_produced(at: usize) -> bool {
    PARENTS.at(at).is_some_and(|e| e.produced.load(Ordering::Acquire))
}

/// The UAV writer just recorded its Dispatch on `parent` and asked the read
/// state for it: the write is open until the barrier of that request records
/// the copy ([`writer_ends`]). `None`: `parent` has no produced child (nothing
/// to open).
pub fn writer_opened(parent: *mut c_void) -> Option<usize> {
    let (at, e) = find(parent as usize).filter(|(_, e)| e.produced.load(Ordering::Acquire))?;
    e.opened_by.store(OPENED_WRITER, Ordering::Release);
    e.open.store(true, Ordering::Release);
    #[cfg(feature = "diagnostics")]
    trace::event(e, "writer-opened", 0, u64::from(OPENED_WRITER));
    Some(at)
}

/// Whether a barrier that leaves a write layout on entry `at`'s parent ends
/// a write and records its copy: always for a child of the barrier kind;
/// for a produced child only while the UAV writer holds its write open (the
/// barrier is the writer's own read-state request: no other request on the
/// texture can come between it and the writer's Dispatch on that context).
#[inline]
pub fn writer_ends(at: usize) -> bool {
    PARENTS.at(at).is_some_and(|e| {
        !e.produced.load(Ordering::Acquire)
            || (e.open.load(Ordering::Acquire) && e.opened_by.load(Ordering::Acquire) == OPENED_WRITER)
    })
}

/// Who opened `parent`'s write ([`OPENED_NONE`] when none is open); `None`
/// when `parent` has no child.
pub fn opened_by(parent: *mut c_void) -> Option<u32> {
    find(parent as usize).map(|(_, e)| if e.open.load(Ordering::Acquire) { e.opened_by.load(Ordering::Acquire) } else { OPENED_NONE })
}

/// Whether a producer began a write of `parent` ([`writer_opened`]) not
/// ended by a copy since; `None` when `parent` has no child.
///
/// With no copy recorded since the gate's last take (`Taken::NotRecorded`)
/// and no write open, the child holds the texture's content: every write
/// of a hooked producer was copied and its copy waited on by an earlier
/// take, or no copy was ever recorded and the child holds what the engine
/// itself wrote through the CPU address.
pub fn write_open(parent: *mut c_void) -> Option<bool> {
    find(parent as usize).map(|(_, e)| e.open.load(Ordering::Acquire))
}

/// [`stamp_on`] on the direct queue (clock 0).
pub fn stamp(at: usize, list: usize, generation: u64, value: u64) {
    stamp_on(at, list, generation, 0, value);
}

/// Entry `at`'s copy recorded in console list `list` (recording
/// `generation`) is in the queue of clock index `clock` (`QueueUse`) at
/// `value`: the entry is stamped when its latest copy (or a copy target's)
/// is still that list's recording. A later recording or a new registration
/// of the entry changes nothing. Copy targets of a latest-completed child are
/// read against the direct queue alone: only a direct stamp names them (the
/// barrier check refuses their copy on a compute list).
pub fn stamp_on(at: usize, list: usize, generation: u64, clock: usize, value: u64) {
    let Some(e) = PARENTS.at(at) else { return };
    if e.parent.load(Ordering::Acquire) == 0 {
        return;
    }
    let latest = e.slot_stride.load(Ordering::Acquire) != 0;
    let stamped = {
        let mut copies = e.copies();
        // The first submission of the recording wins (value and clock
        // together).
        let stamped = copies.list == list && copies.list_generation == generation && copies.value == 0;
        if stamped {
            copies.clock = clock;
            copies.value = value;
        }
        if clock == 0 && latest {
            for s in 0..TARGETS {
                if copies.slot_list[s] == list && copies.slot_generation[s] == generation {
                    if copies.slot_value[s] == 0 {
                        copies.slot_value[s] = value;
                    }
                    if copies.slot_copy[s] == 1 && copies.first_value == 0 {
                        copies.first_value = value;
                    }
                }
            }
        }
        stamped
    };
    #[cfg(feature = "diagnostics")]
    if stamped {
        trace::event(e, "stamped", list as u64, (clock as u64) << 48 | value);
    }
    let _ = stamped;
}

/// The table entries one console list's current recording copied into
/// (texture and write-end buffer children), and whether it recorded a copy
/// into a buffer the title itself copies into
/// (`crate::resource::readback_copy`). The list's submission stamps only
/// these: a list that recorded no readback copy pays one atomic load, one
/// that did pays one stamp per noted entry, never a pass over every child.
pub struct ListCopies {
    /// Set after an entry is noted, taken by the submission.
    noted: AtomicBool,
    /// Set after a title copy into a registered readback buffer.
    title: AtomicBool,
    /// The noted entries, each once (capacity kept across recordings).
    entries: Mutex<Vec<u16>>,
}

impl Default for ListCopies {
    fn default() -> Self {
        Self::new()
    }
}

impl ListCopies {
    pub const fn new() -> Self {
        Self { noted: AtomicBool::new(false), title: AtomicBool::new(false), entries: Mutex::new(Vec::new()) }
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, Vec<u16>> {
        self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A copy into entry `at`'s child was recorded on this list.
    pub fn note(&self, at: usize) {
        let Ok(at) = u16::try_from(at) else { return };
        {
            let mut entries = self.entries();
            if !entries.contains(&at) {
                entries.push(at);
            }
        }
        self.noted.store(true, Ordering::Release);
    }

    /// A title copy into a registered readback buffer was recorded on this
    /// list.
    pub fn note_title(&self) {
        self.title.store(true, Ordering::Release);
    }

    /// The list (recording `generation`) was submitted at `value` on the
    /// direct queue ([`ListCopies::submitted_on`], clock 0).
    #[inline]
    pub fn submitted(&self, list: usize, generation: u64, value: u64) {
        self.submitted_on(list, generation, 0, value);
    }

    /// The list (recording `generation`) was submitted at `value` on the
    /// queue of clock index `clock` (`QueueUse`): every noted entry is
    /// stamped ([`stamp_on`]) and the notes are taken.
    #[inline]
    pub fn submitted_on(&self, list: usize, generation: u64, clock: usize, value: u64) {
        if !self.noted.swap(false, Ordering::AcqRel) {
            return;
        }
        let mut entries = self.entries();
        enginehook_telemetry::count!(READBACK_STAMPS, entries.len() as u64);
        for at in entries.drain(..) {
            stamp_on(usize::from(at), list, generation, clock, value);
        }
    }

    /// Takes the title-copy note: whether the submission must stamp
    /// `crate::resource::readback_copy`.
    #[inline]
    pub fn take_title(&self) -> bool {
        self.title.swap(false, Ordering::AcqRel)
    }

    /// A new recording generation: notes of the previous one are dropped
    /// (their copies were never submitted; no submission names that
    /// generation again).
    pub fn clear(&mut self) {
        *self.noted.get_mut() = false;
        *self.title.get_mut() = false;
        self.entries.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    }
}

/// The engine's readiness gate takes `parent`'s latest copy: its queue and
/// submit value once the list is in the queue. A submitted take marks the
/// copies recorded so far as taken; the others change nothing.
pub fn take(parent: *mut c_void) -> Taken {
    let Some((_, e)) = find(parent as usize) else {
        return Taken::Unregistered;
    };
    #[cfg(feature = "diagnostics")]
    {
        trace::event(e, "take", 0, 0);
        trace::unowned_at_take(e);
    }
    let mut copies = e.copies();
    if copies.recorded == copies.taken {
        return Taken::NotRecorded;
    }
    match copies.value {
        0 => Taken::NotSubmitted,
        value => {
            copies.taken = copies.recorded;
            match copies.clock {
                0 => Taken::Submitted(value),
                clock => Taken::Compute { clock, value },
            }
        }
    }
}

/// Whether a gate took a copy of `parent`'s child before ([`take`] answered
/// a submitted copy, on the direct or a compute queue); `None` when `parent`
/// has no child.
pub fn taken_before(parent: *mut c_void) -> Option<bool> {
    find(parent as usize).map(|(_, e)| e.copies().taken != 0)
}

/// The child of a GPU-written buffer of `size` bytes copied at the engine's
/// write-end call (`console::list::record_write_end_buffer_copy`): one row of
/// the whole buffer, format 0 (`DXGI_FORMAT_UNKNOWN`: a buffer copy).
pub fn buffer_child(buffer: *mut c_void, size: u32) -> Child {
    Child { buffer, format: 0, width: size, height: 1, row_pitch: size, at_write_end: true, slot_stride: 0, offset: 0, mapped: 0 }
}

/// A write-end copy into the buffer child of entry `at` was recorded into
/// console list `list` (recording `generation`). The previous copy's submit
/// value is kept for [`settled`]; a previous copy still in another unsubmitted
/// recording is [`OVERLAP`] and nothing changes.
pub fn recorded_buffer(at: usize, list: usize, generation: u64) -> Result<(), Refusal> {
    let e = entry(at);
    {
        let mut copies = e.copies();
        let same = copies.list == list && copies.list_generation == generation;
        if copies.recorded != 0 && copies.value == 0 && !same {
            return Err(OVERLAP);
        }
        if copies.value != 0 {
            copies.prev = copies.value;
        }
        copies.note(list, generation);
    }
    #[cfg(feature = "diagnostics")]
    trace::event(e, "copy-recorded", list as u64, generation);
    e.write_ended();
    Ok(())
}

/// What a CPU read of a write-end buffer child waits for first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    /// No child is registered for the buffer.
    Unregistered,
    /// No copy reached the queue: the child holds the content the create
    /// wrote into it, untouched by the GPU.
    Initial,
    /// The child's bytes are stable once the direct queue passes this value:
    /// the latest copy's when its list is submitted, else the copy before it
    /// (the latest is still in an open recording the GPU has not seen).
    Wait(u64),
}

/// The value a read of `parent`'s write-end child waits for ([`Settled`]).
pub fn settled(parent: *mut c_void) -> Settled {
    let Some((_, e)) = find(parent as usize) else {
        return Settled::Unregistered;
    };
    let copies = e.copies();
    if copies.recorded == 0 {
        return Settled::Initial;
    }
    match (copies.value, copies.prev) {
        (0, 0) => Settled::Initial,
        (0, prev) => Settled::Wait(prev),
        (value, _) => Settled::Wait(value),
    }
}

/// No target of a latest-completed child holds readable content: neither a
/// completed copy nor the create's own content. An order guard: a read before
/// the first completion declines ([`declines`]) and no copy overwrites the
/// newest completed target ([`next_target`]), so only a caller that skips
/// [`declines`] gets here. Never bytes the GPU may still be writing.
pub const LATEST_NOT_READY: Refusal = Refusal::new("texture-readback-latest-not-ready");

/// One copy target as a read sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// The copy's number (0: no copy yet).
    pub copy: u64,
    /// The copy's submit value on the direct queue (0: not submitted).
    pub value: u64,
}

impl Target {
    /// The target holds readable content: a completed copy, or the create's
    /// content when `initial`.
    fn readable(&self, initial: bool, completed: u64) -> bool {
        match self.copy {
            0 => initial,
            _ => self.value != 0 && self.value <= completed,
        }
    }
}

/// The target the next copy takes, given the direct queue's `completed`
/// value (a lower bound serves). Never the newest readable one (a read
/// answers it): the oldest other target nothing is in flight into, else (all
/// others in flight) the newest in flight, whose copy the new one replaces in
/// queue order; the oldest in flight is left to complete. Pure.
pub fn next_target(targets: [Target; TARGETS], initial: bool, completed: u64) -> usize {
    let newest = newest_complete(targets, initial, completed).ok();
    let others = || targets.iter().enumerate().filter(move |(s, _)| Some(*s) != newest);
    let idle = others().filter(|(_, t)| t.copy == 0 || t.readable(initial, completed)).min_by_key(|(_, t)| t.copy);
    idle.or_else(|| others().max_by_key(|(_, t)| t.copy)).map_or(0, |(s, _)| s)
}

/// The target a read takes: the newest whose copy completed (`value <=
/// completed`), or, before any copy completed, a target still holding the
/// create's content when `initial`. Pure.
pub fn newest_complete(targets: [Target; TARGETS], initial: bool, completed: u64) -> Result<usize, Refusal> {
    targets
        .iter()
        .enumerate()
        .filter(|(_, t)| t.readable(initial, completed))
        // Equal numbers (still the create's content): the first.
        .max_by_key(|(s, t)| (t.copy, std::cmp::Reverse(*s)))
        .map(|(s, _)| s)
        .ok_or(LATEST_NOT_READY)
}

/// The child and the byte offset a CPU read of `parent`'s latest-completed
/// child takes, given the direct queue's `completed` value; `None` when
/// `parent` has no such child.
pub fn read_offset(parent: *mut c_void, completed: u64) -> Option<Result<(Child, u64), Refusal>> {
    let (_, e) = find(parent as usize)?;
    let stride = e.slot_stride.load(Ordering::Acquire);
    if stride == 0 {
        return None;
    }
    e.seen.fetch_max(completed, Ordering::AcqRel);
    Some(
        newest_complete(e.targets(), e.initial.load(Ordering::Acquire), completed)
            .map(|s| (e.child(), s as u64 * u64::from(stride))),
    )
}

/// Whether `parent` has a latest-completed child ([`register_latest`]).
pub fn is_latest(parent: *mut c_void) -> bool {
    find(parent as usize).is_some_and(|(_, e)| e.slot_stride.load(Ordering::Acquire) != 0)
}

/// No copy has completed: the first copy was not submitted (`first_value`
/// 0) or the direct queue has not reached its value. Pure.
pub fn before_first_completion(first_value: u64, completed: u64) -> bool {
    first_value == 0 || completed < first_value
}

/// Whether a read of `parent`'s latest-completed child declines now: the
/// child was registered without creation content ([`register_latest`]) and
/// no copy into it has completed by `completed`.
pub fn declines(parent: *mut c_void, completed: u64) -> bool {
    find(parent as usize).is_some_and(|(_, e)| {
        e.slot_stride.load(Ordering::Acquire) != 0
            && !e.initial.load(Ordering::Acquire)
            && before_first_completion(e.copies().first_value, completed)
    })
}
