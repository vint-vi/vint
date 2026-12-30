//! VINT, 2026-12-30. Optional motion-compensated FSR hints.
//! The SDK and this pass share a direct list. We never write the title's
//! resources or descriptors. The context's retirement fence covers our PSO,
//! descriptors and images, including when a later dispatch disables the pass.

use std::ffi::c_void;

use enginehook_core::point::QueueId;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
use windows::core::Interface;

use super::ffx::{DISPATCH_RESOURCES_AT, RESOURCE_SIZE};
use super::temporal::{COMPUTE_READ, Compute, Dispatch, Use, image, input, pointer};
use crate::frame::FrameHost;

#[cfg(test)]
#[path = "masks_tests.rs"]
mod tests;

const DXIL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fsr_masks.dxil"));
const TABLE: usize = 7; // colour, depth, motion, previous, reactive, composition, next
const TABLES: usize = 16;

#[derive(Clone, Copy)]
pub struct Sample {
    pub render: [u32; 2],
    pub jitter: [f32; 2],
    pub vector_scale: [f32; 2],
    pub pre_exposure: f32,
    pub reset: bool,
}

fn constants(last: Option<(u64, Sample)>, frame: u64, now: Sample) -> [u32; 8] {
    let [w, h] = now.render;
    let mut words = [w, h, 0, 1f32.to_bits(), 0, 0, now.vector_scale[0].to_bits(), now.vector_scale[1].to_bits()];
    if let Some((before, previous)) = last {
        let ratio = now.pre_exposure / previous.pre_exposure;
        if !now.reset && before.checked_add(1) == Some(frame) && previous.render == now.render
            && previous.pre_exposure > 0.0 && (0.5..=2.0).contains(&ratio)
        {
            words[2] = 1;
            words[3] = ratio.to_bits();
            words[4] = (previous.jitter[0] - now.jitter[0]).to_bits();
            words[5] = (previous.jitter[1] - now.jitter[1]).to_bits();
        }
    }
    words
}

fn missing(requested: [bool; 2], desc: &Dispatch) -> [bool; 2] {
    std::array::from_fn(|i| requested[i] && pointer(desc, 4 + i).is_null())
}

/// FfxApiResource on x64. FFX formats and resource flags are distinct from
/// DXGI and D3D12. Initialise even the trailing alignment bytes.
fn bind(desc: &mut Dispatch, slot: usize, resource: *mut c_void, [w, h]: [u32; 2]) {
    const TEXTURE_2D: u32 = 2;
    const R8_UNORM: u32 = 25;
    const UAV: u32 = 1 << 1;
    const _: () = assert!(RESOURCE_SIZE == 48);
    let at = DISPATCH_RESOURCES_AT + slot * RESOURCE_SIZE;
    desc[at..at + 8].copy_from_slice(&(resource as usize).to_le_bytes());
    for (chunk, value) in desc[at + 8..at + RESOURCE_SIZE].chunks_exact_mut(4)
        .zip([TEXTURE_2D, R8_UNORM, w, h, 1, 1, 0, UAV, COMPUTE_READ, 0])
    {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
}

struct Images {
    size: [u32; 2],
    masks: [ID3D12Resource; 2],
    history: [ID3D12Resource; 2],
}

impl Images {
    fn new(device: &ID3D12Device, size: [u32; 2]) -> windows::core::Result<Self> {
        let mask = || image(device, size, DXGI_FORMAT_R8_UNORM);
        let snapshot = || image(device, size, DXGI_FORMAT_R16G16B16A16_FLOAT);
        Ok(Self { size, masks: [mask()?, mask()?], history: [snapshot()?, snapshot()?] })
    }
}

struct Pass {
    compute: Compute<TABLE, TABLES>,
    tables: [Option<Use>; TABLES],
    images: Images,
    retired: Vec<(Use, Images)>,
    previous: usize,
    last: Option<(u64, Sample)>,
}

// SAFETY: D3D12 device children are free-threaded. The SDK context's mutex
// serialises recording and retirement. We do not store command lists.
unsafe impl Send for Pass {}

impl Pass {
    fn new(device: &ID3D12Device, size: [u32; 2]) -> windows::core::Result<Self> {
        Ok(Self {
            compute: Compute::new(device, DXIL)?, tables: [None; TABLES], images: Images::new(device, size)?,
            retired: Vec::new(), previous: 0, last: None,
        })
    }

    fn table(&mut self, host: &FrameHost, frame: u64) -> Result<usize, String> {
        let promised = host.engine().promised(QueueId::Direct);
        let completed = host.timeline().completed().map_err(|e| e.to_string())?;
        self.retired.retain_mut(|(used, _)| !used.complete(frame, promised, completed));
        for table in &mut self.tables {
            if table.as_mut().is_some_and(|used| used.complete(frame, promised, completed)) {
                *table = None;
            }
        }
        let index = self.tables.iter().position(Option::is_none).ok_or("descriptor tables still in flight")?;
        self.tables[index] = Some(Use::Recording(frame));
        Ok(index)
    }

    fn record(
        &mut self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList, table: usize,
        inputs: [(&ID3D12Resource, DXGI_FORMAT); 3], args: [u32; 8],
    ) {
        let history = &self.images.history;
        let [colour, depth, vectors] = inputs;
        let inputs = [colour, depth, vectors, (&history[self.previous], DXGI_FORMAT_R16G16B16A16_FLOAT)];
        let outputs = [&self.images.masks[0], &self.images.masks[1], &history[1 - self.previous]];
        self.compute.record(device, list, table, &inputs, outputs, &args);
        self.previous = 1 - self.previous;
    }
}

/// Owned by one live or retired FSR context.
pub struct Masks {
    requested: [bool; 2],
    pass: Option<Pass>,
    disabled: bool,
}

impl Masks {
    pub fn new(requested: [bool; 2]) -> Self {
        Self { requested, pass: None, disabled: false }
    }

    /// Supply only missing mask slots. All fallible work precedes recording.
    ///
    /// # Safety
    /// The three input slots are booked native textures for this device, live
    /// through execution. The direct list is open for foreign recording. The
    /// caller keeps this context alive to the SDK's retirement fence.
    pub unsafe fn apply(
        &mut self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList, host: &FrameHost,
        desc: &mut Dispatch, sample: Sample,
    ) -> [bool; 2] {
        let slots = missing(self.requested, desc);
        if self.disabled || !slots.contains(&true) {
            if let Some(pass) = &mut self.pass {
                pass.last = None;
            }
            return [false; 2];
        }
        // SAFETY: the adapter verified the three input pointers before this call.
        if let Err(reason) = unsafe { self.generate(device, list, host, desc, sample) } {
            tracing::warn!(%reason, "upscale: FSR mask generation disabled for this context, retaining title inputs");
            self.disabled = true;
            return [false; 2];
        }
        let pass = self.pass.as_ref().expect("recorded mask pass");
        for (i, enabled) in slots.into_iter().enumerate() {
            if enabled {
                bind(desc, 4 + i, pass.images.masks[i].as_raw(), sample.render);
            }
        }
        slots
    }

    unsafe fn generate(
        &mut self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList, host: &FrameHost,
        desc: &Dispatch, sample: Sample,
    ) -> Result<(), String> {
        let raw = [0, 1, 2].map(|i| pointer(desc, i));
        // SAFETY: native pointers checked by the adapter, borrowed during this call.
        let inputs = unsafe {
            [
                input(desc, 0, &raw[0], sample.render)?,
                input(desc, 1, &raw[1], sample.render)?,
                input(desc, 2, &raw[2], sample.render)?,
            ]
        };
        let frame = host.frames();
        let pass = match &mut self.pass {
            Some(pass) => pass,
            None => self.pass.insert(Pass::new(device, sample.render).map_err(|e| e.to_string())?),
        };
        let table = pass.table(host, frame)?;
        if pass.images.size != sample.render {
            if pass.retired.len() >= 2 {
                return Err("previous render sizes still in flight".into());
            }
            let images = Images::new(device, sample.render).map_err(|e| e.to_string())?;
            pass.retired.push((Use::Recording(frame), std::mem::replace(&mut pass.images, images)));
            pass.last = None;
        }
        let args = constants(pass.last, frame, sample);
        pass.record(device, list, table, inputs, args);
        pass.last = Some((frame, sample));
        Ok(())
    }
}
