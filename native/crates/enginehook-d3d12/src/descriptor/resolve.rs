//! The console handle model: which native descriptor an engine CPU
//! descriptor address names.
//!
//! An engine address is either inside the placed range (index identity: the
//! identity heap's index `i`) or a native CPU handle of a plain heap slot
//! `0x70` created ([`super::heaps`]). Anything else is
//! `descriptor-address-unknown`. This is the backend's own handle model (the
//! heaps it created and their ranges), not a fact read from the payload.
//!
//! Device-free: [`classify`] and [`source`] take the plan and the ranges, so
//! the rules are tested without a device.

use super::heaps::HeapRange;
use super::identity::IdentityPlan;

/// An address in no heap this backend created.
pub const ADDRESS_UNKNOWN: &str = "descriptor-address-unknown";
/// A copy whose source is a shader-visible heap: D3D12 copies only from CPU
/// heaps, and the placed range's copy source is its staging heap.
pub const COPY_FROM_VISIBLE: &str = "descriptor-copy-from-visible";
/// A copy source or destination of another heap type than the call names.
pub const HEAP_TYPE_MISMATCH: &str = "descriptor-heap-type-mismatch";

/// D3D12 heap type of views.
pub const TYPE_VIEWS: u32 = 0;
/// D3D12 heap type of samplers.
pub const TYPE_SAMPLERS: u32 = 1;

/// What an engine address names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Identity heap index (CBV/SRV/UAV).
    Placed(u32),
    /// A native handle inside a plain heap.
    Native(HeapRange),
}

/// The plain heaps a classification searches: the live registry
/// ([`super::heaps::Registry`]) or, device-free, any list of ranges.
pub trait Ranges {
    /// The range holding `count` descriptors from `address`.
    fn holding(self, address: usize, count: u32) -> Option<HeapRange>;
}

impl<I: IntoIterator<Item = HeapRange>> Ranges for I {
    #[inline]
    fn holding(self, address: usize, count: u32) -> Option<HeapRange> {
        self.into_iter().find(|range| range.holds(address, count))
    }
}

/// Classifies `count` descriptors at `address`.
#[inline]
pub fn classify(
    plan: Option<&IdentityPlan>,
    ranges: impl Ranges,
    address: usize,
    count: u32,
) -> Result<Target, &'static str> {
    if let Some(plan) = plan {
        if let Some(index) = plan.index_of(address) {
            return if plan.fits(index, count) {
                Ok(Target::Placed(index))
            } else {
                Err(plan.refusal(index, count, ADDRESS_UNKNOWN))
            };
        }
    }
    ranges.holding(address, count).map(Target::Native).ok_or(ADDRESS_UNKNOWN)
}

/// Where a copy of heap type `heap_type` reads `address` from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The identity heap's staging heap at this index.
    Staging(u32),
    /// The native CPU handle itself.
    Native(usize),
}

/// The copy source rule.
#[inline]
pub fn source(target: Target, address: usize, heap_type: u32) -> Result<Source, &'static str> {
    match target {
        Target::Placed(index) if heap_type == TYPE_VIEWS => Ok(Source::Staging(index)),
        Target::Placed(_) => Err(HEAP_TYPE_MISMATCH),
        Target::Native(range) if range.heap_type != heap_type => Err(HEAP_TYPE_MISMATCH),
        Target::Native(range) if range.gpu_start.is_some() => Err(COPY_FROM_VISIBLE),
        Target::Native(_) => Ok(Source::Native(address)),
    }
}
