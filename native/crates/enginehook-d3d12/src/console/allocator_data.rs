//! Per-allocator GPU-read data: the small CPU-written inputs a command records
//! by GPU address (today the 3x4 BLAS geometry transforms of the `rt-native-dxr`
//! builds), placed in persistently mapped UPLOAD buffers owned by the console
//! allocator the list records into. This is a PC title's per-allocator upload
//! allocator.
//!
//! - **Object**: CPU writes once, the GPU reads during the recorded command:
//!   one upload-heap allocation (`GENERIC_READ`), bump-placed.
//! - **Allocation**: [`AllocatorData`] inside the [`ConsoleAllocator`]
//!   box; blocks of [`BLOCK_BYTES`] (a larger request gets a block of its own
//!   size), each a buffer placed in the pooled heaps of the one GPU memory
//!   allocator ([`crate::resource::alloc`]). Never a committed resource: the
//!   blocks grow on the title's recording threads, inside the frame, and a
//!   committed create is a kernel video-memory allocation there
//!   (milliseconds in a streaming burst). The blocks grow on demand with no bound of our own:
//!   the volume is the title's BLAS builds per allocator generation
//!   (streaming-driven, not bounded statically), so only the host's refusal
//!   of a block stops it.
//! - **Completion**: the bytes are written before the command that names them
//!   is recorded; the list's submission orders the GPU read after the write.
//! - **Retirement**: the engine resets the allocator (slot `+0x40`) only after its own fence passed every list recorded on it; that reset is
//!   the one point where [`AllocatorData::rewind`] makes the upload and argument blocks reusable, and gives the output and scratch blocks
//!   back to the stock all console allocators share (`resource::alloc::build_blocks`): the next list that needs one takes it, whatever
//!   allocator it records into. A list closed and never submitted changes nothing: the reset ends its recording as D3D12 ends that of a list
//!   whose command allocator is reset, so it cannot run after it. The same fact makes the reset the one point where an upload or argument
//!   block that no list used for [`IDLE_REWINDS`] consecutive resets is retired (the GPU finished every list recorded on it, as for reuse):
//!   its range is returned by the heap reserve thread ([`Allocator::free_later`]), so the reset frees no memory on the title's thread. The
//!   rest are released with the box. Telemetry: `console/allocator-data-grown` and `-released` (bytes; their difference is what the
//!   allocators hold).
//! - **Failure**: `allocator-data-create`/`allocator-data-map` when the host
//!   refuses a block (out of memory), `allocator-data-shape` for a request
//!   whose block size overflows; nothing is placed then.
//!
//! # GPU-written outputs
//!
//! The same allocator also lends GPU-only scratch outputs a command writes and
//! a later command of the same list reads (the `rt-native-dxr` decode pass
//! writes the native positions and indices a BLAS build reads):
//! default-heap buffers with `ALLOW_UNORDERED_ACCESS`, created in `COMMON` in
//! the ray-tracing build pools, bump-reserved by [`AllocatorData::reserve`] in
//! blocks of [`OUTPUT_BLOCK_BYTES`] from the shared stock, or new ones
//! ([`Allocator::take_build_block`]; `allocator-output-create` when the host
//! refuses one). The CPU never touches them. They go back at the same
//! allocator reset.
//!
//! Indirect-argument records the port builds on the GPU (the one-dimensional
//! mesh record) come from blocks of
//! their own ([`AllocatorData::reserve_arguments`], [`ARGUMENT_BLOCK_BYTES`]): only buffer barriers ever touch them, never the decode pass's
//! transitions.
//!
//! Build scratch (the `rt-native-dxr` rehydrate, whose title call passes none)
//! comes from the same owner but from blocks of its own
//! ([`AllocatorData::reserve_scratch`]): scratch must stay
//! `UNORDERED_ACCESS` during the build, while the decode pass moves the blocks
//! it wrote to `NON_PIXEL_SHADER_RESOURCE` for the same builds.
//!
//! A list that lends itself [`RECORDING_BYTES`] of either kind writes the same
//! ranges again from there on ([`AllocatorData::start_again`]), after one
//! barrier, as the title does with its own build scratch: a burst of streamed
//! structures in one list took up to 700 MiB otherwise.
//!
//! [`ConsoleAllocator`]: super::allocator::ConsoleAllocator

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RANGE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ, ID3D12Resource,
};

use crate::heap::HeapKind;
use crate::resource::alloc::heaps::PLACEMENT_ALIGN;
use crate::resource::alloc::{Allocator, BUILD_BLOCK_BYTES, PlacedResource};
use crate::resource::buffer::buffer_desc;

enginehook_telemetry::counters! {
    pub DATA_GROWN = "console/allocator-data-grown";
    pub DATA_RELEASED = "console/allocator-data-released";
    // A recording that took its limit writes its own ranges again.
    pub DATA_AGAIN = "console/allocator-outputs-again";
    // One block taken or made (placed, addressed, mapped), timed on the thread that
    // records the list: frame time.
    pub DATA_GROW_TIME = "console/allocator-data-grow-time";
}

/// Every console allocator's live block bytes, upload data and GPU outputs
/// (measuring build only; see [`live_bytes`]).
static LIVE_UPLOAD: AtomicU64 = AtomicU64::new(0);
static LIVE_OUTPUT: AtomicU64 = AtomicU64::new(0);

/// The bytes of upload data and of GPU-output blocks all console allocators
/// hold now (zero unless the measuring build).
pub fn live_bytes() -> (u64, u64) {
    (LIVE_UPLOAD.load(Ordering::Relaxed), LIVE_OUTPUT.load(Ordering::Relaxed))
}

fn live(counter: &AtomicU64, grown: u64, released: u64) {
    if enginehook_telemetry::enabled() {
        counter.fetch_add(grown, Ordering::Relaxed);
        counter.fetch_sub(released, Ordering::Relaxed);
    }
}

/// Consecutive resets a block may go unused before it is released.
pub const IDLE_REWINDS: u32 = 8;

/// One block: the placement granularity of a buffer.
pub const BLOCK_BYTES: u64 = 64 * 1024;

/// One GPU-output block. A streaming burst of BLAS rehydrates (97 builds,
/// 132 MiB of structures in one second) passed 512 MiB of outputs in one
/// allocator generation; the blocks grow with it.
pub const OUTPUT_BLOCK_BYTES: u64 = BUILD_BLOCK_BYTES;
/// The outputs, and the scratch, one list takes before it uses them again: the
/// bytes of the title's own build scratch buffer, which it writes again from
/// the start after a barrier once a batch passes its end.
pub const RECORDING_BYTES: u64 = 40 << 20;
/// One indirect-argument block: a few hundred 12-byte records a frame.
pub const ARGUMENT_BLOCK_BYTES: u64 = 64 * 1024;
/// The host refused an output block.
pub const OUTPUT_CREATE: &str = "allocator-output-create";

/// The host refused a block.
pub const CREATE: &str = "allocator-data-create";
/// The host refused to map a block.
pub const MAP: &str = "allocator-data-map";
/// A request with a zero or non-power-of-two alignment, no bytes, or a
/// length whose block size does not fit 64 bits.
pub const SHAPE: &str = "allocator-data-shape";

struct Block {
    /// Holds the buffer (and its mapping) until the block is retired.
    placed: PlacedResource,
    cpu: *mut u8,
    gpu_va: u64,
    bytes: u64,
    used: u64,
    /// Consecutive resets this block went unused.
    idle: u32,
}

impl Block {
    /// The aligned offset where `len` bytes fit, if they do.
    fn fit(&self, len: u64, align: u64) -> Option<u64> {
        let at = self.used.checked_add(align - 1)? & !(align - 1);
        (at.checked_add(len)? <= self.bytes).then_some(at)
    }
}

/// The block leaves its allocator: the address check stops knowing its range
/// as live (the address check knows every block's range for as long as an
/// allocator holds it, `va_check::block_created`).
fn leave(placed: PlacedResource) -> PlacedResource {
    #[cfg(feature = "diagnostics")]
    crate::measure::va_check::block_destroyed(&placed.resource);
    placed
}

/// One default-heap UAV block the GPU writes.
struct OutputBlock {
    placed: PlacedResource,
    gpu_va: u64,
    bytes: u64,
    used: u64,
    /// Consecutive resets this block went unused (argument blocks only).
    idle: u32,
}

/// The blocks lent for one use: decode outputs, or build scratch.
#[derive(Default)]
struct Lent {
    blocks: Vec<OutputBlock>,
    /// The first block that may still have room.
    current: usize,
    /// Where the present recording's own ranges start: block, and byte in it.
    from: (usize, u64),
    /// Bytes the present recording asked for since it started there.
    taken: u64,
}

impl Lent {
    /// Another recording asks from here on.
    fn begin(&mut self) {
        self.from = (self.current, self.blocks.get(self.current).map_or(0, |block| block.used));
        self.taken = 0;
    }

    /// The present recording's ranges are free again; nobody else's are.
    fn start_again(&mut self) {
        let (first, used) = self.from;
        for (at, block) in self.blocks.iter_mut().enumerate().skip(first) {
            block.used = if at == first { used } else { 0 };
        }
        self.current = first;
        self.taken = 0;
    }
}

/// A GPU-output reservation: the block's resource (for its state
/// transitions) and the reserved range's GPU address.
pub struct Reserved {
    pub resource: ID3D12Resource,
    pub gpu_va: u64,
    /// The range's byte offset in `resource`.
    pub offset: u64,
}

/// Placed upload bytes as a copy source: the block and the byte offset.
pub struct Located {
    pub resource: ID3D12Resource,
    pub offset: u64,
}

/// The blocks of one console allocator.
pub struct AllocatorData {
    /// Where the blocks are placed and returned.
    memory: Arc<Allocator>,
    blocks: Vec<Block>,
    /// The first block that may still have room.
    current: usize,
    total: u64,
    outputs: Lent,
    /// The bytes of every output and scratch block (one bound).
    output_total: u64,
    scratch: Lent,
    /// The recording the last ranges of `outputs` and `scratch` are for
    /// ([`Self::records`]).
    recording: u64,
    arguments: Vec<OutputBlock>,
    arguments_current: usize,
    /// The words [`Self::place_same`] placed last since the rewind: their
    /// block, their offset in it and the words.
    same: Option<(usize, u64, [u8; SAME_BYTES])>,
}

/// The length of the words [`AllocatorData::place_same`] keeps.
pub const SAME_BYTES: usize = 8;

// SAFETY: the mapped pointers address upload memory owned by the blocks'
// resources; every access goes through the allocator's mutex.
unsafe impl Send for AllocatorData {}

impl AllocatorData {
    /// No blocks yet; they will be placed by `memory`.
    pub fn new(memory: Arc<Allocator>) -> Self {
        Self {
            memory,
            blocks: Vec::new(),
            current: 0,
            total: 0,
            outputs: Lent::default(),
            output_total: 0,
            scratch: Lent::default(),
            recording: 0,
            arguments: Vec::new(),
            arguments_current: 0,
            same: None,
        }
    }

    /// Copies `bytes` into upload memory aligned to `align` and answers its GPU
    /// address. The memory stays unchanged until [`Self::rewind`].
    pub fn place(
        &mut self,
        bytes: &[u8],
        align: u64,
    ) -> Result<u64, &'static str> {
        let (index, at) = self.place_in(bytes, align)?;
        Ok(self.blocks[index].gpu_va + at)
    }

    /// [`Self::place`] answering the block and offset, for a recorded copy
    /// that reads the bytes, and for words a caller places again and again
    /// (the constant words of every indirect-argument record): placed once,
    /// and named again for as long as the caller asks for the same words. Placed
    /// bytes stay unchanged until [`Self::rewind`], which forgets them, so the
    /// range named again holds exactly `bytes`.
    ///
    /// The upload block is write-combined memory: a store there makes the
    /// next locked instruction (the reference taken for [`Located`], the
    /// caller's unlock) wait for the processor's combining buffers, about
    /// 100 ns. Naming the words again stores nothing.
    pub fn place_same(
        &mut self,
        bytes: &[u8; SAME_BYTES],
        align: u64,
    ) -> Result<Located, &'static str> {
        if align == 0 || !align.is_power_of_two() || align > BLOCK_BYTES {
            return Err(SHAPE);
        }
        let (index, at) = match self.same {
            Some((index, at, kept)) if kept == *bytes && at % align == 0 => (index, at),
            _ => {
                let placed = self.place_in(bytes, align)?;
                self.same = Some((placed.0, placed.1, *bytes));
                placed
            }
        };
        Ok(Located { resource: self.blocks[index].placed.resource.clone(), offset: at })
    }

    fn place_in(&mut self, bytes: &[u8], align: u64) -> Result<(usize, u64), &'static str> {
        let len = bytes.len() as u64;
        if len == 0 || align == 0 || !align.is_power_of_two() || align > BLOCK_BYTES {
            return Err(SHAPE);
        }
        let (index, at) = match self.find(len, align) {
            Some(found) => found,
            None => {
                self.grow(len)?;
                let index = self.blocks.len() - 1;
                (index, 0)
            }
        };
        let block = &mut self.blocks[index];
        // SAFETY: `at + len <= block.bytes` (fit or a fresh block of at least
        // `len`), inside the block's persistent mapping.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), block.cpu.add(at as usize), bytes.len()) };
        block.used = at + len;
        Ok((index, at))
    }

    fn find(&mut self, len: u64, align: u64) -> Option<(usize, u64)> {
        while self.current < self.blocks.len() {
            if let Some(at) = self.blocks[self.current].fit(len, align) {
                return Some((self.current, at));
            }
            self.current += 1;
        }
        None
    }

    fn grow(&mut self, len: u64) -> Result<(), &'static str> {
        enginehook_telemetry::timed!(DATA_GROW_TIME);
        let bytes = block_size(len, BLOCK_BYTES)?;
        // 64 KiB aligned like a committed buffer, never the tight 256 B:
        // `place` answers any alignment up to a block from the offset alone.
        let desc = D3D12_RESOURCE_DESC { Alignment: PLACEMENT_ALIGN, ..buffer_desc(bytes, D3D12_RESOURCE_FLAG_NONE) };
        let placed = self
            .memory
            .create_placed_resource(HeapKind::Upload, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None)
            .map_err(|_| CREATE)?;
        let mut cpu: *mut core::ffi::c_void = std::ptr::null_mut();
        // The CPU never reads this memory: an empty read range.
        let none = D3D12_RANGE { Begin: 0, End: 0 };
        // SAFETY: a live upload buffer; mapped once for its whole life.
        let mapped = unsafe { placed.resource.Map(0, Some(&none), Some(&mut cpu)) };
        if mapped.is_err() || cpu.is_null() {
            // Never used: its range goes straight back.
            let _ = self.memory.free_placed(placed);
            return Err(MAP);
        }
        // SAFETY: a live buffer resource.
        let gpu_va = unsafe { placed.resource.GetGPUVirtualAddress() };
        #[cfg(feature = "diagnostics")]
        crate::measure::va_check::block_created(&placed.resource, 0);
        self.blocks.push(Block { placed, cpu: cpu.cast(), gpu_va, bytes, used: 0, idle: 0 });
        self.current = self.blocks.len() - 1;
        self.total += bytes;
        live(&LIVE_UPLOAD, bytes, 0);
        enginehook_telemetry::count!(DATA_GROWN, bytes);
        Ok(())
    }

    /// The next reservations are for `recording`, one list's from its reset to
    /// its close. The ranges between two calls that name different ones belong
    /// to the first, however the lists' calls alternate.
    pub fn records(&mut self, recording: u64) {
        if std::mem::replace(&mut self.recording, recording) != recording {
            self.outputs.begin();
            self.scratch.begin();
        }
    }

    /// Whether `recording` took [`RECORDING_BYTES`] of outputs or of scratch:
    /// then its ranges are handed out again from the first one. The caller
    /// records the barrier that ends their use so far.
    pub fn start_again(&mut self, recording: u64) -> bool {
        let full = self.outputs.taken.max(self.scratch.taken) >= RECORDING_BYTES;
        if self.recording != recording || !full {
            return false;
        }
        self.outputs.start_again();
        self.scratch.start_again();
        enginehook_telemetry::count!(DATA_AGAIN);
        true
    }

    /// Reserves `len` bytes of GPU-only output aligned to `align` and answers
    /// its block and GPU address. The range is this list's until
    /// [`Self::rewind`] or [`Self::start_again`]; nothing is written by the CPU.
    pub fn reserve(
        &mut self,
        len: u64,
        align: u64,
    ) -> Result<Reserved, &'static str> {
        reserve_in(
            &self.memory,
            &mut self.outputs.blocks,
            &mut self.outputs.current,
            &mut self.output_total,
            (len, align),
            OUTPUT_BLOCK_BYTES,
        )
        .inspect(|_| self.outputs.taken += len)
    }

    /// [`Self::reserve`] from the indirect-argument blocks
    /// ([`ARGUMENT_BLOCK_BYTES`]): a record the list copies, then reads as
    /// `ExecuteIndirect` arguments.
    pub fn reserve_arguments(
        &mut self,
        len: u64,
        align: u64,
    ) -> Result<Reserved, &'static str> {
        reserve_in(
            &self.memory,
            &mut self.arguments,
            &mut self.arguments_current,
            &mut self.output_total,
            (len, align),
            ARGUMENT_BLOCK_BYTES,
        )
    }

    /// [`Self::reserve`] from the scratch blocks: never a block the decode
    /// pass transitions, so the range stays `UNORDERED_ACCESS` for a build.
    pub fn reserve_scratch(
        &mut self,
        len: u64,
        align: u64,
    ) -> Result<Reserved, &'static str> {
        reserve_in(
            &self.memory,
            &mut self.scratch.blocks,
            &mut self.scratch.current,
            &mut self.output_total,
            (len, align),
            OUTPUT_BLOCK_BYTES,
        )
        .inspect(|_| self.scratch.taken += len)
    }

    /// Every block is free again: called only by the allocator's `Reset`, which
    /// the engine issues after its fence passed every list recorded on it.
    /// A block no list used for [`IDLE_REWINDS`] consecutive resets is
    /// retired here: the GPU finished with it by the same fact, and the heap
    /// reserve thread returns its range. The output and scratch blocks go
    /// back to the stock of all allocators.
    pub fn rewind(&mut self) {
        let mut retired = Vec::new();
        let mut released = 0;
        for block in self.blocks.extract_if(.., |b| !age(&mut b.used, &mut b.idle)) {
            released += block.bytes;
            retired.push(leave(block.placed));
        }
        self.total -= released;
        live(&LIVE_UPLOAD, 0, released);
        self.current = 0;
        // Its block is free again, or gone.
        self.same = None;
        let mut output_released = 0;
        for block in self.arguments.extract_if(.., |b| !age(&mut b.used, &mut b.idle)) {
            output_released += block.bytes;
            retired.push(leave(block.placed));
        }
        output_released += self.give_back();
        self.output_total -= output_released;
        live(&LIVE_OUTPUT, 0, output_released);
        self.arguments_current = 0;
        if released + output_released > 0 {
            enginehook_telemetry::count!(DATA_RELEASED, released + output_released);
        }
        if !retired.is_empty() {
            self.memory.free_later(retired);
        }
    }

    /// Gives every output and scratch block back to the stock; answers their
    /// bytes. The GPU is done with them ([`Self::rewind`]).
    fn give_back(&mut self) -> u64 {
        let (outputs, scratch) = (std::mem::take(&mut self.outputs), std::mem::take(&mut self.scratch));
        self.recording = 0;
        if outputs.blocks.is_empty() && scratch.blocks.is_empty() {
            return 0;
        }
        let mut bytes = 0;
        let blocks = outputs.blocks.into_iter().chain(scratch.blocks);
        let blocks = blocks.map(|block| {
            bytes += block.bytes;
            leave(block.placed)
        });
        self.memory.give_build_blocks(blocks.collect());
        bytes
    }

    /// The bytes of every GPU-output block this allocator holds.
    pub fn output_committed(&self) -> u64 {
        self.output_total
    }

    /// The bytes of every block this allocator holds.
    pub fn committed(&self) -> u64 {
        self.total
    }
}

impl Drop for AllocatorData {
    fn drop(&mut self) {
        live(&LIVE_UPLOAD, 0, self.total);
        live(&LIVE_OUTPUT, 0, self.output_total);
        self.give_back();
        let blocks = self.arguments.drain(..).map(|b| b.placed);
        let retired: Vec<_> = self.blocks.drain(..).map(|b| b.placed).chain(blocks).map(leave).collect();
        if !retired.is_empty() {
            self.memory.free_later(retired);
        }
    }
}

/// Bump-reserves `len` bytes aligned to `align` in `blocks` from `current`
/// on, or in another default-heap UAV block of `block_bytes` granularity,
/// from the shared stock or new, counted in `total` (no bound of our own: the
/// host refuses a block).
fn reserve_in(
    memory: &Allocator,
    blocks: &mut Vec<OutputBlock>,
    current: &mut usize,
    total: &mut u64,
    (len, align): (u64, u64),
    block_bytes: u64,
) -> Result<Reserved, &'static str> {
    if len == 0 || align == 0 || !align.is_power_of_two() || align > block_bytes {
        return Err(SHAPE);
    }
    let fit = |block: &OutputBlock| {
        let at = block.used.checked_add(align - 1)? & !(align - 1);
        (at.checked_add(len)? <= block.bytes).then_some(at)
    };
    while *current < blocks.len() {
        if let Some(at) = fit(&blocks[*current]) {
            let block = &mut blocks[*current];
            block.used = at + len;
            return Ok(Reserved { resource: block.placed.resource.clone(), gpu_va: block.gpu_va + at, offset: at });
        }
        *current += 1;
    }
    let bytes = block_size(len, block_bytes)?;
    enginehook_telemetry::timed!(DATA_GROW_TIME);
    let placed = memory.take_build_block(bytes).map_err(|_| OUTPUT_CREATE)?;
    let resource = placed.resource.clone();
    // SAFETY: a live buffer resource.
    let gpu_va = unsafe { resource.GetGPUVirtualAddress() };
    #[cfg(feature = "diagnostics")]
    crate::measure::va_check::block_created(&resource, 0);
    blocks.push(OutputBlock { placed, gpu_va, bytes, used: len, idle: 0 });
    *current = blocks.len() - 1;
    *total += bytes;
    live(&LIVE_OUTPUT, bytes, 0);
    enginehook_telemetry::count!(DATA_GROWN, bytes);
    Ok(Reserved { resource, gpu_va, offset: 0 })
}

/// The size of a new block for `len` bytes: whole blocks of
/// `granule`, or `allocator-data-shape` when that does not fit 64 bits.
pub(crate) fn block_size(len: u64, granule: u64) -> Result<u64, &'static str> {
    len.div_ceil(granule).checked_mul(granule).ok_or(SHAPE)
}

/// One block's reset (pure): its use this generation clears its idle run,
/// no use extends it; answers whether the block is kept.
pub(crate) fn age(used: &mut u64, idle: &mut u32) -> bool {
    *idle = if *used == 0 { idle.saturating_add(1) } else { 0 };
    *used = 0;
    *idle < IDLE_REWINDS
}

#[cfg(test)]
#[path = "allocator_data_tests.rs"]
mod tests;
