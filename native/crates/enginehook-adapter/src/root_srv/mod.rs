//! Seam `bind/root-srv`: the producers of the list context's root SRV address
//! (`ctx+0xDA40`).
//!
//! Each site's load `mov rdx,[rec+0x18]` is rewritten to `[rec+0x38]`, the GPU
//! VA that the native buffer create stored; the engine's own size,
//! skip-compare and store then run unchanged. No hook code runs on the bind
//! path. The 13th producer passes a descriptor-arena node's GPU VA (the
//! engine's own arithmetic on the published arena base); its call goes through
//! a range check to the engine's setter.

pub mod decode;
#[cfg(windows)]
mod hooks;
#[cfg(windows)]
mod install;
#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
mod tests_install;

#[cfg(windows)]
pub use install::{audit, install, install_table};

use enginehook_contract::refusal::Refusal;

/// Seam name.
pub const SEAM: &str = "bind/root-srv";

enginehook_telemetry::counters! {
    pub SITES_PATCHED = "bind/root-srv/sites-patched";
    pub NODE_REQUESTS = "bind/root-srv/node-requests";
    pub NODE_APPLIED = "bind/root-srv/node-applied";
    pub NODE_REFUSED = "bind/root-srv/node-refused";
}

/// The site table does not parse.
pub const BAD_TABLE: Refusal = Refusal::new("root-srv-site-table");
/// The image is not the one the rows were measured on.
pub const BAD_IMAGE: Refusal = Refusal::new("root-srv-image-mismatch");
/// A row is malformed or the table lacks the contract's rows.
pub const BAD_ROW: Refusal = Refusal::new("root-srv-site-row");
/// The loaded bytes of a row differ from the table.
pub const BAD_BYTES: Refusal = Refusal::new("root-srv-site-bytes");
/// A byte writer failed.
pub const PATCH_FAILED: Refusal = Refusal::new("root-srv-patch-failed");
/// The load is not `mov r64,[rec+0x18]` into `rdx`.
pub const BAD_LOAD: Refusal = Refusal::new("root-srv-load-shape");
/// The node producer's address is not inside the registered arena buffer.
pub const NODE_OUTSIDE_ARENA: Refusal = Refusal::new("root-srv-node-outside-arena");
/// The node hook ran before the installer recorded the setter.
pub const NODE_CALLEE_MISSING: Refusal = Refusal::new("root-srv-node-callee-missing");
