// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
//! The finished picture on the card. The worker writes it into a buffer in
//! CPU-written video memory (the GPU-upload heap the product requires), the
//! present draws one quad that reads it, pixel for pixel: no copy, barrier
//! or descriptor on the title's queue.
//!
//! Two buffers, or a third while a chain image still names an old one. The
//! present thread takes no lock: it names the buffer a back buffer's list
//! reads in `named` and only then trusts that it is still the shown one.
//! A back buffer's entry changes only when its last list completed (the
//! caller's proof), so a buffer nobody names and that is not shown is free.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_ONE, D3D12_HEAP_TYPE_GPU_UPLOAD, ID3D12Device, ID3D12GraphicsCommandList, ID3D12PipelineState,
    ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::super::{MAX_IMAGES, mapped_buffer, pipeline, root_signature};
use super::canvas::Canvas;
use crate::error::Result;

/// The panel's stages (`shaders/overlay_panel.hlsl`), compiled by the build.
static VERTEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/overlay_panel_vertex.dxil"));
static PIXEL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/overlay_panel_pixel.dxil"));
static PIXEL_HDR10: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/overlay_panel_hdr10.dxil"));

const SLOTS: usize = 3;
const NONE: u32 = u32::MAX;

/// What the present thread reads of a buffer; written while nobody names it.
struct Slot {
    address: AtomicU64,
    /// The picture's width and height, and its place in the output.
    size: AtomicU32,
    at: AtomicU32,
    /// Whose it is, to the one who shows it.
    tag: AtomicU32,
}

/// One kind of picture as the present thread sees it.
pub struct Front {
    slots: [Slot; SLOTS],
    /// The slot to draw.
    shown: AtomicU32,
    /// The slot the last list of each back buffer reads.
    named: [AtomicU32; MAX_IMAGES as usize],
}

/// Made by the first worker before its first picture is shown.
static DRAWER: OnceLock<Drawer> = OnceLock::new();

struct Drawer {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    /// Both shaders target the same R10 chain if HDR was requested.
    pq: Option<ID3D12PipelineState>,
    format: DXGI_FORMAT,
}

impl Front {
    pub const fn new() -> Front {
        Front {
            slots: [const { Slot { address: AtomicU64::new(0), size: AtomicU32::new(0), at: AtomicU32::new(0), tag: AtomicU32::new(0) } };
                SLOTS],
            shown: AtomicU32::new(NONE),
            named: [const { AtomicU32::new(NONE) }; MAX_IMAGES as usize],
        }
    }

    /// The shown picture as a list of back buffer `image` will read it, whose
    /// last list completed. Two atomic loads and one exchange.
    pub fn take(&self, image: u32) -> Option<usize> {
        let named = &self.named[image as usize];
        let mut shown = self.shown.load(Ordering::SeqCst);
        loop {
            named.swap(shown, Ordering::SeqCst);
            let again = self.shown.load(Ordering::SeqCst);
            if again == shown {
                return (shown != NONE).then_some(shown as usize);
            }
            shown = again;
        }
    }

    /// The number a picture ([`Front::take`]) was shown with.
    pub fn tag(&self, slot: usize) -> u32 {
        self.slots[slot].tag.load(Ordering::Relaxed)
    }

    // VINT, 2026-12-30. The current image pins this slot through submission.
    pub(crate) fn bounds(&self, slot: usize) -> (u32, u32) {
        let held = &self.slots[slot];
        (held.at.load(Ordering::Relaxed), held.size.load(Ordering::Relaxed))
    }

    /// Draws picture `slot` ([`Front::take`]) into the bound render target.
    pub(crate) fn draw(&self, list: &ID3D12GraphicsCommandList, slot: usize, inv: [f32; 2], bg: crate::overlay::blur::View, motion: [f32; 2]) {
        let Some(drawer) = DRAWER.get() else { return };
        let slot = &self.slots[slot];
        let load = |v: &AtomicU32| v.load(Ordering::Relaxed);
        let pq = drawer.pq.as_ref().filter(|_| crate::overlay::output_pq());
        let white = pq.and_then(|_| crate::overlay::hdr10_white(drawer.format)).unwrap_or_default();
        let constants = [inv[0].to_bits(), inv[1].to_bits(), load(&slot.at), load(&slot.size), white.to_bits(), bg.pitch, bg.format, bg.size, motion[0].to_bits(), motion[1].to_bits()];
        // SAFETY: a recording list with its target, viewport and topology set;
        // the buffer behind the address stays while the back buffer names it.
        unsafe {
            list.SetGraphicsRootSignature(&drawer.root);
            list.SetPipelineState(pq.unwrap_or(&drawer.pso));
            list.SetGraphicsRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
            let background = if bg.pitch == 0 { slot.address.load(Ordering::Relaxed) } else { bg.address };
            list.SetGraphicsRootShaderResourceView(1, background);
            list.SetGraphicsRootShaderResourceView(2, slot.address.load(Ordering::Relaxed));
            list.DrawInstanced(4, 1, 0, 0);
        }
    }

    /// Shows no picture; the one shown stays whole for the lists that read it.
    pub fn hide(&self) {
        self.shown.store(NONE, Ordering::SeqCst);
    }
}

struct Buffer {
    resource: ID3D12Resource,
    mapped: *mut u32,
    pixels: usize,
    #[cfg(feature = "diagnostics")]
    _named: crate::measure::va_check::NamedRange,
}

/// The worker's side: the buffers.
pub struct Shelf {
    front: &'static Front,
    device: ID3D12Device,
    buffers: [Option<Buffer>; SLOTS],
}

impl Shelf {
    /// The buffers behind `front`; the first one makes the pipeline for
    /// back buffers of `format`.
    pub fn open(front: &'static Front, device: &ID3D12Device, format: DXGI_FORMAT) -> Result<Shelf> {
        if DRAWER.get().is_none() {
            let root = root_signature(device)?;
            let pso = pipeline(device, &root, VERTEX, PIXEL, format, D3D12_BLEND_ONE)?;
            let pq = crate::overlay::hdr10_white(format)
                .map(|_| pipeline(device, &root, VERTEX, PIXEL_HDR10, format, D3D12_BLEND_ONE))
                .transpose()?;
            let _ = DRAWER.set(Drawer { root, pso, pq, format });
        }
        Ok(Shelf { front, device: device.clone(), buffers: [const { None }; SLOTS] })
    }

    /// Writes `picture`, to be drawn at `at`, and shows it under `tag`. `false` when
    /// every buffer is still read by a list: the next picture will do.
    pub fn show(&mut self, picture: &Canvas, at: (u32, u32), tag: u32) -> Result<bool> {
        let front = self.front;
        let shown = front.shown.load(Ordering::SeqCst);
        let free = |slot: &usize| {
            *slot as u32 != shown && front.named.iter().all(|named| named.load(Ordering::SeqCst) != *slot as u32)
        };
        let Some(slot) = (0..SLOTS).find(free) else { return Ok(false) };
        let pixels = picture.pixels.len();
        if self.buffers[slot].as_ref().is_none_or(|b| b.pixels < pixels) {
            // The old one first: no list reads it.
            self.buffers[slot] = None;
            let (resource, mapped) = mapped_buffer(&self.device, D3D12_HEAP_TYPE_GPU_UPLOAD, pixels as u64 * 4)?;
            self.buffers[slot] = Some(Buffer {
                #[cfg(feature = "diagnostics")]
                _named: crate::measure::va_check::named(&resource, "overlay-panel"),
                resource,
                mapped: mapped.cast(),
                pixels,
            });
        }
        let Some(buffer) = &self.buffers[slot] else { return Ok(false) };
        // SAFETY: a mapped buffer of at least `pixels` words nobody reads.
        unsafe { std::ptr::copy_nonoverlapping(picture.pixels.as_ptr(), buffer.mapped, pixels) };
        // SAFETY: a live buffer.
        front.slots[slot].address.store(unsafe { buffer.resource.GetGPUVirtualAddress() }, Ordering::Relaxed);
        front.slots[slot].tag.store(tag, Ordering::Relaxed);
        front.slots[slot].size.store(picture.width as u32 | (picture.height as u32) << 16, Ordering::Relaxed);
        front.slots[slot].at.store(at.0 | at.1 << 16, Ordering::Relaxed);
        // The mapped memory is write-combined: out before the list runs.
        fence(Ordering::SeqCst);
        front.shown.store(slot as u32, Ordering::SeqCst);
        Ok(true)
    }
}
