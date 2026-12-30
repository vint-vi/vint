//! Device slot `0x1E8` (`CreateSamplerX(desc, dst)`, `ID3D12Device` method
//! 61): the title's one sampler create.
//! Declared from `dispatch.rs`.
//!
//! `rcx = device`, `rdx = &D3D12XBOX_SAMPLER_DESC`, `r8 = dst` (the
//! non-visible sampler heap); `rax` is ignored. The desc is decoded once into
//! a desktop `D3D12_SAMPLER_DESC` and written with `CreateSampler`
//! ([`crate::descriptor::sampler`]); every value without a desktop equivalent
//! stops by its own name.

use super::super::{count_applied, count_refused, stop, this_ref};
use crate::descriptor::sampler::{self, ConsoleSamplerDesc};
use crate::object::This;

/// `CreateSamplerX(desc, dst)`.
pub(super) extern "system" fn create_sampler_x(this: This, desc: *const ConsoleSamplerDesc, dst: usize) {
    sampler_x_body(this, desc, dst);
}

/// [`create_sampler_x`]'s body in safe Rust.
pub(super) fn sampler_x_body(this: This, desc: *const ConsoleSamplerDesc, dst: usize) {
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    match sampler::create_sampler(device.device(), desc, dst) {
        Ok(()) => count_applied(),
        Err(shape) => {
            count_refused();
            stop(shape);
        }
    }
}

#[cfg(test)]
#[path = "tests_sampler_slot.rs"]
mod tests;
