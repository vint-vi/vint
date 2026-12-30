// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
//! Extra display flip on the same direct queue. Reuse the title frame's
//! open list for a primer or a skipped pair. On an actual extra flip
//! submit that list first and acquire a new back buffer for the original.

use super::*;
use crate::framegen::{self, Output};
use crate::present::pacer;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE as SAMPLE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS as WRITE,
};

pub(super) enum Next {
    Original,
    Advance,
    Lost(HRESULT),
}

impl PresentLane {
    pub(super) fn open_image(&self, state: &mut LaneState, completed: u64) -> Result<usize> {
        let index = state.chain.chain().current_index() as usize;
        let (Some(_), Some(pair)) = (state.images.get(index), state.pairs.get_mut(index)) else {
            return Err(refuse("present-back-buffer"));
        };
        if completed < pair.last {
            enginehook_telemetry::count!(PRESENT_ALLOCATOR_WAITS);
            wait_copied(&*self.timeline, &pair.allocator, pair.last, STALL_MS)?;
        }
        pair.inputs = None;
        reset(pair)?;
        Ok(index)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn generate(
        &self,
        state: &mut LaneState,
        token: u64,
        index: usize,
        base: LanePlane<'_>,
        base_desc: &D3D12_RESOURCE_DESC,
        overlay: Option<&(LanePlane<'_>, D3D12_RESOURCE_DESC)>,
        output: (u32, u32),
        completed: u64,
        submit: &mut dyn FnMut(&ID3D12CommandList) -> Result<u64>,
    ) -> Result<Next> {
        let (epoch, inputs) = framegen::take(token, completed);
        // An input reference proves use of the same SDK context.
        for pair in &mut state.pairs {
            if pair.last <= completed {
                pair.inputs = None;
            }
        }
        if !pacer::can_generate() {
            state.generator.skip("outside active gameplay");
            return Ok(Next::Original);
        }
        let Some(inputs) = inputs else {
            state.generator.skip("no unique submitted FSR input for this frame token");
            return Ok(Next::Original);
        };
        let retired = state.pairs.iter().all(|pair| pair.inputs.is_none());
        let pair = &mut state.pairs[index];
        let result = state.generator.record(
            &state.device, state.chain.chain().raw(), &pair.list,
            base.resource, base_desc, base.extent, self.colour, token, epoch, &inputs, retired,
        );
        let generated = match result {
            Output::Skip => return Ok(Next::Original),
            Output::Discard => {
                // The provider refused a dispatch, possibly after recording
                // commands. None of them may reach the GPU.
                // SAFETY: open list not submitted, allocator already idle.
                hr(Step::CommandListClose, unsafe { pair.list.Close() })?;
                reset(pair)?;
                return Ok(Next::Original);
            }
            Output::Prime => {
                pair.inputs = Some(inputs);
                // SAFETY: the original's copy/draw will bind fresh state.
                unsafe { pair.list.ClearState(None) };
                return Ok(Next::Original);
            }
            Output::Picture(generated) => generated,
        };
        let frame_ms = inputs.frame_ms;
        pair.inputs = Some(inputs);
        // The title takes one DXGI credit per title frame. Take exactly
        // one more for a second flip. Never block indefinitely waiting for
        // a credit that another title thread may already have taken.
        if !self.timeline.ready_for_extra_present() || !state.chain.wait_frame(4)? {
            enginehook_telemetry::once! {
                tracing::info!("FSR generation: direct submission held or no extra latency slot, keeping original");
            }
            framegen::inactive();
            // SAFETY: preserve the SDK commands and reset only bindings.
            unsafe { pair.list.ClearState(None) };
            return Ok(Next::Original);
        }
        let image = &state.images[index];
        // SAFETY: private output is restored to UAV by the provider.
        let desc = unsafe {
            pair.list.ResourceBarrier(&[transition(generated, WRITE, SAMPLE)]);
            generated.GetDesc()
        };
        // Composite the unmodified UI after interpolation. Neither the
        // title UI nor VINT panels enter the generator's temporal history.
        let composed = state.composer.record(
            &pair.list, index as u32, image, output, state.picture,
            ComposePlane { resource: generated, desc: &desc },
            overlay.map(|(plane, desc)| ComposePlane { resource: plane.resource, desc }),
        ).and_then(|()| crate::overlay::record_generated(&pair.list, index as u32, image, output));
        if let Err(error) = composed {
            // SAFETY: a recording list, never submitted on error.
            let _ = unsafe { pair.list.Close() };
            return Err(error);
        }
        // SAFETY: last sample recorded above, no outstanding reader after
        // this barrier on the same queue. Close before handing it over.
        unsafe {
            pair.list.ResourceBarrier(&[transition(generated, SAMPLE, WRITE)]);
            hr(Step::CommandListClose, pair.list.Close())?;
        }
        pair.last = submit(<&ID3D12CommandList>::from(&pair.list))?;
        let (interval, tearing) = present_args((self.sync)(), self.tearing);
        let mut call = state.chain.call(interval, tearing)?;
        call.generated = true;
        call.timing = state.playback.pair(&self.timeline, &pair.allocator, pair.last, frame_ms);
        let before = framegen::generated_count();
        if let Presented::DeviceLost(code) = answered(self.timeline.present(call), "present-generated")? {
            return Ok(Next::Lost(code));
        }
        if let Some(code) = self.settled()? {
            return Ok(Next::Lost(code));
        }
        if framegen::generated_count() == before {
            state.generator.skip("generated picture occluded or display changed");
            state.playback = Default::default();
        } else {
            enginehook_telemetry::once! {
                tracing::info!("FSR generation: first generated picture presented");
            }
        }
        Ok(Next::Advance)
    }
}
