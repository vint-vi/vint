//! The portable console-texture vocabulary: the swizzle tag, the dimension,
//! the one engine description, the console layout (mip chain, tail pack)
//! and the one-time linear walk.
//!
//! This is the native half of the texture contract. The adapter reads the
//! engine description and the compact descriptor once and fills [`Descriptor`];
//! the core carries the decoded facts on the direct plan; the backend builds
//! the [`Layout`] from the descriptor and walks it. Nothing here reads title
//! memory, a GPU object or a host API, and nothing infers a shape from a byte
//! count: an unknown swizzle tag, an out-of-range description or an
//! unaddressable console walk is a named refusal.
//!
//! The walk (micro-tile order, thick 3D blocks, the large-mip tail pack)
//! is the measured console addressing, ported from the
//! earlier texture model so the contract owns the exact bytes a console
//! image holds. It is the same walk, not a re-derivation: a change here is a
//! change to the portable contract and must keep its tests.

mod swizzle;
pub use swizzle::*;
mod format;
pub use format::*;
mod family;
pub use family::*;
mod pattern;
use pattern::*;
mod layout;
pub use layout::*;
mod address;
mod walk;
pub use walk::*;
mod detile;
pub use detile::*;
mod split;
pub use split::*;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod family_tests;
#[cfg(test)]
mod detile_tests;
#[cfg(test)]
mod split_tests;

