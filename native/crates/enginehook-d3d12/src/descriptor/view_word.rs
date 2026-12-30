//! View words: one `u32` per CBV/SRV/UAV descriptor that a translated stage
//! reads beside the descriptor.
//!
//! A console buffer descriptor carries facts a D3D12 view does not let a
//! shader query: the element stride a `buffer_load ... idxen` multiplies by
//! (a raw view has none, a structured view's stride is not queryable through
//! the raw handle the stage reads it with), the integer/signed class of a
//! typed view (d16 stores), and the bytes a raw view starts before its
//! 16-byte-aligned D3D12 start (none on RADV, [`buffer_word`]). The word
//! (`enginehook_decompiler::engine::layout`): bits 0..25 stride, bits 26..29 start remainder
//! in bytes, bit 30 signed, bit 31 integer. Texture views, CBVs and null views are 0 (no buffer).
//!
//! The word is written where the descriptor is written, in the same call:
//! the view and CBV creates ([`super::view`], [`super::write`]), the copies
//! ([`super::write::copy_simple`]) and the table fills ([`super::fill`]).
//! Words live beside each CPU heap in normal RAM (the copy sources: the
//! identity staging heap and the plain 3128-entry heaps) and, for the
//! shader-visible identity heap, in one persistently mapped upload buffer of
//! `3 * VIEW_WORD_SLOTS` cells the stages read as the root SRV `t255 space1`,
//! followed by two single words ([`PositionBuffer`])
//! (CPU writes, GPU reads; same retirement as the descriptor beside it).
//! Nothing is written per draw.
//!
//! A native acceleration-structure SRV (the engine's view kind `0xC4`,
//! [`super::view::rtas_srv_desc`]) takes the word [`VIEW_RTAS`] and, in two
//! address words of the same table, the structure's GPU VA: the view base
//! the title's lifted walks read.
//! Every table holds `3 * len` cells: `len` words, then a low/high pair per
//! slot. Copies and fills carry a pair only with a `VIEW_RTAS` word, so no
//! other descriptor write touches it; a pair beside another word is never
//! read.

use std::sync::atomic::{AtomicU32, Ordering};

use enginehook_decompiler::engine::layout::{
    DEFORMED_POINTS, ELEMENT_MASK as VIEW_STRIDE_BITS, SCENE, START_MASK, START_SHIFT as VIEW_START_SHIFT, VIEW_WORD_SLOTS,
};
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_RANGE,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_UNORDERED_ACCESS_VIEW_DESC, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

use super::heaps::HeapRange;
use crate::heap::HeapKind;
use crate::resource::buffer_view::lead_of;
use super::{identity, shape};
use super::resolve::Target;

counters! {
    // Words written at a view or CBV create (one per descriptor).
    pub WORD_PLACED = "view-word/placed";
    // Words carried by a `CopyDescriptorsSimple` of views.
    pub WORD_COPIED = "view-word/copied";
    // Words carried by a table fill (one per record).
    pub WORD_FILLED = "view-word/filled";
    // Native acceleration-structure SRVs placed (dimension-11 create): one
    // `VIEW_RTAS` word and its VA pair.
    pub RTAS_PLACED = "view-word/rtas-placed";
    // `VIEW_RTAS` words whose VA pair a copy or table fill carried.
    pub RTAS_CARRIED = "view-word/rtas-carried";
}

/// A structured stride wider than the word's 26 stride bits.
pub const WORD_STRIDE: &str = "view-word-stride";
/// A raw view whose element count overflows once its start is aligned down.
pub const WORD_RANGE: &str = "view-word-range";
/// A structured view whose byte start or byte size is not a whole number of
/// 4-byte raw elements (`first * stride + offset`, `count * stride`).
pub const WORD_STRUCTURED_UNALIGNED: &str = "view-word-structured-srv-unaligned";
/// A non-empty buffer view whose last element lies past its resource's
/// bytes (`(first + count) * element > width`).
pub const VIEW_BUFFER_RANGE: &str = "descriptor-view-buffer-range";
/// A view that starts off 16 bytes where the programs read no remainder
/// ([`start_read`]): their reads would come from up to 12 bytes before the
/// data.
pub const START_UNREAD: &str = "view-word-start-unread";
/// An identity heap with more slots than the stages' word table addresses.
pub const WORD_HEAP_COUNT: &str = "view-word-heap-count";
/// A typed buffer view whose resource starts a part of an element before the
/// buffer ([`led_start`]).
pub const VIEW_LEAD_ELEMENT: &str = "descriptor-view-lead-element";
/// The device refused the words buffer, or its map.
pub const WORD_BUFFER: &str = "view-word-buffer-create";
/// A copy or fill source whose word names an RTAS view but whose address
/// words are empty: the create that wrote the view did not book its VA.
pub const WORD_RTAS_ADDRESS: &str = "view-word-rtas-address-missing";

/// The word of an acceleration structure's view.
pub const VIEW_RTAS: u32 = SCENE;
/// A typed view of signed numbers.
const VIEW_SIGNED: u32 = 1 << 30;
/// A typed view of integers.
const VIEW_INTEGER: u32 = 1 << 31;
/// The start remainder, in place.
const VIEW_START_MASK: u32 = START_MASK << VIEW_START_SHIFT;

/// Slots the stages address (they clamp the slot to the last one).
pub const VISIBLE_WORDS: u32 = VIEW_WORD_SLOTS;
/// The cells of the visible buffer: the table over the visible slots, then the
/// two words of [`PositionBuffer`].
// VINT, 2026-12-30. A separate immutable calibration block follows the
// two position slots. Neither view indices nor RTAS offsets change.
const TONE_START: u32 = DEFORMED_POINTS + 2;
const VISIBLE_CELLS: u32 = TONE_START + crate::hdr::SCENE_WORDS as u32;
// The stages read a slot's address pair behind all words: the table layout of
// [`WordTable`] over the visible slots.
const _: () = assert!(DEFORMED_POINTS == 3 * VISIBLE_WORDS);

/// `D3D12_SRV_DIMENSION_BUFFER` / `D3D12_UAV_DIMENSION_BUFFER`.
const DIMENSION_BUFFER: i32 = 1;
/// `D3D12_BUFFER_SRV_FLAG_RAW` / `D3D12_BUFFER_UAV_FLAG_RAW`.
const FLAG_RAW: i32 = 1;
/// `DXGI_FORMAT_R32_TYPELESS`: the format of a raw view.
const R32_TYPELESS: i32 = 39;
/// Raw views start on 16 bytes (`D3D12_RAW_UAV_SRV_BYTE_ALIGNMENT`): four
/// 4-byte elements.
const RAW_ALIGN_ELEMENTS: u64 = 4;


/// The word of one buffer view, and the raw view's start aligned down to 16
/// bytes (`first`, `count` in 4-byte elements) with the remainder in the
/// word. Where the host takes the exact start ([`crate::pipeline::exact_view_starts`]) the view
/// keeps its own and the word has none, as the programs expect. Device-free.
#[inline]
pub fn buffer_word(format: i32, raw: bool, stride: u32, first: &mut u64, count: &mut u32) -> Result<u32, &'static str> {
    if raw {
        // No remainder for an empty view, which has no first byte and stays
        // empty, and none where the host takes the exact start.
        let rest = if *count == 0 || crate::pipeline::exact_view_starts() { 0 } else { *first % RAW_ALIGN_ELEMENTS };
        let grown = count.checked_add(rest as u32).ok_or(WORD_RANGE)?;
        *first -= rest;
        *count = grown;
        // A raw view's index is its byte: stride 1.
        return Ok(1 | ((rest as u32 * 4) << VIEW_START_SHIFT));
    }
    if stride != 0 {
        return if stride <= VIEW_STRIDE_BITS { Ok(stride) } else { Err(WORD_STRIDE) };
    }
    // The element and numeric class come from the view decode table.
    let bytes = shape::element_bytes(format).ok_or(shape::BUFFER_FORMAT)? as u32;
    let class = match shape::numeric(format) {
        (true, true) => VIEW_INTEGER | VIEW_SIGNED,
        (true, false) => VIEW_INTEGER,
        _ => 0,
    };
    Ok(bytes | class)
}

/// The word of a checked native SRV desc; a raw buffer view's start is
/// aligned in place. `null` (no resource) answers 0.
pub fn srv_word(desc: &mut D3D12_SHADER_RESOURCE_VIEW_DESC, null: bool) -> Result<u32, &'static str> {
    srv_word_at(desc, null, 0)
}

/// [`srv_word`] for a view whose structured start lies `offset` bytes past
/// its `FirstElement` (an arena node view, [`super::node_view`]). Typed and
/// raw views carry no such offset (`offset` must be 0 for them).
///
/// **Structured SRVs and UAVs are raw views on the host** (the rule's one
/// owner; UAVs since the live node UAV of stride 20 at a node offset of
/// `8 mod 20`, [`structured_raw`]).
pub fn srv_word_at(desc: &mut D3D12_SHADER_RESOURCE_VIEW_DESC, null: bool, offset: u64) -> Result<u32, &'static str> {
    if desc.ViewDimension.0 != DIMENSION_BUFFER {
        return Ok(0);
    }
    // SAFETY: the dimension names the buffer arm.
    let b = unsafe { &mut desc.Anonymous.Buffer };
    let mut stride = b.StructureByteStride;
    let word = buffer_view_word(
        &mut desc.Format.0,
        &mut b.Flags.0,
        &mut stride,
        (&mut b.FirstElement, &mut b.NumElements),
        offset,
    )?;
    b.StructureByteStride = stride;
    Ok(if null { 0 } else { word })
}

/// The word of a checked native UAV desc, as [`srv_word`].
pub fn uav_word(desc: &mut D3D12_UNORDERED_ACCESS_VIEW_DESC, null: bool) -> Result<u32, &'static str> {
    uav_word_at(desc, null, 0)
}

/// [`srv_word_at`] for a UAV (structured UAVs are raw views on the host too).
pub fn uav_word_at(desc: &mut D3D12_UNORDERED_ACCESS_VIEW_DESC, null: bool, offset: u64) -> Result<u32, &'static str> {
    if desc.ViewDimension.0 != DIMENSION_BUFFER {
        return Ok(0);
    }
    // SAFETY: the dimension names the buffer arm.
    let b = unsafe { &mut desc.Anonymous.Buffer };
    let mut stride = b.StructureByteStride;
    let word = buffer_view_word(
        &mut desc.Format.0,
        &mut b.Flags.0,
        &mut stride,
        (&mut b.FirstElement, &mut b.NumElements),
        offset,
    )?;
    b.StructureByteStride = stride;
    Ok(if null { 0 } else { word })
}

/// The word of one buffer view's fields (SRV or UAV), a structured view
/// turned raw ([`structured_raw`]) and a raw start aligned in place; a
/// structured view starts `offset` bytes past its `FirstElement` (typed and
/// raw views carry none). The arena node views call it on their scalars
/// ([`super::view::place_srv`]).
#[inline]
pub(super) fn buffer_view_word(
    format: &mut i32,
    flags: &mut i32,
    stride: &mut u32,
    (first, count): (&mut u64, &mut u32),
    offset: u64,
) -> Result<u32, &'static str> {
    if *flags & FLAG_RAW == 0 && *stride != 0 {
        let structured = structured_raw(format, flags, stride, (first, count), offset)?;
        let raw = buffer_word(R32_TYPELESS, true, 0, first, count)?;
        // The raw word's stride is 1; the stage indexes by the view's own.
        return Ok((raw & !VIEW_STRIDE_BITS) | structured);
    }
    if offset != 0 {
        return Err(WORD_STRUCTURED_UNALIGNED);
    }
    buffer_word(*format, *flags & FLAG_RAW != 0, *stride, first, count)
}

/// A structured view as the raw view over the same bytes: `R32_TYPELESS` +
/// `RAW`, `FirstElement = (first * stride + offset) / 4`, `NumElements =
/// count * stride / 4`; returns the structured stride the word keeps. The
/// translated stage reads every buffer through a raw handle at
/// `index * stride + offset` with the stride from this word, so a byte start
/// that is no multiple of the stride (a node at `8 mod 20`) is expressed. A
/// byte start or size that is not a multiple of 4 is refused by name.
#[inline]
fn structured_raw(
    format: &mut i32,
    flags: &mut i32,
    stride: &mut u32,
    (first, count): (&mut u64, &mut u32),
    offset: u64,
) -> Result<u32, &'static str> {
    let structured = *stride;
    if structured > VIEW_STRIDE_BITS {
        return Err(WORD_STRIDE);
    }
    let start = first.checked_mul(u64::from(structured)).and_then(|s| s.checked_add(offset)).ok_or(WORD_RANGE)?;
    let bytes = u64::from(*count) * u64::from(structured);
    if start % 4 != 0 || bytes % 4 != 0 {
        return Err(WORD_STRUCTURED_UNALIGNED);
    }
    *first = start / 4;
    *count = u32::try_from(bytes / 4).map_err(|_| WORD_RANGE)?;
    *stride = 0;
    *flags |= FLAG_RAW;
    *format = R32_TYPELESS;
    Ok(structured)
}

/// Moves a decoded buffer view past the `lead` bytes its resource holds
/// before the buffer ([`crate::resource::buffer_view`]): a raw or typed
/// start in elements; a structured view's is the byte offset answered here,
/// for [`srv_word_at`] / [`uav_word_at`]. Device-free.
pub(super) fn led_start(format: i32, flags: i32, stride: u32, first: &mut u64, lead: u64) -> Result<u64, &'static str> {
    if lead == 0 {
        return Ok(0);
    }
    let raw = flags & FLAG_RAW != 0;
    if !raw && stride != 0 {
        return Ok(lead);
    }
    let element = if raw { 4 } else { shape::element_bytes(format).ok_or(shape::BUFFER_FORMAT)? };
    if lead % element != 0 {
        return Err(VIEW_LEAD_ELEMENT);
    }
    *first = first.checked_add(lead / element).ok_or(WORD_RANGE)?;
    Ok(0)
}

/// [`led_start`] of an SRV desc on `resource` (0 for a texture view).
pub fn srv_led(desc: &mut D3D12_SHADER_RESOURCE_VIEW_DESC, resource: Option<&ID3D12Resource>) -> Result<u64, &'static str> {
    let Some(resource) = resource.filter(|_| desc.ViewDimension.0 == DIMENSION_BUFFER) else { return Ok(0) };
    let lead = lead_of(resource)?;
    // SAFETY: the dimension names the buffer arm.
    let b = unsafe { &mut desc.Anonymous.Buffer };
    led_start(desc.Format.0, b.Flags.0, b.StructureByteStride, &mut b.FirstElement, lead)
}

/// [`led_start`] of a UAV desc on `resource` (0 for a texture view).
pub fn uav_led(desc: &mut D3D12_UNORDERED_ACCESS_VIEW_DESC, resource: Option<&ID3D12Resource>) -> Result<u64, &'static str> {
    let Some(resource) = resource.filter(|_| desc.ViewDimension.0 == DIMENSION_BUFFER) else { return Ok(0) };
    let lead = lead_of(resource)?;
    // SAFETY: the dimension names the buffer arm.
    let b = unsafe { &mut desc.Anonymous.Buffer };
    led_start(desc.Format.0, b.Flags.0, b.StructureByteStride, &mut b.FirstElement, lead)
}

/// What a converted buffer view (after [`srv_word_at`] / [`uav_word_at`]:
/// raw or typed, the raw start aligned) becomes on the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferView {
    /// The view covers elements inside the resource: created as it is.
    Live,
    /// The view covers no element (the console's empty buffer view: every
    /// read returns 0, every write is dropped). D3D12 refuses
    /// `NumElements = 0`; the same semantics are a null descriptor of the
    /// same dimension and format. The desc is normalised to `FirstElement 0,
    /// NumElements 1` (the runtime validates a null desc's fields; no
    /// resource is read through it) and its word is 0.
    Null,
}

/// The plan of a converted buffer view against its resource's byte `width`
/// (`None`: a null resource, nothing to compare). A non-empty view that runs
/// past `width` is [`VIEW_BUFFER_RANGE`] (never clamped). Device-free.
#[inline]
pub fn buffer_plan(
    format: i32,
    flags: i32,
    (first, count): (&mut u64, &mut u32),
    width: Option<u64>,
) -> Result<BufferView, &'static str> {
    if *count == 0 {
        *first = 0;
        *count = 1;
        return Ok(BufferView::Null);
    }
    let Some(width) = width else { return Ok(BufferView::Live) };
    let element = if flags & FLAG_RAW != 0 {
        4
    } else {
        shape::element_bytes(format).ok_or(shape::BUFFER_FORMAT)?
    };
    let end = first.checked_add(u64::from(*count)).and_then(|e| e.checked_mul(element)).ok_or(VIEW_BUFFER_RANGE)?;
    if end > width {
        return Err(VIEW_BUFFER_RANGE);
    }
    Ok(BufferView::Live)
}

/// [`buffer_plan`] of a converted SRV desc (`Live` for a texture view).
pub fn srv_plan(desc: &mut D3D12_SHADER_RESOURCE_VIEW_DESC, width: Option<u64>) -> Result<BufferView, &'static str> {
    if desc.ViewDimension.0 != DIMENSION_BUFFER {
        return Ok(BufferView::Live);
    }
    // SAFETY: the dimension names the buffer arm.
    let b = unsafe { &mut desc.Anonymous.Buffer };
    buffer_plan(desc.Format.0, b.Flags.0, (&mut b.FirstElement, &mut b.NumElements), width)
}

/// [`buffer_plan`] of a converted UAV desc (`Live` for a texture view).
pub fn uav_plan(desc: &mut D3D12_UNORDERED_ACCESS_VIEW_DESC, width: Option<u64>) -> Result<BufferView, &'static str> {
    if desc.ViewDimension.0 != DIMENSION_BUFFER {
        return Ok(BufferView::Live);
    }
    // SAFETY: the dimension names the buffer arm.
    let b = unsafe { &mut desc.Anonymous.Buffer };
    buffer_plan(desc.Format.0, b.Flags.0, (&mut b.FirstElement, &mut b.NumElements), width)
}

/// The slot of descriptor `k` from engine address `address` inside a plain
/// heap (`address` lies in `range`: [`super::resolve::classify`]).
/// The increment is a power of two ([`super::heaps::register`] refuses any
/// other), so the slot is a shift, not a division.
#[inline]
fn native_slot(range: &HeapRange, address: usize, k: u32) -> u32 {
    ((address - range.cpu_start) >> range.increment.trailing_zeros()) as u32 + k
}

/// The acceleration-structure VA beside the copy-source word of descriptor
/// `k` from `address` (meaningful only where that word is [`VIEW_RTAS`]);
/// `staging` is the identity staging words (device-free).
#[inline]
pub fn address_in(target: Target, address: usize, k: u32, staging: WordTable) -> u64 {
    match target {
        Target::Placed(index) => staging.address(index + k),
        Target::Native(range) => range.words.address(native_slot(&range, address, k)),
    }
}

/// Writes the acceleration-structure VA of descriptor `k` from `address`
/// beside its [`VIEW_RTAS`] word, in the same tables as [`write_word`].
#[inline]
pub fn write_address(target: Target, address: usize, k: u32, va: u64) {
    match target {
        Target::Placed(index) => {
            if let Some(heap) = identity::get() {
                heap.set_address(index + k, va);
            }
        }
        Target::Native(range) => range.words.set_address(native_slot(&range, address, k), va),
    }
}

/// The word of copy or fill source descriptor `k` and, for a [`VIEW_RTAS`]
/// word, its booked VA; an RTAS word with no VA is refused by name.
#[inline]
pub fn carried(word: u32, address: impl FnOnce() -> u64) -> Result<Option<u64>, &'static str> {
    if word != VIEW_RTAS {
        return Ok(None);
    }
    match address() {
        0 => Err(WORD_RTAS_ADDRESS),
        va => {
            count!(RTAS_CARRIED);
            Ok(Some(va))
        }
    }
}

/// Carries the words (and RTAS address pairs) of `count` descriptors from
/// `src` (`from` names it) to `dst` (`to`), as a descriptor copy writes them:
/// the tables and first slots are resolved once, then one load and one or
/// two stores per descriptor. `staging` and `visible` are the identity
/// heap's tables (`NONE` without one). Device-free.
#[inline]
pub fn carry(
    (from, src): (Target, usize),
    (to, dst): (Target, usize),
    count: u32,
    staging: WordTable,
    visible: WordTable,
) -> Result<(), &'static str> {
    let (source, s0) = match from {
        Target::Placed(index) => (staging, index),
        Target::Native(range) => (range.words, native_slot(&range, src, 0)),
    };
    // A placed slot is written in both identity tables, a plain one in its
    // heap's ([`write_word`]).
    let (first, second, d0) = match to {
        Target::Placed(index) => (staging, visible, index),
        Target::Native(range) => (range.words, WordTable::NONE, native_slot(&range, dst, 0)),
    };
    for k in 0..count {
        let word = source.get(s0 + k);
        if let Some(va) = carried(word, || source.address(s0 + k))? {
            first.set_address(d0 + k, va);
            second.set_address(d0 + k, va);
        }
        first.set(d0 + k, word);
        second.set(d0 + k, word);
    }
    Ok(())
}

/// The copy-source word of descriptor `k` from `address` (`target` names it):
/// the word in `staging` (the identity staging words) for a placed slot, the
/// plain heap's word otherwise. Device-free.
#[inline]
pub fn word_in(target: Target, address: usize, k: u32, staging: WordTable) -> u32 {
    match target {
        Target::Placed(index) => staging.get(index + k),
        Target::Native(range) => range.words.get(native_slot(&range, address, k)),
    }
}

/// Names who makes a buffer view that starts off 16 bytes: one log line per
/// shape and title call chain, the first [`MAKER_CALLS`] views of a shape.
#[cfg(feature = "telemetry")]
#[cold]
#[inline(never)]
fn note_start(word: u32, placed: bool) {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, PoisonError};
    const MAKER_CALLS: u32 = 256;
    static MAKERS: Mutex<BTreeMap<(u32, bool), (u32, Vec<String>)>> = Mutex::new(BTreeMap::new());
    let mut makers = MAKERS.lock().unwrap_or_else(PoisonError::into_inner);
    let (calls, chains) = makers.entry((word, placed)).or_default();
    if *calls == MAKER_CALLS {
        return;
    }
    *calls += 1;
    let chain = enginehook_seam::stack::title_chain_here(6);
    if !chains.contains(&chain) {
        let (stride, start) = (word & VIEW_STRIDE_BITS, (word >> VIEW_START_SHIFT) & 0xF);
        tracing::info!(stride, start, placed, chain, "a buffer view starts off 16 bytes");
        chains.push(chain);
    }
}

/// Whether the programs read the start remainder of a view with this word
/// (`engine/layout.rs`): not of a view in an identity record (`placed`), which
/// programs name by heap index, and in a plain heap, whose views go to tables,
/// not of a raw view or of elements of whole 16 bytes.
#[inline]
const fn start_read(word: u32, placed: bool) -> bool {
    let stride = word & VIEW_STRIDE_BITS;
    // A stride of 0 says nothing of the element.
    !placed && stride != 1 && (stride == 0 || !stride.is_multiple_of(16))
}

/// Refuses a view whose start remainder no program would read: the check of
/// the assumption the translated stages are made on, at each write of a view
/// the engine makes. A copy needs none: the engine copies views only into
/// tables, also tables that lie in the identity heap ([`carry`]), whose
/// programs read the remainder by the stride they declare.
#[inline]
pub fn check_start(word: u32, target: Target) -> Result<(), &'static str> {
    if word & VIEW_START_MASK == 0 {
        return Ok(());
    }
    unread_start(word, matches!(target, Target::Placed(_)))
}

#[cold]
#[inline(never)]
fn unread_start(word: u32, placed: bool) -> Result<(), &'static str> {
    if start_read(word, placed) {
        return Ok(());
    }
    let (stride, start) = (word & VIEW_STRIDE_BITS, (word & VIEW_START_MASK) >> VIEW_START_SHIFT);
    let chain = enginehook_seam::stack::title_chain_here(6);
    tracing::error!(stride, start, placed, chain, "a buffer view starts off 16 bytes where no program reads its remainder");
    Err(START_UNREAD)
}

/// Writes the word of descriptor `k` from `address` beside the descriptor the
/// caller writes there: staging and visible for a placed slot, the plain
/// heap's words otherwise.
#[inline]
pub fn write_word(target: Target, address: usize, k: u32, word: u32) {
    #[cfg(feature = "telemetry")]
    if (word >> VIEW_START_SHIFT) & 0xF != 0 {
        note_start(word, matches!(target, Target::Placed(_)));
    }
    match target {
        Target::Placed(index) => {
            if let Some(heap) = identity::get() {
                heap.set_word(index + k, word);
            }
        }
        Target::Native(range) => range.words.set(native_slot(&range, address, k), word),
    }
}

/// One heap's words: `3 * len` cells at `at` (`len` words, then a low/high
/// address pair per slot), alive for the process. Lock-free:
/// distinct slots are written by distinct engine decisions, as the
/// descriptors beside them are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WordTable {
    at: usize,
    len: u32,
}

impl WordTable {
    /// No words (heaps that hold no views, samplers, RTV/DSV).
    pub const NONE: WordTable = WordTable { at: 0, len: 0 };

    /// Zeroed words in normal RAM for a CPU heap of `len` descriptors. The
    /// allocation lives for the process, like the heap registry slot that
    /// reuses it ([`super::heaps`]).
    pub fn leak(len: u32) -> Self {
        let cells: Box<[AtomicU32]> = (0..u64::from(len) * 3).map(|_| AtomicU32::new(0)).collect();
        WordTable { at: Box::leak(cells).as_ptr() as usize, len }
    }

    /// Frees a table [`Self::leak`] made.
    ///
    /// # Safety
    /// `self` came from [`Self::leak`], is freed once, and no reader holds
    /// it any more (no copy of it is used after this call).
    pub unsafe fn free(self) {
        if self.at == 0 {
            return;
        }
        let cells = std::ptr::slice_from_raw_parts_mut(self.at as *mut AtomicU32, self.len as usize * 3);
        // SAFETY: the boxed slice `leak` made, of the same length (caller).
        drop(unsafe { Box::from_raw(cells) });
    }

    /// # Safety
    /// `at` names `3 * len` `u32` cells valid for writes and reads for the
    /// process.
    pub unsafe fn from_raw(at: *mut u32, len: u32) -> Self {
        WordTable { at: at as usize, len }
    }

    /// The table's address (the registry stores it).
    pub const fn at(&self) -> usize {
        self.at
    }

    /// The table's length.
    pub const fn len(&self) -> u32 {
        self.len
    }

    #[inline]
    fn cell(&self, index: u32) -> Option<&AtomicU32> {
        // SAFETY: `at` names `3 * len` cells for the process (constructors).
        (index < self.len).then(|| unsafe { &*(self.at as *const AtomicU32).add(index as usize) })
    }

    /// The low cell of slot `index`'s address pair.
    #[inline]
    fn pair(&self, index: u32) -> Option<&AtomicU32> {
        let at = self.len as usize + 2 * index as usize;
        // SAFETY: `at + 1 < 3 * len` for `index < len` (constructors).
        (index < self.len).then(|| unsafe { &*(self.at as *const AtomicU32).add(at) })
    }

    /// The acceleration-structure VA beside slot `index` (0 outside).
    #[inline]
    pub fn address(&self, index: u32) -> u64 {
        self.pair(index).map_or(0, |lo| {
            // SAFETY: the pair's high cell follows the low one ([`Self::pair`]).
            let hi = unsafe { &*(lo as *const AtomicU32).add(1) };
            u64::from(lo.load(Ordering::Relaxed)) | u64::from(hi.load(Ordering::Relaxed)) << 32
        })
    }

    /// Writes the VA beside slot `index` (ignored outside, as [`Self::set`]).
    #[inline]
    pub fn set_address(&self, index: u32, va: u64) {
        if let Some(lo) = self.pair(index) {
            // SAFETY: as in [`Self::address`].
            let hi = unsafe { &*(lo as *const AtomicU32).add(1) };
            lo.store(va as u32, Ordering::Relaxed);
            hi.store((va >> 32) as u32, Ordering::Relaxed);
        }
    }

    /// The word at `index` (0 outside the table).
    #[inline]
    pub fn get(&self, index: u32) -> u32 {
        self.cell(index).map_or(0, |c| c.load(Ordering::Relaxed))
    }

    /// Writes the word at `index` (ignored outside the table: callers index
    /// inside their heap, which the table covers).
    #[inline]
    pub fn set(&self, index: u32, word: u32) {
        if let Some(c) = self.cell(index) {
            c.store(word, Ordering::Relaxed);
        }
    }

    /// Zeroes the first `len` words (a registry slot taking a new heap).
    pub fn clear(&self, len: u32) {
        (0..len.min(self.len)).for_each(|i| self.set(i, 0));
    }
}

/// A position buffer the title shares between geometries, which no
/// ray-tracing geometry record names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PositionBuffer {
    Deformed,
    Strands,
}

impl PositionBuffer {
    /// The cell the stages read its slot from.
    const fn cell(self) -> usize {
        match self {
            PositionBuffer::Deformed => DEFORMED_POINTS as usize,
            PositionBuffer::Strands => DEFORMED_POINTS as usize + 1,
        }
    }
}

/// The shader-visible words: one GPU-upload buffer (VRAM, CPU-written,
/// write-combined), mapped for the process. The CPU only stores into it.
pub struct VisibleWords {
    /// Diagnostics build: the buffer's range, named for the address report.
    #[cfg(feature = "diagnostics")]
    _named: crate::measure::va_check::NamedRange,
    _resource: ID3D12Resource,
    gpu_va: u64,
    table: WordTable,
}

impl VisibleWords {
    /// Creates the buffer for an identity heap of `count` slots. Committed
    /// resources start zeroed, so every slot reads "no buffer" until written.
    /// A device without GPU-upload heaps fails the create, which is the named
    /// [`WORD_BUFFER`] refusal (logged with the device error); no other heap
    /// takes its place.
    pub fn create(device: &ID3D12Device, count: u32) -> Result<Self, &'static str> {
        if count > VISIBLE_WORDS {
            return Err(WORD_HEAP_COUNT);
        }
        let props = D3D12_HEAP_PROPERTIES { Type: HeapKind::GpuUpload.heap_type(), ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: u64::from(VISIBLE_CELLS) * 4,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        let _doing = enginehook_telemetry::doing::otherwise(enginehook_telemetry::doing::Doing::Buffer);
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: a live device, complete stack descriptions and a local out slot.
        enginehook_telemetry::zeroed!(COMMITTED_WORDS, desc.Width, unsafe {
            device.CreateCommittedResource(
                &props,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut resource,
            )
        })
        .map_err(|error| {
            tracing::error!(seam = "create/descriptors", %error, "view words buffer refused");
            WORD_BUFFER
        })?;
        let resource = resource.ok_or(WORD_BUFFER)?;
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_resource(&resource, None, Default::default(), 0);
        let mut at = std::ptr::null_mut();
        // SAFETY: a GPU-upload buffer maps for the CPU; the empty read range says
        // the CPU never reads it (it only stores). It stays mapped for the process.
        unsafe { resource.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut at)) }.map_err(|_| WORD_BUFFER)?;
        if at.is_null() {
            return Err(WORD_BUFFER);
        }
        // SAFETY: the mapping covers `3 * VISIBLE_WORDS` cells for the resource's
        // life, which `self` owns for the process.
        let table = unsafe { WordTable::from_raw(at.cast(), VISIBLE_WORDS) };
        let calibration = crate::hdr::calibration();
        // SAFETY: this final block has SCENE_WORDS cells, outside all
        // descriptor and position cells. The table is not published yet.
        unsafe {
            at.cast::<u32>().add(TONE_START as usize)
                .copy_from_nonoverlapping(calibration.as_ptr(), calibration.len());
        }
        // SAFETY: a live buffer.
        let gpu_va = unsafe { resource.GetGPUVirtualAddress() };
        Ok(VisibleWords {
            #[cfg(feature = "diagnostics")]
            _named: crate::measure::va_check::named(&resource, "view-words"),
            _resource: resource,
            gpu_va,
            table,
        })
    }

    /// The buffer's GPU address (the root SRV the lists set).
    pub fn gpu_va(&self) -> u64 {
        self.gpu_va
    }

    /// The words the stages read.
    pub fn table(&self) -> WordTable {
        self.table
    }

    /// Writes the identity-heap slot of one of the title's two shared
    /// position buffers ([`PositionBuffer`]) behind the table.
    pub fn set_position_slot(&self, buffer: PositionBuffer, slot: u32) {
        // SAFETY: `create` mapped the two position cells before TONE_START.
        unsafe { &*(self.table.at as *const AtomicU32).add(buffer.cell()) }.store(slot, Ordering::Relaxed);
    }
}

#[cfg(test)]
#[path = "tests_view_word.rs"]
mod tests;
