//! The pads of the PC: finding them, reading them, writing to them (motors,
//! light), their battery and the finger on a touchpad. One module per family
//! of pad. Nothing here knows the title, its input interface or its states.

// Text to the console goes through the privacy filter.
#[allow(unused_imports)]
#[macro_use(println, eprintln)]
extern crate enginehook_contract;

pub mod battery;
mod can;
#[cfg(windows)]
mod desk;
#[cfg(any(windows, test))]
mod generic;
#[cfg(windows)]
pub mod haptics;
#[cfg(windows)]
mod wireless;
pub mod motors;
pub mod orders;
#[cfg(any(windows, test))]
mod playstation;
mod reading;
#[cfg(windows)]
mod scan;
pub mod settings;
#[cfg(any(windows, test))]
mod slots;
#[cfg(windows)]
mod stadia;
pub mod trigger;
#[cfg(windows)]
mod xinput;

pub use can::Can;
#[cfg(windows)]
pub use desk::{DeskFamily, DeskPad, DeskPads, buttons as desk_buttons};
#[cfg(windows)]
pub use playstation::present as playstation_present;
#[cfg(any(windows, test))]
pub use playstation::touch;
pub use reading::*;
#[cfg(windows)]
pub use slots::{Pads, monitor, stop_motors};
#[cfg(windows)]
pub use xinput::now as xinput_now;

/// `unwrap_or_else` for a lock of the pads: a panic while it was held
/// leaves plain values that are still usable; the first such lock is logged.
#[cfg_attr(not(windows), allow(dead_code))]
fn kept<G>(error: std::sync::PoisonError<G>) -> G {
    use std::sync::atomic::{AtomicBool, Ordering};
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!("a lock of the pads was poisoned by a panic; its last values are kept");
    }
    error.into_inner()
}
