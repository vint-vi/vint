//! AMD FSR frame generation: the second of [`crate::dlssfg`]'s two
//! generators, through AMD's runtime ([`crate::ffx`]), which runs the newest
//! version the card has (FSR 4's frame generation on the cards that have
//! it, else FSR 3.1's frame interpolation). It generates one frame to each
//! of the title's.
//!
//! Smooth FSR 2x can have the SDK dispatch generation during Present and
//! pace the two flips. Other paths generate directly into VINT's texture
//! with NO_SWAP_CHAIN and use VINT's scheduler. Both run the same prepare
//! on the graphics queue before generation.
//!
//! A frame of the title's is given to it by three calls, in the order FSR 4
//! requires (`frame-interpolation-ml.md`, "Call order"). All three use the
//! graphics queue at the title's present. The configuration precedes
//! the preparation, with the
//! frame's depth, motion vectors, jitter and camera, as the title gives
//! them to its own FidelityFX upscaler; and the generation, with the
//! title's picture in and the frame before it out. The three name one
//! frame number, one more than the last frame's: any other step, or a
//! reset, starts the generation anew.
//!
//! The context is not thread-safe (`frame-interpolation-api.md`, "Thread
//! safety"): it is made, used and destroyed under [`crate::dlssfg`]'s lock
//! of its presenting side.

pub(crate) mod swapchain;

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;

use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT};
use windows::core::Interface;

use crate::ffx::{self, Header, OK, Resource};

/// `FfxApiCreateContextFramegenerationFlags`.
const MOTION_VECTORS_AT_OUTPUT: u32 = 1 << 1;
const MOTION_VECTORS_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;
const HIGH_DYNAMIC_RANGE: u32 = 1 << 5;

/// `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`.
const NO_SWAP_CHAIN: u32 = 1 << 3;

/// `FFX_FRAMEGENERATION_VERSION`: the headers these descriptions are from
/// (4.0.2).
const HEADERS_VERSION: u32 = (4 << 22) | 2;

/// `FfxApiBackbufferTransferFunction`.
const TRANSFER_SRGB: u32 = 0;
const TRANSFER_PQ: u32 = 1;
const TRANSFER_SCRGB: u32 = 2;

/// `ffxCreateContextDescFrameGeneration`.
#[repr(C)]
struct CreateDesc {
    header: Header,
    flags: u32,
    display: [u32; 2],
    max_render: [u32; 2],
    format: u32,
}

/// `ffxCreateContextDescFrameGenerationVersion`.
#[repr(C)]
struct CreateVersion {
    header: Header,
    version: u32,
}

/// `ffxOverrideVersion`.
#[repr(C)]
struct OverrideVersion {
    header: Header,
    id: u64,
}

/// Generation and upscaling have independent provider series (4.0 vs 4.1).
/// This is part of the feature key. It is sampled once per present so a
/// menu edit cannot change the provider between matching and creation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Preference {
    Auto,
    Fsr31,
    Fsr4,
}

impl Preference {
    pub(crate) fn from_line(line: u32) -> Self {
        match line {
            2 => Self::Fsr31,
            3 => Self::Fsr4,
            _ => Self::Auto,
        }
    }

    fn request(self) -> Option<String> {
        match self {
            Self::Fsr31 => Some("3.1".into()),
            Self::Fsr4 => Some("4".into()),
            Self::Auto => std::env::var("VINT_FSR_FG_VERSION")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default")),
        }
    }
}

/// AMD returns providers newest first. Match complete version components,
/// so "4" accepts 4.0.2 but never a 3.x provider with patch number 4.
fn matches_provider(name: &str, request: &str) -> bool {
    name == request
        || name
            .strip_prefix(request)
            .is_some_and(|s| s.starts_with('.'))
}

fn pinned_version(preference: Preference) -> Option<u64> {
    let request = preference.request()?;
    let offered = ffx::versions(ffx::CREATE_FRAMEGENERATION);
    let found = offered
        .iter()
        .find(|(_, name)| matches_provider(name, &request));
    if let Some((id, name)) = found {
        tracing::info!(%request, provider = %name, "FSR frame generation: selected provider");
        Some(*id)
    } else {
        tracing::warn!(%request, ?offered, "FSR frame generation: requested version unavailable, using AMD selection");
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_gen_provider_family_is_independent_of_upscaling() {
        assert_eq!(Preference::from_line(2).request().as_deref(), Some("3.1"));
        assert_eq!(Preference::from_line(3).request().as_deref(), Some("4"));
        for line in [0, 1, 4, u32::MAX] {
            assert_eq!(Preference::from_line(line), Preference::Auto);
        }
        for ask in ["4", "4.0", "4.0.2"] {
            assert!(matches_provider("4.0.2", ask));
        }
        assert!(matches_provider("3.1.6", "3.1"));
        assert!(!matches_provider("4.0.2", "4.1"));
        assert!(!matches_provider("3.1.4", "4"));
        assert!(!matches_provider("3.10.1", "3.1"));
    }
}

/// `ffxConfigureDescFrameGeneration`.
#[repr(C)]
struct Configure {
    header: Header,
    swap_chain: *mut c_void,
    present_callback: *const c_void,
    present_callback_context: *mut c_void,
    generation_callback: *const c_void,
    generation_callback_context: *mut c_void,
    enabled: bool,
    allow_async: bool,
    hudless: Resource,
    flags: u32,
    only_generated: bool,
    rect: [i32; 4],
    frame: u64,
}

impl Configure {
    fn disabled(chain: &IDXGISwapChain3) -> Self {
        Self {
            header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain: chain.as_raw(),
            present_callback: std::ptr::null(),
            present_callback_context: std::ptr::null_mut(),
            generation_callback: std::ptr::null(),
            generation_callback_context: std::ptr::null_mut(),
            enabled: false,
            allow_async: false,
            hudless: Resource::NONE,
            flags: 0,
            only_generated: false,
            rect: [0; 4],
            frame: 0,
        }
    }
}

/// `ffxDispatchDescFrameGenerationPrepareV2`.
#[repr(C)]
struct Prepare {
    header: Header,
    frame: u64,
    flags: u32,
    list: *mut c_void,
    render: [u32; 2],
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    frame_ms: f32,
    reset: bool,
    near: f32,
    far: f32,
    fov: f32,
    meters: f32,
    depth: Resource,
    vectors: Resource,
    position: [f32; 3],
    up: [f32; 3],
    right: [f32; 3],
    forward: [f32; 3],
}

/// `ffxDispatchDescFrameGeneration`.
#[repr(C)]
struct Generate {
    header: Header,
    list: *mut c_void,
    picture: Resource,
    outputs: [Resource; 4],
    count: u32,
    reset: bool,
    transfer: u32,
    luminance: [f32; 2],
    rect: [i32; 4],
    frame: u64,
}

/// `FfxApiEffectMemoryUsage` and `ffxQueryDescFrameGenerationGetGPUMemoryUsage`.
#[repr(C)]
#[derive(Default)]
struct MemoryUsage {
    total: u64,
    aliasable: u64,
}

#[repr(C)]
struct MemoryQuery {
    header: Header,
    usage: *mut MemoryUsage,
}

// The headers' layouts on x64.
const _: () = {
    assert!(std::mem::size_of::<Resource>() == 48);
    assert!(std::mem::size_of::<CreateDesc>() == 40);
    assert!(std::mem::size_of::<Configure>() == 144);
    assert!(std::mem::size_of::<Prepare>() == 232);
    assert!(std::mem::size_of::<Generate>() == 312);
};

/// The context's creation flags for these inputs and pictures; a context
/// is made again when they change.
pub(crate) fn flags(
    depth_inverted: bool,
    vectors_jittered: bool,
    vectors_at_output: bool,
    picture: DXGI_FORMAT,
    hdr10: bool,
) -> u32 {
    let mut flags = 0;
    for (on, flag) in [
        (depth_inverted, DEPTH_INVERTED),
        (vectors_jittered, MOTION_VECTORS_JITTERED),
        (vectors_at_output, MOTION_VECTORS_AT_OUTPUT),
        (hdr(picture) || hdr10, HIGH_DYNAMIC_RANGE),
    ] {
        if on {
            flags |= flag;
        }
    }
    flags
}

/// A half-float picture is linear scRGB. An R10 HDR10 picture is PQ, which
/// the caller says with `hdr10` (`crate::hdr::Out::Pq`).
fn hdr(picture: DXGI_FORMAT) -> bool {
    picture == DXGI_FORMAT_R16G16B16A16_FLOAT
}

/// A frame generation context of the runtime's.
pub(crate) struct Context {
    handle: ffx::Context,
    armed: Mutex<Option<(IDXGISwapChain3, Arc<swapchain::Callback>)>>,
    /// The number of the next frame given to it.
    next: AtomicU64,
    /// The version the runtime runs for it, as it names it.
    pub(crate) provider: String,
    /// The card memory it took, in bytes (0: not said).
    pub(crate) memory: u64,
}

// SAFETY: the runtime's handle, used under [`crate::dlssfg`]'s lock.
unsafe impl Send for Context {}
// SAFETY: as above.
unsafe impl Sync for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        let Some(api) = ffx::api() else { return };
        self.pause();
        // SAFETY: a context the runtime made.
        let result = unsafe { (api.destroy)(&mut self.handle, std::ptr::null()) };
        if result != OK {
            tracing::warn!(
                result,
                "FSR frame generation: the context could not be destroyed"
            );
        }
    }
}

/// The destination is either VINT's texture or the SDK's output during Present.
#[derive(Clone, Copy)]
pub(crate) enum Output<'a> {
    Manual(&'a ID3D12Resource),
    Proxy(&'a swapchain::Proxy),
}

/// What one generation is given.
pub(crate) struct Frame<'a> {
    /// The swap chain the pictures are shown on.
    pub swap_chain: &'a IDXGISwapChain3,
    /// Our copies of the frame's depth and motion vectors, in the state of
    /// a shader's read outside the pixel stage.
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    /// The title's picture, in the same state; and the generated one's
    /// texture, in the state of unordered access. Each is left as it was.
    pub picture: &'a ID3D12Resource,
    pub output: Output<'a>,
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
    pub render: [u32; 2],
    /// As the title gives them to its upscaler: jitter in render pixels,
    /// the motion vectors' scale to pixels, the two plane distances in its
    /// order and the vertical field of view in radians.
    pub jitter: [f32; 2],
    pub vectors_scale: [f32; 2],
    pub planes: [f32; 2],
    pub fov: f32,
    pub frame_ms: f32,
    pub reset: bool,
    /// The camera in the world: its position and its unit axes.
    pub position: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
    pub forward: [f32; 3],
    /// The colour without the interface (`crate::hudless`), read by the
    /// configuration; none: the input stays empty.
    pub hudless: Option<&'a ID3D12Resource>,
    /// The pictures are PQ on Rec.2020 (an HDR10 back buffer).
    pub hdr10: bool,
}

impl Context {
    /// A context for pictures of `size` and `format`, from inputs of
    /// `render` at most, with creation `flags` ([`flags`]).
    pub(crate) fn make(
        size: [u32; 2],
        format: DXGI_FORMAT,
        render: [u32; 2],
        flags: u32,
        preference: Preference,
    ) -> Result<Context, String> {
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        // One creation, with the chain made anew for it: the version of the headers, the
        // pinned version if any (`VINT_FSR_FG_VERSION`), the backend.
        let create = |pin: Option<u64>| -> Result<(u32, ffx::Context), String> {
            let mut backend = ffx::backend().ok_or("no host device")?;
            let mut over = OverrideVersion {
                header: Header {
                    kind: ffx::OVERRIDE_VERSION,
                    next: &mut backend.header,
                },
                id: pin.unwrap_or(0),
            };
            let after: *mut Header = if pin.is_some() {
                &mut over.header
            } else {
                &mut backend.header
            };
            let mut version = CreateVersion {
                header: Header {
                    kind: ffx::CREATE_FRAMEGENERATION_VERSION,
                    next: after,
                },
                version: HEADERS_VERSION,
            };
            let mut desc = CreateDesc {
                header: Header {
                    kind: ffx::CREATE_FRAMEGENERATION,
                    next: &mut version.header,
                },
                flags,
                display: size,
                max_render: render,
                format: ffx::surface_format(format),
            };
            let mut handle: ffx::Context = std::ptr::null_mut();
            // SAFETY: a chain of descriptions that live until the call returns;
            // no allocation callbacks.
            let result = unsafe { (api.create)(&mut handle, &mut desc.header, std::ptr::null()) };
            Ok((result, handle))
        };
        let pinned = pinned_version(preference);
        let (mut result, mut handle) = create(pinned)?;
        if pinned.is_some() && (result != OK || handle.is_null()) {
            // The pin refused: the runtime's own pick, as without the switch.
            tracing::warn!(
                result,
                ?preference,
                "FSR frame generation: requested version refused, retrying with AMD selection"
            );
            (result, handle) = create(None)?;
        }
        if result != OK || handle.is_null() {
            return Err(format!(
                "the context could not be made (FidelityFX {result})"
            ));
        }
        let provider = ffx::provider(&mut handle).unwrap_or_else(|| "?".to_owned());
        let mut usage = MemoryUsage::default();
        let mut query = MemoryQuery {
            header: Header::new(ffx::QUERY_FRAMEGENERATION_GPU_MEMORY_USAGE),
            usage: &mut usage,
        };
        // SAFETY: a context the runtime made; it writes the usage.
        let memory = if unsafe { (api.query)(&mut handle, &mut query.header) } == OK {
            usage.total
        } else {
            0
        };
        Ok(Context {
            handle,
            armed: Mutex::new(None),
            next: AtomicU64::new(0),
            provider,
            memory,
        })
    }

    /// Stop callbacks before native presentation, a reset or replacing
    /// any resource the proxy may still use. Only the active context may
    /// disable the swap chain. Retired contexts have already let go.
    pub(crate) fn pause(&self) {
        let mut armed = self.armed.lock().unwrap_or_else(|e| e.into_inner());
        let Some((chain, callback)) = armed.take() else {
            return;
        };
        callback.clear();
        crate::antilag::proxy_frame(&chain, false);
        let Some(api) = ffx::api() else { return };
        let mut handle = self.handle;
        let desc = Configure::disabled(&chain);
        // SAFETY: the chain and the callback both outlive this call.
        let result = unsafe { (api.configure)(&mut handle, &desc.header) };
        if result != OK {
            tracing::error!(result, "FSR swap chain: could not disable frame generation");
        }
    }

    pub(crate) fn dispatched(&self, accepted: bool) -> bool {
        self.armed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|(_, callback)| callback.take(accepted))
    }

    /// Configure and prepare, then generate now or in the proxy's Present.
    pub(crate) fn generate(
        &self,
        list: &ID3D12GraphicsCommandList,
        f: &Frame,
    ) -> Result<(), String> {
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        let frame = self.next.fetch_add(1, Relaxed);
        let rect = [0, 0, f.size[0] as i32, f.size[1] as i32];
        let mut handle = self.handle;
        let mut configure = Configure::disabled(f.swap_chain);
        configure.frame = frame;
        configure.rect = rect;
        configure.enabled = true;
        configure.hudless = f.hudless.map_or(Resource::NONE, |t| {
            ffx::resource(t, ffx::STATE_COMPUTE_READ)
        });
        if let Output::Proxy(proxy) = f.output {
            configure.generation_callback = swapchain::dispatch as *const c_void;
            configure.generation_callback_context = Arc::as_ptr(&proxy.callback).cast_mut().cast();
        } else {
            configure.flags = NO_SWAP_CHAIN;
        }
        // SAFETY: a context the runtime made and a description that lives
        // until the call returns.
        let result = unsafe { (api.configure)(&mut handle, &configure.header) };
        if result != OK {
            return Err(format!("configuring returned FidelityFX {result}"));
        }
        if let Output::Proxy(proxy) = f.output {
            self.armed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_with(|| (f.swap_chain.clone(), proxy.callback.clone()));
            crate::antilag::proxy_frame(f.swap_chain, true);
            proxy.callback.arm(self.handle);
        }
        let prepare = Prepare {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE_V2),
            frame,
            flags: configure.flags,
            list: list.as_raw(),
            render: f.render,
            jitter: f.jitter,
            vectors_scale: f.vectors_scale.map(|v| if v == 0.0 { 1.0 } else { v }),
            frame_ms: f.frame_ms,
            reset: f.reset,
            near: f.planes[0],
            far: f.planes[1],
            fov: f.fov,
            // As AMD's sample: the runtime's own unit.
            meters: 0.0,
            depth: ffx::resource(f.depth, ffx::STATE_COMPUTE_READ),
            vectors: ffx::resource(f.vectors, ffx::STATE_COMPUTE_READ),
            position: f.position,
            up: f.up,
            right: f.right,
            forward: f.forward,
        };
        // SAFETY: as above; an open list of ours and live textures.
        let result = unsafe { (api.dispatch)(&mut handle, &prepare.header) };
        if result != OK {
            return Err(format!("the preparation returned FidelityFX {result}"));
        }
        let Output::Manual(output) = f.output else {
            return Ok(());
        };
        let mut outputs = [Resource::NONE; 4];
        outputs[0] = ffx::resource(output, ffx::STATE_UNORDERED_ACCESS);
        // scRGB's 1.0 is 80 nits; PQ is encoded against the display's peak.
        let (transfer, luminance) = if f.hdr10 {
            // PQ's encoding spans 0 to 10,000 nits; the display's own peak is
            // handled by the panel, not by this transfer range.
            (TRANSFER_PQ, [0.0, 10_000.0])
        } else if hdr(f.format) {
            (TRANSFER_SCRGB, [0.0, 80.0])
        } else {
            (TRANSFER_SRGB, [0.0, 0.0])
        };
        let generate = Generate {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION),
            list: list.as_raw(),
            picture: ffx::resource(f.picture, ffx::STATE_COMPUTE_READ),
            outputs,
            count: 1,
            reset: f.reset,
            transfer,
            luminance,
            rect,
            frame,
        };
        // SAFETY: as above.
        let result = unsafe { (api.dispatch)(&mut handle, &generate.header) };
        if result != OK {
            return Err(format!("the generation returned FidelityFX {result}"));
        }
        Ok(())
    }
}
