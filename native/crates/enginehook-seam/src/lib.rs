//! The enginehook foundation: the mid-function emitter a seam is installed
//! with, the site table that names where, and the guarded reads a native seam
//! shares.
//!
//! This crate is the installer's bytes, not a seam implementation. A seam
//! either handles the request or stops by name ([`enginehook_contract::refusal::stop`]); there is
//! no declined/fallback outcome and no per-request switch. A required site
//! that is missing or whose bytes do not match is a named refusal.
//!
//! Nothing here allocates or locks on a call path by itself. Checks are
//! checked: no wrap-around, no silent truncation, no read past a
//! caller-declared bound.

#![deny(clippy::undocumented_unsafe_blocks)]

#[cfg(windows)]
mod arch;
pub mod invariant;
#[cfg(windows)]
mod held;
pub mod install;
#[cfg(windows)]
mod mitigation;
#[cfg(windows)]
mod near;
pub mod panic;
pub mod phase;
pub mod reentry;
#[cfg(windows)]
pub mod stack;
#[cfg(windows)]
pub mod title_tls;
#[cfg(windows)]
mod patch;
mod read;
pub mod sitetable;
#[cfg(windows)]
mod site;
#[cfg(all(test, windows))]
mod test_support;

#[cfg(windows)]
pub use mitigation::Mitigations;
#[cfg(windows)]
pub use patch::{
    DetourError, call_site, call_stub, detour, detour_export, jump_stub, near_data, patch, patch_data,
    place_code, place_code_at, replace,
};
pub use read::{ReadError, U32Table, call_target, read_u32_at, read_u32_le, read_u64_le};
#[cfg(windows)]
pub use site::{
    Expected, ExpectedError, HookSet, Injection, InstalledSite, SetError, SiteError, SiteFlags,
    SiteKind, SiteSpec, install_site,
};
