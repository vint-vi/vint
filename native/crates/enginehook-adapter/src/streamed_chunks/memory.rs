//! The OS memory behind the chunks: each block is its own `VirtualAlloc`
//! (4 KiB pages, 64 KiB allocation granularity, zeroed), and a block given
//! back whole is kept for the next ask of the same size class instead of
//! going back to the OS, like the segment cache of a general-purpose PC
//! allocator (mimalloc, the Windows segment heap).
//!
//! Why not the process heap: the chunks need 4 KiB alignment (the slab keys
//! its blocks by 4 KiB base; the streamer computes a tail as `chunk + kept ..
//! page end`), and a tail give-back decommits pages inside a live block. A
//! heap block has neither (and the Windows heap serves blocks past 512 KiB
//! with `VirtualAlloc` anyway). What the cache removes is the cost per
//! chunk: two system calls, the 64 KiB address reservation of a sub-page
//! ask, and the demand-zero fault on every first-touched page.
//!
//! No reservation is carved: every cached entry is one whole earlier
//! allocation, reused as a whole, bounded by [`MAX_CACHED_BYTES`]. A block
//! whose tail was decommitted is never cached (released at its head's
//! give-back).
//!
//! Content of a reused block: a block of at most [`REUSED_AS_IS_PAGES`]
//! pages is handed out as its last holder left it, like the console arena
//! does for the same asks; a larger one is zeroed over the pages the ask
//! covers, except
//! over the bytes the title's reads write whole ([`take_loaded`]).

use std::ffi::c_void;

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::zeroed::Site;

pub(super) const PAGE: usize = 0x1000;
/// Pages of one 64 KiB allocation granule.
const GRANULE_PAGES: usize = 16;
/// The largest class: 4 MiB. Larger asks are exact and never cached.
const MAX_CLASS_PAGES: usize = 1024;
/// Bytes kept for reuse at most; past it a whole give-back goes to the OS.
pub const MAX_CACHED_BYTES: usize = 64 << 20;
/// The largest ask (pages) a reused block serves without zeroing: the console
/// arena serves every ask of at most 15 pages from the free 4 KiB pages of an
/// already mapped 64 KiB page, with no fill and no mapping command, so the
/// engine never sees zero there on reuse.
pub const REUSED_AS_IS_PAGES: usize = 15;
/// Exact classes `1..=16` pages, then `32..=1024` pages in 64 KiB steps.
const CLASSES: usize = GRANULE_PAGES + MAX_CLASS_PAGES / GRANULE_PAGES - 1;

/// The pages committed for an ask of `pages` pages: exact up to 64 KiB, then
/// rounded up to 64 KiB (the reservation granularity: no address space is
/// lost) up to 4 MiB, exact past it.
pub fn class_pages(pages: usize) -> usize {
    if pages <= GRANULE_PAGES || pages > MAX_CLASS_PAGES { pages } else { pages.next_multiple_of(GRANULE_PAGES) }
}

/// The cache index of a class, `None` for an uncached size.
fn class_index(class: usize) -> Option<usize> {
    match class {
        1..=GRANULE_PAGES => Some(class - 1),
        _ if class <= MAX_CLASS_PAGES && class % GRANULE_PAGES == 0 => Some(class / GRANULE_PAGES + GRANULE_PAGES - 2),
        _ => None,
    }
}

struct Cache {
    free: [Vec<usize>; CLASSES],
    bytes: usize,
    #[cfg(feature = "telemetry")]
    what_if: super::what_if::WhatIf,
}

impl Cache {
    const fn new() -> Self {
        Self {
            free: [const { Vec::new() }; CLASSES],
            bytes: 0,
            #[cfg(feature = "telemetry")]
            what_if: super::what_if::WhatIf::new(),
        }
    }
}

/// Per streamed chunk block taken or returned.
static CACHE_LOCK: enginehook_telemetry::lock::LockStats = enginehook_telemetry::lock::LockStats::new("adapter/streamed-chunks-cache");

static CACHE: enginehook_telemetry::lock::TimedMutex<Cache> = enginehook_telemetry::lock::TimedMutex::new(&CACHE_LOCK, Cache::new());

/// One block for an ask of `pages` pages: its base and committed pages.
/// A fresh block reads as zero; a reused one of at most
/// [`REUSED_AS_IS_PAGES`] pages holds its last holder's bytes, a larger
/// reused one reads as zero over `0..pages` (measured under `site`).
pub fn take(pages: usize, site: Site) -> Result<(usize, usize), Refusal> {
    take_in(&CACHE, pages, 0, site)
}

/// [`take`] for `size` bytes that reads write whole before anything reads
/// them: a reused block holds its last holder's bytes there, and only the
/// rest of its last page is zeroed.
pub fn take_loaded(size: usize) -> Result<(usize, usize), Refusal> {
    take_in(&CACHE, size.div_ceil(PAGE), size, enginehook_telemetry::zero_site!(STREAMED_TAILS))
}

/// [`take`] on a given cache (tests use their own, the process has one); the
/// first `loaded` bytes, at most the pages', are not zeroed.
fn take_in(pool: &enginehook_telemetry::lock::TimedMutex<Cache>, pages: usize, loaded: usize, site: Site) -> Result<(usize, usize), Refusal> {
    let class = class_pages(pages);
    if let Some(index) = class_index(class) {
        let reused = {
            let mut cache = pool.lock().unwrap_or_else(|p| p.into_inner());
            #[cfg(feature = "telemetry")]
            cache.what_if.take(class);
            let base = cache.free[index].pop();
            if base.is_some() {
                cache.bytes -= class * PAGE;
            }
            base
        };
        if let Some(base) = reused {
            if class > REUSED_AS_IS_PAGES {
                let rest = pages * PAGE - loaded;
                // SAFETY: a committed read-write block of `class >= pages`
                // pages this module made and nobody holds; `loaded + rest` is
                // the bytes of `pages`.
                enginehook_telemetry::zeroed!(at site, rest, unsafe {
                    std::ptr::write_bytes((base + loaded) as *mut u8, 0, rest)
                });
                if loaded != 0 {
                    enginehook_telemetry::count!(super::REUSE_LOADED, loaded);
                } else {
                    enginehook_telemetry::count!(super::REUSE_ZEROED, rest);
                }
            } else {
                enginehook_telemetry::count!(super::REUSE_AS_IS, pages * PAGE);
            }
            return Ok((base, class));
        }
    }
    #[cfg(not(feature = "telemetry"))]
    let _ = site;
    // SAFETY: a fresh allocation in this process.
    let base = enginehook_telemetry::zeroed!(PAGES_STREAMED, class * PAGE, unsafe {
        VirtualAlloc(std::ptr::null(), class * PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE)
    });
    if base.is_null() {
        return Err(super::OS_REFUSED);
    }
    Ok((base as usize, class))
}

/// Gives back a block [`take`] made: kept for reuse when `whole` (no page of
/// it decommitted) and the cache has room, else released to the OS. Called
/// with no lock of the chunk book held.
pub fn give(base: usize, class: usize, whole: bool) -> Result<(), Refusal> {
    give_in(&CACHE, base, class, whole)
}

/// [`give`] on a given cache.
fn give_in(pool: &enginehook_telemetry::lock::TimedMutex<Cache>, base: usize, class: usize, whole: bool) -> Result<(), Refusal> {
    if whole && let Some(index) = class_index(class) {
        let mut cache = pool.lock().unwrap_or_else(|p| p.into_inner());
        #[cfg(feature = "telemetry")]
        cache.what_if.give(class);
        if cache.bytes + class * PAGE <= MAX_CACHED_BYTES {
            cache.bytes += class * PAGE;
            cache.free[index].push(base);
            return Ok(());
        }
    }
    // SAFETY: the allocation base `take` made, given back once.
    if unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) } == 0 {
        return Err(super::OS_RELEASE_FAILED);
    }
    Ok(())
}

/// Bytes of the blocks waiting for reuse.
pub fn cached_bytes() -> usize {
    CACHE.lock().unwrap_or_else(|p| p.into_inner()).bytes
}

/// The blocks waiting for reuse, by base (the memory walk names them).
pub fn cached_blocks() -> Vec<usize> {
    CACHE.lock().unwrap_or_else(|p| p.into_inner()).free.iter().flatten().copied().collect()
}

/// Tests of the reuse run on their own cache: the process one is shared by
/// every test that allocates a chunk, so its counters and class lists move
/// under a parallel run.
#[cfg(test)]
pub(super) mod isolated {
    use super::*;

    static STATS: enginehook_telemetry::lock::LockStats = enginehook_telemetry::lock::LockStats::new("adapter/streamed-chunks-cache-test");

    /// A cache of one test.
    pub struct Pool(enginehook_telemetry::lock::TimedMutex<Cache>);

    impl Pool {
        pub fn new() -> Self {
            Self(enginehook_telemetry::lock::TimedMutex::new(&STATS, Cache::new()))
        }
        pub fn take(&self, pages: usize) -> Result<(usize, usize), Refusal> {
            take_in(&self.0, pages, 0, enginehook_telemetry::zero_site!(STREAMED_OBJECTS))
        }
        pub fn take_loaded(&self, size: usize) -> Result<(usize, usize), Refusal> {
            take_in(&self.0, size.div_ceil(PAGE), size, enginehook_telemetry::zero_site!(STREAMED_TAILS))
        }
        pub fn give(&self, base: usize, class: usize, whole: bool) -> Result<(), Refusal> {
            give_in(&self.0, base, class, whole)
        }
        pub fn cached_bytes(&self) -> usize {
            self.0.lock().unwrap_or_else(|p| p.into_inner()).bytes
        }
    }
}
