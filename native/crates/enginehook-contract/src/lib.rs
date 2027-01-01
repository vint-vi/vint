//! The platform-free half of the enginehook foundation: the plan vocabulary
//! the adapter decodes the engine into, the named refusal, the console texture
//! layout and the descriptor-view plan.
//!
//! The plan types touch nothing of the host, the title image or a GPU
//! backend, and the crate has no Windows crate behind it. The base services
//! every crate shares live here too and do reach the host: the stop writer
//! ([`sink`]), the watchdog thread ([`watchdog`]), the privacy filter's file
//! write ([`privacy`]), the screen sample ([`screen`]) and the keep-awake
//! call ([`awake`]).

#![deny(clippy::undocumented_unsafe_blocks)]

pub mod accel;
pub mod awake;
pub mod boot_step;
pub mod category;
pub mod descriptor;
pub mod display;
pub mod durable;
pub mod hdr;
pub mod late;
pub mod log;
mod log_gate;
pub mod menu_hold;
pub mod monitor;
pub mod open_failures;
pub mod pending;
pub mod picture;
pub mod plan;
pub mod privacy;
pub mod progress;
pub mod proof;
pub mod refusal;
pub mod sampler;
pub mod screen;
pub mod sink;
pub mod stack_copy;
pub mod texture;
pub mod watchdog;

/// Test programs only (feature `test-card`): the device of a test, and the
/// barrier that keeps the program off the graphics card.
#[cfg(all(windows, feature = "test-card"))]
pub use enginehook_test_card as test_card;
