//! The depth bias of the title's pipeline, told to the host list after its
//! bind (`pipeline/make/depth_bias`).
//!
//! Where the card sets the bias in the list, the title's pipelines of one
//! shape share one host pipeline that has no bias of its own, and each of the
//! title's objects keeps its three values. D3D12 puts the list's values back
//! to the pipeline's own at every `SetPipelineState`, so the values follow
//! every bind of such a pipeline, and a bind of another object on the host
//! pipeline the list already holds sends only them, when they differ from what
//! the list was told last. A pipeline without a bias costs one test of its
//! object here.
//!
//! The host interface is read once per native list ([`bias_list_of`]).

use super::*;
use crate::pipeline::PipelineObject;
use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList9;
use windows::core::Interface;

/// A host list of a card that sets the bias in the list has no
/// `ID3D12GraphicsCommandList9`: the runtime's own word against the device's.
const NO_INTERFACE: &str = "depth-bias-list-interface";

/// The interface of `native` that takes the three values; `None` where the
/// pipelines keep them, and for a list without it (a bind that needs it then
/// stops by name).
pub(super) fn bias_list_of(native: &ListHandle) -> Option<ID3D12GraphicsCommandList9> {
    if !crate::pipeline::make::depth_bias::in_list() {
        return None;
    }
    native.raw().cast().ok()
}

/// After a host pipeline of `object` was bound on the list, or found bound:
/// tells the list the object's depth bias unless it holds exactly that.
#[inline]
pub(super) fn after_bind(this: This, object: &PipelineObject) {
    if let Some(bias) = object.bias() {
        set(this, bias);
    }
}

fn set(this: This, bias: crate::pipeline::make::depth_bias::Bias) {
    let Some(list) = this_ref(this) else { return };
    let bound = list.carry.get();
    if bound.holds_bias(bias) {
        return;
    }
    let Some(native) = list.bias_list.as_ref() else {
        refuse_shape(this, console_slot::SET_PIPELINE_STATE, NO_INTERFACE);
        return;
    };
    enginehook_telemetry::count!(super::DEPTH_BIAS_SETS);
    // SAFETY: the open host list this console list records on.
    unsafe { native.RSSetDepthBias(bias.bias, bias.clamp, bias.slope) };
    bound.bias(bias);
}

#[cfg(test)]
mod tests;
