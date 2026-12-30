//! The card while the title runs: its clocks and voltage, its tuning, and what
//! Windows says of its windows onto system memory.

pub(crate) mod card_clocks;
pub use card_clocks::driver_frame_limits;
pub(crate) mod card_tuning;
pub mod card_windows;
