//! The console general-purpose allocator export (`XMemAlloc`/`XMemFree`),
//! served for CPU-only shapes with ordinary process memory.
//!
//! Callers: the audio
//! mixer (DSP buffer, ring; allocator id Audio, physical-cacheable for the
//! console audio coprocessor, which a PC does not have), the device-lost
//! diagnostics block and Bink's own heap (middleware id, heap-cacheable).
//! None of them hands the memory to the GPU.
//!
//! The attribute word is decoded once per call into a [`Shape`]. A shape the
//! GPU or another device would read (every `GRAPHICS_*` type, physical
//! write-combined/uncached, physical cacheable outside the audio allocator,
//! 32-bit mapping) is a named refusal: such memory belongs to a D3D seam at
//! the engine decision, never to this export. The page size is a console
//! placement hint and is not honoured (no large pages). The memory is not
//! zeroed (`XMemAlloc` has `malloc` semantics).
//!
//! The book keeps the layout of each live allocation so `XMemFree`, which
//! gets no size, releases exactly what was handed out and refuses a base it
//! does not own. Calls are rare (boot, movie open), so the lock is off the
//! frame path.

#[cfg(test)]
mod tests;

use std::alloc::Layout;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{LazyLock, Mutex};

use enginehook_contract::refusal::{Refusal, hex, stop_with};

/// The seam name every refusal of this module stops with.
const SEAM: &str = "cpu-alloc-export";

/// The one DLL this module serves (only its two general-purpose exports).
pub const DLL: &str = crate::native_host::TITLE_MEMORY_DLL;

/// `eXALLOCAllocatorId_Audio` (`xmem.h`).
const ALLOCATOR_AUDIO: u8 = 129;

/// `XALLOC_MEMTYPE_*` (`xmem.h`).
const MEMTYPE_HEAP_CACHEABLE: u8 = 0x0;
const MEMTYPE_PHYSICAL_CACHEABLE: u8 = 0x7;
const MEMTYPE_LAST: u8 = 0xC;

/// `XALLOC_ALIGNMENT_4` .. `XALLOC_ALIGNMENT_512K`: code `n` means `1 << n`.
const ALIGNMENT_CODE_MIN: u8 = 0x2;
const ALIGNMENT_CODE_MAX: u8 = 0x13;

/// Alignment of `XALLOC_ALIGNMENT_ANY`: the x64 allocation granularity of
/// the default heap (`MEMORY_ALLOCATION_ALIGNMENT`).
const ALIGNMENT_ANY: usize = 16;

/// One `XALLOC_ATTRIBUTES` word, bit fields as `xmem.h` declares them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attributes {
    pub object_type: u16,
    pub page_size: u8,
    pub allocator_id: u8,
    pub alignment: u8,
    pub memory_type: u8,
    pub address_32bit: bool,
    pub reserved: u32,
}

impl Attributes {
    /// `ObjectType:14, PageSize:2, AllocatorId:8, Alignment:5, MemoryType:4,
    /// Address32BitMapping:1, reserved:30`.
    pub const fn decode(word: u64) -> Self {
        Self {
            object_type: (word & 0x3fff) as u16,
            page_size: ((word >> 14) & 0x3) as u8,
            allocator_id: ((word >> 16) & 0xff) as u8,
            alignment: ((word >> 24) & 0x1f) as u8,
            memory_type: ((word >> 29) & 0xf) as u8,
            address_32bit: (word >> 33) & 1 != 0,
            reserved: (word >> 34) as u32,
        }
    }
}

/// The served request: a CPU-only block of `layout`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub layout: Layout,
    pub allocator_id: u8,
    pub memory_type: u8,
}

/// Decodes one `XMemAlloc(size, attributes)` request, or names why it is not
/// a CPU-only shape.
pub fn decode(size: u64, word: u64) -> Result<Shape, Refusal> {
    let a = Attributes::decode(word);
    if a.reserved != 0 {
        return Err(Refusal::new("cpu-alloc-reserved-bits"));
    }
    if a.address_32bit {
        return Err(Refusal::new("cpu-alloc-32bit-mapping"));
    }
    match a.memory_type {
        MEMTYPE_HEAP_CACHEABLE => {}
        // Physical-cacheable is CPU-cacheable memory the console audio
        // coprocessor reads; on PC the mixer runs on the CPU.
        MEMTYPE_PHYSICAL_CACHEABLE if a.allocator_id == ALLOCATOR_AUDIO => {}
        t if t <= MEMTYPE_LAST => return Err(Refusal::new("cpu-alloc-gpu-shape")),
        _ => return Err(Refusal::new("cpu-alloc-memory-type")),
    }
    let align = match a.alignment {
        0 => ALIGNMENT_ANY,
        n @ ALIGNMENT_CODE_MIN..=ALIGNMENT_CODE_MAX => 1usize << n,
        _ => return Err(Refusal::new("cpu-alloc-alignment")),
    };
    if size == 0 {
        return Err(Refusal::new("cpu-alloc-zero-size"));
    }
    let size = usize::try_from(size).map_err(|_| Refusal::new("cpu-alloc-size"))?;
    let layout = Layout::from_size_align(size, align.max(ALIGNMENT_ANY))
        .map_err(|_| Refusal::new("cpu-alloc-size"))?;
    Ok(Shape {
        layout,
        allocator_id: a.allocator_id,
        memory_type: a.memory_type,
    })
}

/// Live allocations: base → shape. One owner, keyed by the base handed out.
static BOOK: LazyLock<Mutex<HashMap<usize, Shape>>> = LazyLock::new(Default::default);

/// Allocates `shape` and books it. `None` when the OS refused.
pub fn allocate(shape: Shape) -> Option<*mut u8> {
    // SAFETY: `decode` never yields a zero-size layout.
    let base = unsafe { std::alloc::alloc(shape.layout) };
    if base.is_null() {
        return None;
    }
    BOOK.lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(base as usize, shape);
    Some(base)
}

/// Releases `base` freed with `word`. A base this export did not hand out,
/// or attributes that name another allocator or memory type, is refused and
/// leaves the book unchanged.
pub fn release(base: usize, word: u64) -> Result<(), Refusal> {
    let a = Attributes::decode(word);
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let shape = *book
        .get(&base)
        .ok_or(Refusal::new("cpu-free-unknown-base"))?;
    if shape.allocator_id != a.allocator_id || shape.memory_type != a.memory_type {
        return Err(Refusal::new("cpu-free-attributes-mismatch"));
    }
    book.remove(&base);
    drop(book);
    // SAFETY: `base` was returned by `alloc` with exactly this layout and
    // was just removed from the book, so it is released once.
    unsafe { std::alloc::dealloc(base as *mut u8, shape.layout) };
    Ok(())
}

/// The host address of export `name`, when `dll` is the console memory
/// library. Only the general-purpose pair is served; every other name stays
/// unresolved and stops by name when called.
pub fn export(dll: &str, name: &str) -> Option<usize> {
    if !dll.eq_ignore_ascii_case(DLL) {
        return None;
    }
    match name {
        "XMemAlloc" => Some(title_cpu_alloc as *const () as usize),
        "XMemFree" => Some(title_cpu_free as *const () as usize),
        _ => None,
    }
}

/// `PVOID XMemAlloc(SIZE_T dwSize, ULONGLONG dwAttributes)`.
unsafe extern "system" fn title_cpu_alloc(size: usize, word: u64) -> *mut c_void {
    let shape = decode(size as u64, word).unwrap_or_else(|why| {
        stop_with(SEAM, why, &[("size", hex(size as u64)), ("attributes", hex(word))])
    });
    match allocate(shape) {
        Some(base) => base.cast(),
        None => stop_with(
            SEAM,
            Refusal::new("cpu-alloc-os-refused"),
            &[("size", hex(size as u64)), ("attributes", hex(word))],
        ),
    }
}

/// `VOID XMemFree(PVOID lpAddress, ULONGLONG dwAttributes)`. A null base is
/// a no-op, as for `free`.
unsafe extern "system" fn title_cpu_free(base: *mut c_void, word: u64) {
    if base.is_null() {
        return;
    }
    if let Err(why) = release(base as usize, word) {
        stop_with(SEAM, why, &[("base", hex(base as u64)), ("attributes", hex(word))]);
    }
}
