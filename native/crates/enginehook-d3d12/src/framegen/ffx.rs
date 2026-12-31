// VINT, 2026-12-30. Manual FSR 2x from crates/vint-gpu/src/fsrfg.rs.
//! The EngineHook lane owns presentation. Generate exactly one intermediate
//! image on its direct list. UI and OSD are composed after interpolation.
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::{Common::DXGI_FORMAT, IDXGISwapChain3};
use windows::core::Interface;

use crate::fidelityfx::{self as sdk, Header, OK, Resource};
use super::provider;

const CREATE: u64 = 0x0002_0001;
const CONFIGURE: u64 = 0x0002_0002;
const DISPATCH: u64 = 0x0002_0003;
const PREPARE_V2: u64 = 0x0002_000C;
const CREATE_VERSION: u64 = 0x0002_000E;

/// `FfxApiCreateContextFramegenerationFlags`.
const MOTION_VECTORS_AT_OUTPUT: u32 = 1 << 1;
const MOTION_VECTORS_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;

/// `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`.
const NO_SWAP_CHAIN: u32 = 1 << 3;

/// `FFX_FRAMEGENERATION_VERSION`: the headers these descriptions are from
/// (4.0.2).
const HEADERS_VERSION: u32 = (4 << 22) | 2;

/// `FfxApiBackbufferTransferFunction`.
const TRANSFER_SRGB: u32 = 0;
const TRANSFER_PQ: u32 = 1;
const HIGH_DYNAMIC_RANGE: u32 = 1 << 5;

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
            header: Header::new(CONFIGURE),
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

const _: () = {
    assert!(std::mem::size_of::<Resource>() == 48);
    assert!(std::mem::size_of::<CreateDesc>() == 40);
    assert!(std::mem::size_of::<Configure>() == 144);
    assert!(std::mem::size_of::<Prepare>() == 232);
    assert!(std::mem::size_of::<Generate>() == 312);
};

/// The context's creation flags for these inputs and pictures; a context
/// is made again when they change.
pub(super) fn flags(
    depth_inverted: bool,
    vectors_jittered: bool,
    vectors_at_output: bool,
    hdr10: bool,
) -> u32 {
    let mut flags = 0;
    for (on, flag) in [
        (hdr10, HIGH_DYNAMIC_RANGE),
        (depth_inverted, DEPTH_INVERTED),
        (vectors_jittered, MOTION_VECTORS_JITTERED),
        (vectors_at_output, MOTION_VECTORS_AT_OUTPUT),
    ] {
        if on {
            flags |= flag;
        }
    }
    flags
}

/// What one generation is given.
pub(super) struct Frame<'a> {
    /// The swap chain the pictures are shown on.
    pub swap_chain: &'a IDXGISwapChain3,
    /// Our copies of the frame's depth and motion vectors, in the state of
    /// a shader's read outside the pixel stage.
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    /// The title's picture, in the same state; and the generated one's
    /// texture, in the state of unordered access. Each is left as it was.
    pub picture: &'a ID3D12Resource,
    pub output: &'a ID3D12Resource,
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
    pub hdr10: bool,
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
}

pub(super) struct Context {
    api: &'static sdk::Api,
    handle: sdk::Context,
    pub(super) provider: String,
    next: u64,
    size: [u32; 2],
    format: DXGI_FORMAT,
    render: [u32; 2],
}

// SAFETY: only the lane owner accesses this SDK object. Dispatch requires
// exclusive access. The lane retains it until its command lists retire.
unsafe impl Send for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: unique live context with the default allocator, no proxy callbacks.
        let rc = unsafe { (self.api.destroy)(&mut self.handle, null()) };
        if rc != OK {
            tracing::warn!(rc, "FSR generation context destruction failed");
        }
    }
}

fn encoding(hdr10: bool) -> (u32, [f32; 2]) {
    if hdr10 {
        (TRANSFER_PQ, [0.0, 10_000.0])
    } else {
        (TRANSFER_SRGB, [0.0, 0.0])
    }
}

impl Context {
    pub(super) fn make(
        device: &ID3D12Device,
        size: [u32; 2],
        format: DXGI_FORMAT,
        render: [u32; 2],
        flags: u32,
    ) -> Result<Self, String> {
        let pin = std::env::var("VINT_FSR_FG_VERSION").ok();
        Self::make_requested(device, size, format, render, flags, pin.as_deref())
    }

    fn make_requested(
        device: &ID3D12Device,
        size: [u32; 2],
        format: DXGI_FORMAT,
        render: [u32; 2],
        flags: u32,
        request: Option<&str>,
    ) -> Result<Self, String> {
        if size.contains(&0) || render.contains(&0) || sdk::surface_format(format) == 0 {
            return Err("unsupported generation texture".into());
        }
        let api = sdk::generation()?;
        let versions = sdk::versions(api, device, CREATE);
        let mut last_error = None;
        for (id, name) in provider::candidates(&versions, request) {
            match Self::create(api, device, size, format, render, flags, id, name) {
                Ok(context) => {
                    tracing::info!(id, provider = %context.provider, ?size, ?render, "FSR frame generation context created");
                    return Ok(context);
                }
                Err(reason) => {
                    tracing::warn!(id, provider = name, %reason, "FSR generation provider refused");
                    last_error = Some(reason);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| {
            format!("FSR generation unavailable for {request:?}, offered {versions:?}")
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn create(
        api: &'static sdk::Api,
        device: &ID3D12Device,
        size: [u32; 2],
        format: DXGI_FORMAT,
        render: [u32; 2],
        flags: u32,
        id: u64,
        name: &str,
    ) -> Result<Self, String> {
        let mut backend = sdk::BackendDx12 {
            header: Header::new(crate::upscale::ffx::BACKEND_DX12),
            device: device.as_raw(),
        };
        let mut pin = sdk::OverrideVersion {
            header: Header {
                kind: sdk::OVERRIDE_VERSION,
                next: &mut backend.header,
            },
            version_id: id,
        };
        let mut version = CreateVersion {
            header: Header {
                kind: CREATE_VERSION,
                next: &mut pin.header,
            },
            version: HEADERS_VERSION,
        };
        let mut desc = CreateDesc {
            header: Header {
                kind: CREATE,
                next: &mut version.header,
            },
            flags,
            display: size,
            max_render: render,
            format: sdk::surface_format(format),
        };
        let mut handle = null_mut();
        // SAFETY: the device and all linked descriptions live through this call.
        let rc = unsafe { (api.create)(&mut handle, &mut desc.header, null()) };
        if rc != OK || handle.is_null() {
            return Err(format!("FSR generation context creation returned {rc}"));
        }
        let mut context = Self {
            api,
            handle,
            provider: name.to_owned(),
            next: 0,
            size,
            format,
            render,
        };
        // Some signed effects leave this generic query blank. The pinned
        // enumeration is authoritative then, but never accept a contrary ID.
        let mut actual = sdk::ProviderVersion {
            header: Header::new(sdk::QUERY_GET_PROVIDER_VERSION),
            id: 0,
            name: null(),
        };
        // SAFETY: a newly created context, queried under exclusive ownership.
        if unsafe { (api.query)(&mut context.handle, &mut actual.header) } == OK {
            if actual.id != 0 && actual.id != id {
                return Err(format!("expected provider {id:#x}, got {:#x}", actual.id));
            }
            if !actual.name.is_null() {
                // SAFETY: the provider supplies a NUL-terminated name valid during the query's lifetime.
                let reported = unsafe { std::ffi::CStr::from_ptr(actual.name.cast()) }.to_string_lossy();
                if let Some(version) = provider::version(&reported)
                    && version != name
                {
                    return Err(format!("expected generation {name}, got {version}"));
                }
            }
        }
        Ok(context)
    }

    pub(super) fn generate(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        f: &Frame<'_>,
    ) -> Result<(), String> {
        if (f.size, f.format, f.render) != (self.size, self.format, self.render) {
            return Err("FSR generation needs a new context for this extent or format".into());
        }
        let frame = self.next;
        self.next = self.next.wrapping_add(1);
        let rect = [0, 0, f.size[0] as i32, f.size[1] as i32];
        let api = self.api;
        let mut configure = Configure::disabled(f.swap_chain);
        configure.frame = frame;
        configure.rect = rect;
        configure.enabled = true;
        configure.flags = NO_SWAP_CHAIN;
        // SAFETY: no callbacks, and the lane owns all borrowed resources.
        let result = unsafe { (api.configure)(&mut self.handle, &configure.header) };
        if result != OK {
            return Err(format!("configuring returned FidelityFX {result}"));
        }
        let prepare = Prepare {
            header: Header::new(PREPARE_V2),
            frame,
            flags: configure.flags,
            list: list.as_raw(),
            render: f.render,
            jitter: f.jitter,
            vectors_scale: f.vectors_scale.map(|v| if v == 0.0 { 1.0 } else { v }),
            frame_ms: f.frame_ms,
            reset: frame == 0 || f.reset,
            near: f.planes[0],
            far: f.planes[1],
            fov: f.fov,
            // As AMD's sample: the runtime's own unit.
            meters: 0.0,
            depth: sdk::resource(f.depth, sdk::STATE_COMPUTE_READ),
            vectors: sdk::resource(f.vectors, sdk::STATE_COMPUTE_READ),
            position: f.position,
            up: f.up,
            right: f.right,
            forward: f.forward,
        };
        // SAFETY: as above; an open list of ours and live textures.
        let result = unsafe { (api.dispatch)(&mut self.handle, &prepare.header) };
        if result != OK {
            return Err(format!("the preparation returned FidelityFX {result}"));
        }
        let mut outputs = [Resource::NONE; 4];
        outputs[0] = sdk::resource(f.output, sdk::STATE_UNORDERED_ACCESS);
        // PQ encodes absolute luminance from 0 to 10,000 nits. Monitor
        // peak is a tone-mapping control and never changes this range.
        let (transfer, luminance) = encoding(f.hdr10);
        let generate = Generate {
            header: Header::new(DISPATCH),
            list: list.as_raw(),
            picture: sdk::resource(f.picture, sdk::STATE_COMPUTE_READ),
            outputs,
            count: 1,
            reset: frame == 0 || f.reset,
            transfer,
            luminance,
            rect,
            frame,
        };
        // SAFETY: as above.
        let result = unsafe { (api.dispatch)(&mut self.handle, &generate.header) };
        if result != OK {
            return Err(format!("the generation returned FidelityFX {result}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_generation_providers_keep_the_dispatch_conventions() {
        assert_eq!(flags(false, false, false, false), 0);
        assert_eq!(flags(true, true, true, false), 14);
        assert_eq!(flags(true, true, true, true), 46);
        assert_eq!(encoding(true), (1, [0.0, 10_000.0]));
        assert_eq!(encoding(false), (0, [0.0, 0.0]));
        assert_ne!(
            sdk::surface_format(
                windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R10G10B10A2_UNORM
            ),
            0
        );
        assert_eq!(std::mem::offset_of!(Generate, frame), 304);
        assert_eq!(std::mem::offset_of!(Prepare, position), 184);
    }

    enginehook_contract::test_card::card_test! {
        because "The signed FidelityFX providers require a compatible physical GPU";
        /// Exercise every supported generation family on one real device, with no title or swap chain.
        fn signed_fsr_effects() {
            let device = crate::device::open(crate::device::AdapterRequest::Default, crate::device::DeviceRequirements::NATIVE) // card-check: allow(inside the card test)
                .expect("a device");
            let device = device.device();
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fidelityfx-sdk-2.4.0/Kits/FidelityFX/signedbin");
            let up = crate::upscale::ffx::Sdk::load(&dir).expect("signed upscaler");
            let plan = crate::upscale::ffx::CreatePlan {
                flags: 1 | 8, max_render: (1280, 720), max_upscale: (1920, 1080), version: 0x0100_1001,
            };
            let (context, upscale) = up.create(device, &plan).expect("FSR 4 upscaler context");
            println!("upscaling {:?}", upscale.name);
            let api = sdk::generation().expect("generation DLL");
            let versions = sdk::versions(api, device, CREATE);
            println!("generation providers {versions:?}");
            let offered = provider::candidates(&versions, None);
            let mut generations = Vec::new();
            for (_, name) in &offered {
                let result = Context::make_requested(device, [1920, 1080], windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM, [1280, 720], flags(true, false, false, false), Some(name));
                println!("generation {name} {:?}", result.as_ref().map(|c| &c.provider));
                generations.push(result);
            }
            let ray = crate::ray_regeneration::verify_provider(device, [1280, 720]);
            println!("denoiser {ray:?}");
            // SAFETY: this context has never recorded any command list.
            assert_eq!(unsafe { up.destroy(context) }, OK);
            assert!(!generations.is_empty(), "no supported generation provider");
            for ((_, expected), result) in offered.into_iter().zip(generations) {
                assert_eq!(result.expect("generation context").provider, expected);
            }
            ray.expect("FSR Ray Regeneration context");
        }
    }
}
