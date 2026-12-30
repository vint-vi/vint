//! Seams `create/dstorage-factory` and `content/dstorage-read`: everything the
//! title reads through DirectStorage.
//!
//! - [`title`]: the title's own DirectStorage objects and the hooks;
//! - [`textures`]: streamed textures, from the store to video memory;
//! - [`texture_store`]: the converted textures on disk;
//! - [`piece_store`]: the other converted pieces on disk, geometry first;
//! - [`retention`]: content the title let go of, kept for its next ask;
//! - [`paths`]: the title's drives.

mod paths;
pub mod piece_store;
pub(crate) mod retention;
pub mod texture_store;
pub mod textures;
pub mod title;

use enginehook_contract::refusal::{Field, Refusal, Value, stop_with};
use enginehook_telemetry::count;

pub use paths::{PathResolver, set_path_resolver, title_root};
pub use title::{audit, install, install_table};

/// Seam of the factory call.
pub const SEAM_FACTORY: &str = "create/dstorage-factory";
/// Seam of the read calls.
pub const SEAM_READ: &str = "content/dstorage-read";

enginehook_telemetry::counters! {
    pub REFUSED = "dstorage/refused";
}

/// Counts and stops: the request is refused, the product stops by name,
/// with `fields` and the title frames above the call (the log alone names
/// the shape and the caller). Cold: the failure path only.
#[cold]
#[inline(never)]
#[track_caller]
pub(super) fn refuse_with(seam: &'static str, refusal: Refusal, fields: &[Field<'_>]) -> ! {
    count!(REFUSED);
    let frames = enginehook_seam::stack::title_chain_here(10);
    let mut all = Vec::with_capacity(fields.len() + 1);
    all.extend_from_slice(fields);
    all.push(("title_frames", Value::Show(&frames)));
    stop_with(seam, refusal, &all)
}
