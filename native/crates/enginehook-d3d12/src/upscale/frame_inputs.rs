//! VINT, 2026-12-30. Snapshot FSR 4's depth and motion before the title
//! can repurpose them. Publication follows a successful SDK dispatch.

use std::sync::Arc;

use enginehook_core::point::QueueId;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

use super::temporal::{Compute, Dispatch, Use, image, input, pointer};
use crate::frame::FrameHost;
use crate::framegen::Inputs;

const DXIL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fsr_frame_inputs.dxil"));
const SLOTS: usize = 6;

struct Slot {
    recorded: Use,
    inputs: Arc<Inputs>,
}

impl Slot {
    fn idle(&mut self, frame: u64, promised: u64, completed: u64) -> bool {
        // Even after the producer's fence, presentation can still be reading
        // these images. The consumer releases its Arc after its own fence.
        self.recorded.complete(frame, promised, completed) && Arc::get_mut(&mut self.inputs).is_some()
    }
}

/// One pool per FSR 4 context. A slot owns one descriptor table and a pair
/// of textures. Allocate pairs on demand and never wait for a free slot.
#[derive(Default)]
pub struct Snapshots {
    compute: Option<Compute<4, SLOTS>>,
    slots: [Option<Slot>; SLOTS],
}

impl Snapshots {
    /// Record a snapshot into the open FSR 4 list. The same Arc names the
    /// exact textures and projection until the corresponding present retires.
    ///
    /// # Safety
    /// The adapter verified the native inputs. The title owns those resources
    /// through execution. The caller keeps the pool alive through the FSR
    /// context's retirement fence and passes the supplied textures unchanged
    /// into the returned Inputs. Consumers hold the Arc through GPU completion.
    pub unsafe fn capture(
        &mut self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList, host: &FrameHost,
        desc: &Dispatch, render: [u32; 2], package: impl FnOnce(ID3D12Resource, ID3D12Resource) -> Inputs,
    ) -> Result<Arc<Inputs>, String> {
        let raw = [1, 2].map(|i| pointer(desc, i));
        // SAFETY: the adapter verified both native pointers. Both inputs
        // must already be readable by compute on this list.
        let sources = unsafe { [input(desc, 1, &raw[0], render)?, input(desc, 2, &raw[1], render)?] };
        let frame = host.frames();
        let promised = host.engine().promised(QueueId::Direct);
        let completed = host.timeline().completed().map_err(|e| e.to_string())?;
        let table = self.slots.iter_mut()
            .position(|slot| slot.as_mut().is_none_or(|s| s.idle(frame, promised, completed)))
            .ok_or("all frame generation snapshots are in flight")?;
        let compute = match &mut self.compute {
            Some(compute) => compute,
            None => self.compute.insert(Compute::new(device, DXIL).map_err(|e| e.to_string())?),
        };
        let slot = &mut self.slots[table];
        let (depth, vectors) = match slot.as_ref().filter(|s| s.inputs.render == render) {
            Some(s) => (s.inputs.depth.clone(), s.inputs.vectors.clone()),
            None => {
                let create = |format| image(device, render, format).map_err(|e| e.to_string());
                (create(DXGI_FORMAT_R32_FLOAT)?, create(DXGI_FORMAT_R16G16_FLOAT)?)
            }
        };
        let inputs = Arc::new(package(depth, vectors));
        let outputs = [&inputs.depth, &inputs.vectors];
        compute.record(device, list, table, &sources, outputs, &render);
        *slot = Some(Slot { recorded: Use::Recording(frame), inputs: Arc::clone(&inputs) });
        Ok(inputs)
    }
}
