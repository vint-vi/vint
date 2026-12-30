//! Our implementation of the Xbox system API surface.
//!
//! A title imports from three kinds of DLLs, and each gets its own policy:
//!
//! | kind | examples | handled by |
//! |------|----------|------------|
//! | Windows API sets the console shares with PC | `api-ms-win-core-synch-*`, `ws2_32.dll` | host pass-through, overridden here where console behaviour differs (paths, memory) |
//! | console-only system APIs | `xgameruntime.dll`, `xmem.dll`, `d3d12_xs.dll` | implemented here, in [`modules`] |
//! | anything else | | an unimplemented-import stub from the loader |
//!
//! Resolution order for every import: an implementation in [`modules`],
//! then the host if [`HostPolicy`] allows that DLL, then `Missing`.

/// Asserts a struct's size and field offsets against the Xbox console ABI.
#[cfg(test)]
macro_rules! assert_layout {
    ($t:ty, $size:expr, { $($field:ident: $offset:expr),* $(,)? }) => {{
        assert_eq!(::core::mem::size_of::<$t>(), $size, "size of {}", stringify!($t));
        $(
            assert_eq!(
                ::core::mem::offset_of!($t, $field),
                $offset,
                "{}.{}",
                stringify!($t),
                stringify!($field)
            );
        )*
    }};
}

/// `VINT_DRIVE_BENCH=1`: the unattended teleport + noclip benchmark route (off by default).
pub mod benchfly;
pub mod firstperson;
#[cfg(feature = "bench")]
pub mod freecam;
mod host;
pub mod iconswap;
pub mod joinwake;
pub mod mapmouse;
pub mod modules;
pub mod mousehook;
pub mod rainrange;
mod registry;
pub mod runtime;
pub mod screenfx;
pub mod settings;
pub mod switch;

pub use host::HostPolicy;
pub use modules::xmem::{alias_pool_pages, reserve_low_bank};
pub use registry::{HleExport, HleModule, registry};
pub use vint_gpu::antilag;
pub use vint_gpu::frame::enginehook::before_input;
pub use vint_gpu::motion;
pub use vint_gpu::bvh;
pub use vint_gpu::cardmem;
pub use vint_gpu::cardzones;
pub use vint_gpu::console;
pub use vint_gpu::copyback;
pub use vint_gpu::descriptor::translate_as_host;
pub use vint_gpu::descriptor::view_slot_freed;
pub use vint_gpu::descriptor::view_slot_freeing;
pub use vint_gpu::framegen;
pub use vint_gpu::ffx;
pub use vint_gpu::fsr;
pub use vint_gpu::heapfeed;
pub use vint_gpu::mips;
pub use vint_gpu::pager;
pub use vint_gpu::pieces;
pub use vint_gpu::rootsize;
pub use vint_gpu::sharpen;
pub use vint_gpu::slotfree;
pub use vint_gpu::streamed;
pub use vint_gpu::tablefill;
#[cfg(feature = "diagnostics")]
pub use vint_gpu::tableslots;
pub use vint_gpu::texevents;
pub use vint_gpu::title_wc_heap;
pub use vint_gpu::wcdemand;
pub use vint_gpu::wcheap;
pub use vint_gpu::upscale;
pub use vint_gpu::{fence::wait_on_address, opt_fence_wait};
pub use vint_gpu::{set_cursor_wanted, set_on_close};

use vint_loader::{ImportResolver, Provenance, Resolution};
use vint_pe::ImportSymbol;

/// Resolves a title's imports against our runtime and the host.
#[derive(Debug, Default)]
pub struct HleResolver {
    pub host: HostPolicy,
}

impl HleResolver {
    pub fn new(host: HostPolicy) -> Self {
        HleResolver { host }
    }

    /// Where an import would come from, without binding anything.
    pub fn classify(&self, dll: &str, symbol: &ImportSymbol) -> Option<Provenance> {
        match self.resolve(dll, symbol) {
            Resolution::Found { provenance, .. } => Some(provenance),
            Resolution::Missing => None,
        }
    }
}

impl ImportResolver for HleResolver {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        // Ordinal imports look up `#n`.
        if let Some(address) = registry::lookup(dll, &symbol.to_string()) {
            return Resolution::Found {
                address,
                provenance: Provenance::Hle,
            };
        }
        match self.host.resolve(dll, symbol) {
            Some(address) => Resolution::Found {
                address,
                provenance: Provenance::Host,
            },
            None => Resolution::Missing,
        }
    }
}
