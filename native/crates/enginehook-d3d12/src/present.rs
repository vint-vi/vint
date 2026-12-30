// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
// VINT, 2026-12-30. Support the shared pacing clocks in the native renderer.
//! The present path: the swap chain, the images it rotates and the present
//! that shows one of them.
//!
//! A [`PresentPlan`] carries every field the DXGI swap-chain description takes:
//! size, format, sample description, buffer usage, image count, scaling, swap
//! effect, alpha mode and the extra swap-chain flags. The backend adds none of
//! its own: a plan that leaves a present-mode field out is incomplete, and the
//! backend does not substitute a default for it.
//!
//! [`SwapChain::create`] makes the chain on the window the caller owns, through
//! the direct queue the caller already holds. The caller owns the window and
//! its message pump; the backend neither creates a window nor pumps messages.
//! [`SwapChain::present`] shows what was written into the current back buffer
//! and [`SwapChain::resize`] changes the image size in place.
//!
//! The frame itself (the copy or the compose into the back buffer, its
//! submission and its fence value) is the present lane's ([`lane`]); this
//! file holds only the chain. The chain owns the creation flags it was made
//! with, including `ALLOW_TEARING`: a frame cannot claim a capability the
//! chain does not have.
//!
//! # The compose replaces the plane fan-out
//!
//! The console present shows an array of planes; [`compose`] is the native
//! replacement: the present lane ([`lane`]) copies a single plane into the
//! back buffer, and composes the title's two planes (game plane scaled to the
//! output, UI plane blended over it with premultiplied alpha) with one
//! full-screen draw, never a second full-screen copy beside it.
//!
//! The backend presents those images directly; it never reads them back and
//! never copies them into a second set of images.
//!
//! A present is a display operation, not a fence: nothing here waits for the
//! GPU for an ordinary flip. Smooth+ waits on its own completed image
//! before the display deadline. A present that cannot run is a named [`Error`], never a presented
//! frame. There is no device-lost retry and no fallback chain.

use windows::Win32::Foundation::{
    DXGI_STATUS_MODE_CHANGE_IN_PROGRESS, DXGI_STATUS_MODE_CHANGED, DXGI_STATUS_OCCLUDED, HWND,
};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12Resource, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_EFFECT,
    DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE, IDXGIOutput, IDXGISwapChain3,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE, DXGI_COLOR_SPACE_TYPE, DXGI_FORMAT, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use crate::device::DeviceOpen;
use crate::error::{hr, Error, Result, Step};
use crate::queue::DirectQueue;

pub mod compose;
pub mod swapchain;
pub mod frame_log;
pub mod lane;
pub mod late;
pub mod monitor;
pub mod pacer;
pub mod record;
#[cfg(feature = "diagnostics")]
pub mod probe;
pub mod sample;
pub mod screen;
#[cfg(feature = "telemetry")]
pub mod screen_watch;

/// How the swap chain decides when a presented image is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresentMode {
    /// Present as soon as the image is ready.
    Immediate,
    /// Present at the display's refresh, without tearing.
    Fifo,
    /// Present at the display's refresh, replacing an image that has not
    /// been shown yet (which may tear).
    FifoRelaxed,
    /// Present without waiting for the display (which may tear).
    Mailbox,
}

impl PresentMode {
    /// The mode's stable name, as a report prints it.
    pub const fn name(self) -> &'static str {
        match self {
            PresentMode::Immediate => "immediate",
            PresentMode::Fifo => "fifo",
            PresentMode::FifoRelaxed => "fifo-relaxed",
            PresentMode::Mailbox => "mailbox",
        }
    }
}

/// Whether the plan's swap effect is a flip model, which rotates at least two
/// images.
const fn is_flip(effect: DXGI_SWAP_EFFECT) -> bool {
    matches!(
        effect,
        DXGI_SWAP_EFFECT_FLIP_DISCARD | DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL
    )
}

/// What the caller wants presented: every field of the swap-chain description.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresentPlan {
    /// Image width in texels.
    pub width: u32,
    /// Image height in texels.
    pub height: u32,
    /// Image format.
    pub format: DXGI_FORMAT,
    /// Buffer usage: which operations the images serve (render target output,
    /// shader input, unordered access).
    pub buffer_usage: DXGI_USAGE,
    /// Sample count and quality of the images.
    pub sample: DXGI_SAMPLE_DESC,
    /// How many images the swap chain rotates. A plan states it: `0` is
    /// refused by [`PresentPlan::check`], never left for the host to choose.
    pub buffer_count: u32,
    /// How the presented image fits the window.
    pub scaling: DXGI_SCALING,
    /// How successive images replace each other.
    pub swap_effect: DXGI_SWAP_EFFECT,
    /// How the images' alpha is interpreted.
    pub alpha_mode: DXGI_ALPHA_MODE,
    /// Extra swap-chain flags (`DXGI_SWAP_CHAIN_FLAG` values).
    pub flags: u32,
    /// When presented images are shown.
    pub present_mode: PresentMode,
    /// The colour space the chain presents its images in.
    ///
    /// `IDXGISwapChain3::SetColorSpace1` takes this value at creation: the
    /// chain's colour space is the plan's, never DXGI's default. The title
    /// states no format and no destination colour: the format is the base
    /// plane's own decoded format (the compose samples it), and the colour is
    /// the host's policy for it -
    /// [`compose::host_colour`] answers the SDR policy for the
    /// eight-bit family, `present-host-colour-unconfigured` for a format the
    /// host has no policy for, refused before a chain exists. A chain that
    /// refuses the space itself is `present-colour-space-unported`. The
    /// present's per-plane colour code is not an input: a plane's colour is a
    /// source fact, not the destination's.
    pub color_space: DXGI_COLOR_SPACE_TYPE,
}

impl PresentPlan {
    /// Checks the plan's own consistency before the host is asked.
    ///
    /// A zero image count is [`Error::Unsupported`] named `present-buffer-count`:
    /// the plan must say how many images it rotates. A flip-model swap effect
    /// rotates at least two, so a flip plan with one image is refused as
    /// `present-flip-buffer-count`. An effect that is not a flip model is not
    /// described here and is refused as `present-swap-effect`. Nothing is
    /// filled in for a missing field.
    pub fn check(&self) -> Result<()> {
        if self.buffer_count == 0 {
            return Err(Error::Unsupported {
                step: Step::SwapChain,
                shape: "present-buffer-count",
            });
        }
        if !is_flip(self.swap_effect) {
            return Err(Error::Unsupported {
                step: Step::SwapChain,
                shape: "present-swap-effect",
            });
        }
        if self.buffer_count < 2 {
            return Err(Error::Unsupported {
                step: Step::SwapChain,
                shape: "present-flip-buffer-count",
            });
        }
        Ok(())
    }

    /// The plan with its images resized to `width` by `height`. No other field
    /// moves: a resize changes how large the images are, never how they are
    /// formatted, counted or shown.
    pub fn resized(&self, width: u32, height: u32) -> PresentPlan {
        PresentPlan {
            width,
            height,
            ..*self
        }
    }

    /// The swap-chain description this plan names, field for field.
    pub fn desc(&self) -> DXGI_SWAP_CHAIN_DESC1 {
        DXGI_SWAP_CHAIN_DESC1 {
            Width: self.width,
            Height: self.height,
            Format: self.format,
            Stereo: false.into(),
            SampleDesc: self.sample,
            BufferUsage: self.buffer_usage,
            BufferCount: self.buffer_count,
            Scaling: self.scaling,
            SwapEffect: self.swap_effect,
            AlphaMode: self.alpha_mode,
            Flags: self.flags,
        }
    }
}

/// A resource state, as the resource's own description names it.
///
/// The backend states the state in the plan instead of reading it from the
/// host object: a state the plan does not state is a missing field at the
/// seam, not something the backend infers.
pub type State = D3D12_RESOURCE_STATES;

/// The highest sync interval DXGI's `Present` accepts.
const MAX_SYNC_INTERVAL: u32 = 4;

/// A transition for every subresource of `resource`.
///
/// `resource` is borrowed for the length of the returned barrier, which is the
/// validity the `ManuallyDrop` entry relies on. The binding is built from the
/// raw pointer with no `AddRef` and is never dropped, so the barrier neither
/// takes nor releases a reference: one owner (the caller's) per resource, and
/// a barrier recorded per frame cannot hold a back buffer out of a resize.
/// Every call site records the barrier before the borrowed resource goes out
/// of scope, and the barrier owns nothing.
pub(crate) fn transition(
    resource: &'_ ID3D12Resource,
    before: State,
    after: State,
) -> D3D12_RESOURCE_BARRIER {
    // SAFETY: `resource` is live; `from_raw` here is a borrow whose `Release`
    // never runs because the value is `ManuallyDrop`.
    let held = std::mem::ManuallyDrop::new(Some(unsafe {
        ID3D12Resource::from_raw(resource.as_raw())
    }));
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: held,
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// A swap chain on the caller's window, rotating images the plan describes.
///
/// The chain remembers the creation flags it was made with. Whether a tearing
/// present is legal on this chain is that fact, read from the chain, never a
/// caller's claim on a frame.
pub struct SwapChain {
    chain: IDXGISwapChain3,
    /// The `DXGI_SWAP_CHAIN_FLAG` values the chain was created with.
    flags: u32,
}

impl SwapChain {
    /// Creates the chain on `hwnd`, on `queue`, as `plan` describes it.
    ///
    /// The plan is checked first: an incomplete one answers its named refusal
    /// and no chain is created. Every description field comes from the plan.
    /// The factory is the opened device's own, so the chain's images belong to
    /// the GPU `queue` runs on. The window and its message pump stay the
    /// caller's; the chain keeps its COM reference and releases it on drop.
    pub fn create(
        device: &DeviceOpen,
        queue: &DirectQueue,
        hwnd: HWND,
        plan: &PresentPlan,
    ) -> Result<Self> {
        plan.check()?;
        let desc = plan.desc();
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::Present);
        let chain1 = hr(Step::SwapChain, unsafe {
            device.factory().CreateSwapChainForHwnd(
                queue.raw(),
                hwnd,
                &desc,
                None,
                None::<&IDXGIOutput>,
            )
        })?;
        // Four bytes a pixel: every format the plan names has them.
        let bytes = u64::from(desc.Width) * u64::from(desc.Height) * u64::from(desc.BufferCount) * 4;
        crate::machine::memory::shared_ledger::made(crate::machine::memory::shared_ledger::Item::SwapChain, bytes);
        let chain: IDXGISwapChain3 = chain1.cast().map_err(|e| Error::Hr {
            step: Step::SwapChain,
            code: e.code(),
        })?;
        // The chain presents in the plan's colour space. A chain that refuses
        // it (an output that cannot present that space) is refused by name: the
        // present never runs in a colour space the plan did not state. The
        // host's own status is kept beside the name: the name says what the plan
        // could not have, the HRESULT says what DXGI answered.
        if let Err(error) = hr(Step::SwapChain, unsafe {
            chain.SetColorSpace1(plan.color_space)
        }) {
            if let Error::Hr { code, .. } = &error {
                tracing::warn!(
                    hresult = format!("{:#010x}", code.0),
                    color_space = plan.color_space.0,
                    "enginehook present: the chain refused its plan's colour space"
                );
            }
            return Err(Error::Unsupported {
                step: Step::SwapChain,
                shape: "present-colour-space-unported",
            });
        }
        Ok(SwapChain {
            chain,
            flags: plan.flags,
        })
    }

    /// The host swap-chain handle.
    pub fn raw(&self) -> &IDXGISwapChain3 {
        &self.chain
    }

    /// Whether the chain was created with `DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING`.
    pub fn tearing_allowed(&self) -> bool {
        DXGI_SWAP_CHAIN_FLAG(self.flags as i32)
            .contains(DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING)
    }

    /// The index of the image DXGI presents next.
    pub fn current_index(&self) -> u32 {
        unsafe { self.chain.GetCurrentBackBufferIndex() }
    }

    /// The image DXGI presents next, as a D3D12 resource.
    ///
    /// An index outside the chain's images is [`Error::Unsupported`] named
    /// `present-back-buffer`. The caller states the index when it holds an
    /// image from an earlier frame; a released image is the device's answer,
    /// not something the backend repairs.
    pub fn back_buffer_at(&self, index: u32) -> Result<ID3D12Resource> {
        // An index the chain has no image for is a plan fault, not a host
        // answer; it is named with the index instead of the host's code.
        hr(Step::SwapChain, unsafe { self.chain.GetBuffer(index) }).map_err(|_| {
            Error::Unsupported {
                step: Step::SwapChain,
                shape: "present-back-buffer",
            }
        })
    }

    /// Shows the image written since the last present.
    ///
    /// A display that is hidden answers [`PresentAnswer::Occluded`]: nothing
    /// was shown, the frame is not drawn again, and the caller keeps
    /// presenting until the display returns. An output whose mode changed, or
    /// is changing, answers [`PresentAnswer::ModeChanged`]: the image was not
    /// shown at the requested mode, and resizing is the caller's decision.
    /// Every other failing answer is a named [`Error`]. Nothing is retried.
    pub fn present(&self, sync_interval: u32, flags: DXGI_PRESENT) -> Result<PresentAnswer> {
        self.call(sync_interval, flags).make()
    }

    /// The call of [`SwapChain::present`], for whoever makes it at its place
    /// in the direct queue's order.
    pub fn call(&self, sync_interval: u32, flags: DXGI_PRESENT) -> PresentCall {
        PresentCall { chain: self.chain.clone(), sync_interval, flags, timing: None, generated: false }
    }

    /// Gives the chain images of `width` by `height` texels.
    ///
    /// The chain's image count, format and flags stay the plan's; only the
    /// size moves, and the plan's new size is checked before the host is
    /// asked. The chain itself is reused, never recreated: its images are
    /// resized in place and the caller's window handle is unchanged.
    ///
    /// The caller must have released every back buffer and hold no reference
    /// to one. A zero size is [`Error::Unsupported`] named `resize-size`.
    pub fn resize(&mut self, width: u32, height: u32, plan: &PresentPlan) -> Result<()> {
        plan.resized(width, height).check()?;
        // The description takes `0` as "the window's client size"; a resize
        // that does not state its size is refused instead of guessing.
        if width == 0 || height == 0 {
            return Err(Error::Unsupported {
                step: Step::Resize,
                shape: "resize-size",
            });
        }
        hr(Step::Resize, unsafe {
            self.chain.ResizeBuffers(
                plan.buffer_count,
                width,
                height,
                plan.format,
                DXGI_SWAP_CHAIN_FLAG(plan.flags as i32),
            )
        })
    }
}

/// One `Present` still to make.
pub struct PresentCall {
    chain: IDXGISwapChain3,
    sync_interval: u32,
    flags: DXGI_PRESENT,
    timing: Option<pacer::playback::Timing>,
    generated: bool,
}

// SAFETY: DXGI's present is free-threaded; the chain is used for nothing else
// until the call was made.
unsafe impl Send for PresentCall {}

impl PresentCall {
    /// Makes it; the answers are [`SwapChain::present`]'s.
    pub fn make(self) -> Result<PresentAnswer> {
        if self.sync_interval > MAX_SYNC_INTERVAL {
            return Err(Error::Unsupported {
                step: Step::Present,
                shape: "present-sync-interval",
            });
        }
        // The timeline has issued the copy and dropped its mutex. A held
        // item may reach here on a different thread. Keep the DXGI duration
        // separate from both the copy fence and the presentation deadline.
        if let Some(timing) = self.timing {
            timing.wait()?;
        }
        let called = std::time::Instant::now();
        let answer = enginehook_telemetry::timed!(lane::PRESENT_DXGI, enginehook_telemetry::doing::during(enginehook_telemetry::doing::Doing::Present, || unsafe { self.chain.Present(self.sync_interval, self.flags) }));
        if !self.generated {
            record::made(&self.chain, called.elapsed().as_micros() as u64);
        } else if answer.0 == 0 {
            crate::framegen::shown();
        }
        // Three success codes mean something other than "the image was
        // shown", and they are matched before the generic success arm so no
        // one of them can read as a drawn frame.
        if answer == DXGI_STATUS_OCCLUDED {
            // The display is hidden: nothing was shown.
            return Ok(PresentAnswer::Occluded);
        }
        if answer == DXGI_STATUS_MODE_CHANGED || answer == DXGI_STATUS_MODE_CHANGE_IN_PROGRESS {
            // The output mode moved or is moving: the image was not shown at
            // the mode the chain was made for.
            return Ok(PresentAnswer::ModeChanged);
        }
        if answer.is_ok() {
            return Ok(PresentAnswer::Presented);
        }
        Err(Error::Hr {
            step: Step::Present,
            code: answer,
        })
    }
}

/// What [`SwapChain::present`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresentAnswer {
    /// The image was shown.
    Presented,
    /// The display is hidden; the image was not shown. Not a failure: the
    /// caller presents again when the display returns.
    Occluded,
    /// The output mode changed or is changing; the image was not shown at the
    /// requested mode. Not a failure: resizing or presenting again is the
    /// caller's decision.
    ModeChanged,
}

impl PresentAnswer {
    /// The answer's stable name, as a report prints it.
    pub const fn name(self) -> &'static str {
        match self {
            PresentAnswer::Presented => "presented",
            PresentAnswer::Occluded => "occluded",
            PresentAnswer::ModeChanged => "mode-changed",
        }
    }
}

#[cfg(test)]
mod tests {
    //! Device-free: the barrier's borrow of its resource.

    use super::*;
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT};
    /// `AddRef` and `Release` calls the barrier's stand-in saw, counted apart.
    static ADDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static RELEASES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// A stand-in object whose `AddRef` and `Release` are counted separately, so
    /// a reference the barrier took without returning (a clone) and one it
    /// returned without taking (a spurious Release) are both visible. The
    /// crate's own stand-in clamps `Release` at zero and would hide the latter.
    fn counted_object() -> &'static crate::object::Object {
        static TABLE: std::sync::OnceLock<&'static crate::object::Table<3>> =
            std::sync::OnceLock::new();
        extern "system" fn query(
            _: crate::object::This,
            _: *const crate::object::Iid,
            _: *mut crate::object::This,
        ) -> i32 {
            crate::object::S_FALSE
        }
        extern "system" fn add(_: crate::object::This) -> u32 {
            ADDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            1
        }
        extern "system" fn release(_: crate::object::This) -> u32 {
            RELEASES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            0
        }
        let table = TABLE.get_or_init(|| {
            Box::leak(Box::new(crate::object::Table([
                query as *const (),
                add as *const (),
                release as *const (),
            ])))
        });
        Box::leak(Box::new(crate::object::Object::new(*table)))
    }

    #[test]
    fn a_transition_borrows_without_adding_or_releasing_a_reference() {
        let object = counted_object();
        let raw = object as *const crate::object::Object as *mut core::ffi::c_void;
        // A handle that owns nothing: building it and the barrier must not
        // Release, so the count stays at zero.
        let borrowed = std::mem::ManuallyDrop::new(unsafe { ID3D12Resource::from_raw(raw) });
        let barrier = transition(
            &borrowed,
            D3D12_RESOURCE_STATE_PRESENT,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        drop(barrier);
        assert_eq!(
            ADDS.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "the barrier took no reference (a clone would leak one here)"
        );
        assert_eq!(
            RELEASES.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "and returned none (it never took one)"
        );
    }
}
