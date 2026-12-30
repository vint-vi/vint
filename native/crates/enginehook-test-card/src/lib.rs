//! Tests only: which graphics device a test program gets.
//!
//! Tests, examples and benches run on the software adapter (WARP). The card
//! is the user's: a test program opens it only when the user allowed that one
//! test, by its name, in [`PERMISSION`].
//!
//! - [`warp`] is the device of a test; [`card`] the card's, for the few tests
//!   that WARP cannot run. Test code makes a device nowhere else
//!   (`tools/check_card.py`).
//! - [`card_test!`] is the one way to mark a test that needs the card.
//! - [`barrier`] stands in every program this crate is linked into, before
//!   `main`: whatever asks Direct3D 12 for a device on anything but the
//!   software adapter, our code or a library, ends the program by name.
//!
//! The crate is linked through the feature `test-card` of
//! `enginehook-contract`, turned on by dev-dependencies alone. `cargo build`
//! resolves none of them, so the product has no trace of it.
#![cfg(windows)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod barrier;
mod open;
mod permission;

pub use open::{Open, card, warp};
pub use permission::{PERMISSION, before_hardware, granted, require};

/// A test that needs the card, and why WARP cannot run it:
///
/// ```ignore
/// card_test! {
///     because "FSR 4 runs on RDNA 3 and later";
///     /// What it proves.
///     fn the_signed_sdk_creates_a_context() { .. }
/// }
/// ```
///
/// It is ignored by default. Run with `--ignored` it fails by name, "needs
/// the card", unless the user's permission names it.
#[macro_export]
macro_rules! card_test {
    (because $why:literal; $(#[$meta:meta])* fn $name:ident() $body:block) => {
        #[test]
        #[ignore = "needs the card"]
        $(#[$meta])*
        fn $name() {
            $crate::require(concat!(module_path!(), "::", stringify!($name)), $why);
            $body
        }
    };
}

#[cfg(test)]
mod tests;
