//! Every place that zeroes memory, by name (measuring build): how often, how
//! many bytes and what it costs.
//!
//! - `zeroed/set/..`: bytes written with zeros by the CPU, inside our code.
//! - `zeroed/pages/..`: memory asked zeroed of the system. The time is the
//!   ask's; the zeroing itself comes at the first touch, page by page.
//! - `zeroed/heap/..`: D3D12 heaps and committed resources made without the
//!   not-zeroed flag, with the time of the whole create.
//! - `zeroed/gpu/..`: clears and discards on the card, the title's and ours,
//!   counted when recorded. No time.
//!
//! Counters only: nothing here changes what is zeroed.

/// The smallest zeroing that is timed; below it the clock would cost a good
/// part of what it measures.
pub const TIMED_FROM: u64 = 4096;

crate::counters! {
    // Streamed blocks handed out again (`streamed_chunks::memory`).
    pub STREAMED_OBJECTS = "zeroed/set/streamed-objects";
    pub STREAMED_CONTENT = "zeroed/set/streamed-content-not-loaded-whole";
    pub STREAMED_TAILS = "zeroed/set/streamed-tails";
    // Buffers sized before a read fills them.
    pub STORE_READ = "zeroed/set/asset-store-read";
    pub CACHE_REBUILD = "zeroed/set/cache-rebuild";
    pub VARIANT_READ = "zeroed/set/pipeline-variant-read";
    pub ARCHIVE_READ = "zeroed/set/archive-piece-read";
    pub PREWARM_READ = "zeroed/set/texture-prewarm-read";
    // Buffers sized before a codec fills them.
    pub INFLATE_SCRATCH = "zeroed/set/inflate-scratch";
    pub INFLATE_PIECE = "zeroed/set/archive-piece-inflate";
    pub LZ4_OUT = "zeroed/set/lz4-output";
    pub GDEFLATE_OUT = "zeroed/set/gdeflate-output";
    pub GDEFLATE_RAW = "zeroed/set/gdeflate-unpacked";
    // Images whose gaps have to be zero.
    pub PREWARM_IMAGE = "zeroed/set/texture-prewarm-image";
    pub CONVERTED_IMAGE = "zeroed/set/texture-converted-image";
    pub CPU_IMAGE = "zeroed/set/cpu-written-texture";
    pub CANVAS = "zeroed/set/menu-canvas";

    pub PAGES_STREAMED = "zeroed/pages/streamed-fresh";
    pub PAGES_CPU_BUFFER = "zeroed/pages/cpu-buffer";
    pub PAGES_TABLES = "zeroed/pages/tables";

    pub HEAP_BUFFERS = "zeroed/heap/buffers";
    pub HEAP_WRITTEN = "zeroed/heap/written-by-the-card";
    pub HEAP_ACCELERATION = "zeroed/heap/acceleration";
    pub HEAP_CPU_VISIBLE = "zeroed/heap/cpu-visible";
    // Any other kind: none is expected.
    pub HEAP_OTHER = "zeroed/heap/other";
    pub HEAP_ARENA = "zeroed/heap/descriptor-arena";
    pub COMMITTED_ACCELERATION = "zeroed/heap/committed-acceleration";
    pub COMMITTED_WORDS = "zeroed/heap/committed-view-words";
    pub COMMITTED_READBACK = "zeroed/heap/committed-title-readback";
    pub COMMITTED_PLANES = "zeroed/heap/committed-video-planes";
    // For comparison: heaps made with the not-zeroed flag.
    pub HEAP_NOT_ZEROED = "zeroed/heap/none-not-zeroed";

    pub CLEAR_COLOR = "zeroed/gpu/title-clear-color";
    pub CLEAR_DEPTH = "zeroed/gpu/title-clear-depth";
    // Clears of rectangles: their bytes are not counted.
    pub CLEAR_COLOR_PART = "zeroed/gpu/title-clear-color-part";
    pub CLEAR_DEPTH_PART = "zeroed/gpu/title-clear-depth-part";
    // Title barriers that give a texture's content up: no size is known.
    pub TITLE_DISCARD = "zeroed/gpu/title-discard";
    pub OUR_DISCARD = "zeroed/gpu/our-first-use-discard";
    pub OUR_STALL_CLEAR = "zeroed/gpu/our-loading-frame-clear";
    // The black beside a picture that has not the window's shape.
    pub OUR_BARS = "zeroed/gpu/our-picture-bars";
}

/// A place chosen by the caller of the code that zeroes ([`zero_site!`]).
///
/// [`zero_site!`]: crate::zero_site
#[cfg(feature = "enabled")]
pub type Site = &'static crate::Counter;

/// A place chosen by the caller of the code that zeroes: nothing without
/// telemetry.
#[cfg(not(feature = "enabled"))]
#[derive(Clone, Copy)]
pub struct Site;

/// One zeroing of `bytes`, booked when this drops.
#[cfg(feature = "enabled")]
#[must_use = "measured until this drops"]
pub struct Zeroing {
    site: Site,
    bytes: u64,
    /// 0: too small to time.
    start: u64,
}

#[cfg(feature = "enabled")]
impl Zeroing {
    #[inline]
    pub fn start(site: Site, bytes: u64) -> Self {
        Self { site, bytes, start: if bytes >= TIMED_FROM { crate::clock::ticks() } else { 0 } }
    }
}

#[cfg(feature = "enabled")]
impl Drop for Zeroing {
    #[inline]
    fn drop(&mut self) {
        let ticks = if self.start == 0 { 0 } else { crate::clock::elapsed(self.start, crate::clock::ticks()) };
        self.site.add_all(self.bytes, ticks);
    }
}

/// `zero_site!(VARIANT_READ)`: the [`Site`] of that name.
#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! zero_site {
    ($site:ident) => {
        &$crate::zeroed::$site
    };
}

/// `zero_site!(VARIANT_READ)`: nothing without telemetry.
#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! zero_site {
    ($site:ident) => {
        $crate::zeroed::Site
    };
}

/// `zeroed!(VARIANT_READ, bytes, expr)` does `expr`, which zeroes `bytes`, and
/// books it under that name; `zeroed!(at site, bytes, expr)` under a [`Site`].
///
/// [`Site`]: crate::zeroed::Site
#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! zeroed {
    (at $site:expr, $bytes:expr, $e:expr) => {{
        let _enginehook_zeroing = $crate::zeroed::Zeroing::start($site, ($bytes) as u64);
        $e
    }};
    ($site:ident, $bytes:expr, $e:expr) => {
        $crate::zeroed!(at $crate::zero_site!($site), $bytes, $e)
    };
}

/// `zeroed!(VARIANT_READ, bytes, expr)` is `expr` without telemetry.
#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! zeroed {
    (at $site:expr, $bytes:expr, $e:expr) => {
        $e
    };
    ($site:ident, $bytes:expr, $e:expr) => {
        $e
    };
}

#[cfg(all(test, feature = "enabled"))]
mod tests {
    use super::*;
    use crate::Counter;

    static PLACE: Counter = Counter::new("test/zeroed");

    #[test]
    fn a_zeroing_books_its_bytes_and_times_only_a_large_one() {
        let small = crate::zeroed!(at &PLACE, TIMED_FROM - 1, vec![0u8; TIMED_FROM as usize - 1]);
        let t = PLACE.totals();
        assert_eq!((t.events, t.units, t.ticks), (1, small.len() as u64, 0));
        let large = crate::zeroed!(at &PLACE, 1 << 20, std::hint::black_box(vec![0u8; 1 << 20]));
        let t = PLACE.totals();
        assert_eq!((t.events, t.units), (2, (small.len() + large.len()) as u64));
        assert!(t.ticks > 0);
    }

    #[test]
    fn every_place_says_its_kind() {
        for c in COUNTERS {
            let kind = c.name().strip_prefix("zeroed/").and_then(|n| n.split_once('/')).map(|(kind, _)| kind);
            assert!(matches!(kind, Some("set" | "pages" | "heap" | "gpu")), "{}", c.name());
        }
    }
}

#[cfg(all(test, not(feature = "enabled")))]
mod off_tests {
    #[test]
    fn without_telemetry_only_the_expression_is_left() {
        let mut asked = false;
        let made = crate::zeroed!(
            VARIANT_READ,
            {
                asked = true;
                1
            },
            7
        );
        assert_eq!((made, asked), (7, false));
        assert_eq!(std::mem::size_of::<super::Site>(), 0);
        assert!(super::COUNTERS.is_empty());
    }
}
