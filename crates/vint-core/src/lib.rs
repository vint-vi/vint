//! Configuration, output checks and common services for VINT crates and tools.
//!
//! * [`config`] locates title files, caches and persistent data.
//! * [`policy`] keeps game-derived output outside marked source trees.
//! * [`publish`] writes shared cache files whole.
//! * [`logging`] configures tracing and counts visible warnings and errors.
//! * [`i18n`] selects and formats translated UI messages.
//! * [`pad`] maps gamepad controls to fallback keyboard bindings.

pub mod config;
pub mod i18n;
pub mod logging;
pub mod pad;
pub mod policy;
pub mod publish;

pub use config::Config;
pub use policy::{PolicyError, ensure_outside_repo};
