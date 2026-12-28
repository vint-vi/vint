//! FSR SDK 2.4, ffx_api_framegeneration_dx12.h. AMD's DX12 proxy
//! schedules both flips when generation is dispatched inside Present.

use super::{CreateVersion, Generate, Header, OK, Preference, ffx, matches_provider};
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue;
use windows::Win32::Graphics::Dxgi::{
    DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4,
};
use windows::core::Interface;

const CREATE_HWND: u64 = 0x0003_0006;
const WAIT_FOR_PRESENTS: u64 = 0x0003_0007;
const VERSION_DX12: u64 = 0x0003_000b;
const HEADERS_VERSION: u32 = 4 << 22;

#[repr(C)]
struct ForHwnd {
    header: Header,
    out: *mut *mut c_void,
    hwnd: HWND,
    desc: *mut DXGI_SWAP_CHAIN_DESC1,
    fullscreen: *mut c_void,
    factory: *mut c_void,
    queue: *mut c_void,
}

fn compatible(versions: &[(u64, String)], request: Option<&str>, setting: Option<&str>) -> bool {
    setting != Some("0")
        && request.is_none_or(|version| matches_provider(version, "4"))
        && versions
            .first()
            .is_some_and(|(_, name)| matches_provider(name, "4"))
}

pub(crate) fn can_dispatch(
    proxy: bool,
    smooth_fsr_2x: bool,
    scene: [u32; 2],
    window: [u32; 2],
) -> bool {
    proxy && smooth_fsr_2x && scene == window
}

/// The context and the COM reference are separate owners. The presenter
/// releases this context first, with generation already disabled.
pub(crate) struct Proxy {
    handle: ffx::Context,
    // An SDK disable failure must never leave a pointer into a retired
    // generation context. Own the callback for the life of the proxy.
    pub(super) callback: Arc<Callback>,
}

// SAFETY: the host presenter lock serializes all access to the context.
unsafe impl Send for Proxy {}

impl Proxy {
    pub(crate) fn create(
        factory: &IDXGIFactory2,
        queue: &ID3D12CommandQueue,
        hwnd: HWND,
        desc: &DXGI_SWAP_CHAIN_DESC1,
        preference: Preference,
    ) -> Option<(Self, IDXGISwapChain3)> {
        let api = ffx::api()?;
        if !compatible(
            &ffx::versions(CREATE_HWND),
            preference.request().as_deref(),
            std::env::var("VINT_FSR_SWAPCHAIN").ok().as_deref(),
        ) {
            return None;
        }
        let mut version = CreateVersion {
            header: Header::new(VERSION_DX12),
            version: HEADERS_VERSION,
        };
        let mut out = std::ptr::null_mut();
        let mut actual = *desc;
        let mut request = ForHwnd {
            header: Header {
                kind: CREATE_HWND,
                next: &mut version.header,
            },
            out: &mut out,
            hwnd,
            desc: &mut actual,
            fullscreen: std::ptr::null_mut(),
            factory: factory.as_raw(),
            queue: queue.as_raw(),
        };
        let mut ctx = std::ptr::null_mut();
        // SAFETY: all chained descriptors, COM objects and out pointers
        // live throughout creation. DXGI retains its own references.
        let result = unsafe { (api.create)(&mut ctx, &mut request.header, std::ptr::null()) };
        if result != OK || ctx.is_null() {
            tracing::warn!(result, "FSR swap chain creation failed, using DXGI");
            return None;
        }
        let mut owner = Self {
            handle: ctx,
            callback: Arc::default(),
        };
        if out.is_null() {
            return None;
        }
        // SAFETY: successful ForHwnd returns one owned IDXGISwapChain4.
        let chain = unsafe { IDXGISwapChain4::from_raw(out) }
            .cast::<IDXGISwapChain3>()
            .ok()?;
        let provider = ffx::provider(&mut owner.handle);
        tracing::info!(?provider, "FSR swap chain: active");
        Some((owner, chain))
    }

    pub(crate) fn wait(&mut self) {
        let Some(api) = ffx::api() else { return };
        // SAFETY: the SDK's WaitForPresents descriptor only has a header.
        let result = unsafe { (api.dispatch)(&mut self.handle, &Header::new(WAIT_FOR_PRESENTS)) };
        if result != OK {
            tracing::warn!(result, "FSR swap chain could not drain pending presents");
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if let Some(api) = ffx::api() {
            // SAFETY: this is the only owner of the SDK context.
            unsafe { (api.destroy)(&mut self.handle, std::ptr::null()) };
        }
    }
}

/// The SDK dispatches synchronously inside Present on the game's
/// graphics queue. The handle is valid for a single generation attempt.
#[derive(Default)]
pub(super) struct Callback {
    handle: AtomicPtr<c_void>,
    produced: AtomicBool,
}

impl Callback {
    pub(super) fn arm(&self, handle: ffx::Context) {
        self.produced.store(false, Ordering::Relaxed);
        self.handle.store(handle, Ordering::Release);
    }

    fn active(&self) -> Option<ffx::Context> {
        let handle = self.handle.load(Ordering::Acquire);
        (!handle.is_null()).then_some(handle)
    }

    pub(super) fn clear(&self) {
        self.take(false);
    }

    fn finish(&self, result: u32, count: u32) {
        self.produced
            .store(result == OK && count == 1, Ordering::Release);
    }

    pub(super) fn take(&self, accepted: bool) -> bool {
        self.handle.store(std::ptr::null_mut(), Ordering::Release);
        self.produced.swap(false, Ordering::AcqRel) && accepted
    }
}

pub(super) unsafe extern "C" fn dispatch(params: *mut Generate, user: *mut c_void) -> u32 {
    let Some(api) = ffx::api() else {
        return ffx::ERROR;
    };
    if params.is_null() || user.is_null() {
        return ffx::PARAMETER;
    }
    // SAFETY: the proxy retains this callback even if disabling generation
    // fails. The SDK owns the command list and output pointers. Synchronous
    // Present finishes before the presenter can retire an armed handle.
    let callback = unsafe { &*user.cast::<Callback>() };
    let Some(mut handle) = callback.active() else {
        return ffx::ERROR;
    };
    let result = unsafe { (api.dispatch)(&mut handle, &(*params).header) };
    callback.finish(result, unsafe { (*params).count });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_matching_smooth_fsr4_session_uses_the_amd_swap_chain() {
        let versions = [(1, "4.0.0".to_owned()), (2, "3.1.7".to_owned())];
        assert!(compatible(&versions, None, None));
        assert!(compatible(&versions, Some("4.0"), Some("1")));
        assert!(!compatible(&versions, Some("3.1"), None));
        assert!(!compatible(&versions, Some("4"), Some("0")));
        assert!(!compatible(&versions[1..], None, None));
        assert!(!compatible(&[], Some("4"), None));
        assert!(can_dispatch(true, true, [2560, 1440], [2560, 1440]));
        assert!(!can_dispatch(false, true, [2560, 1440], [2560, 1440]));
        assert!(!can_dispatch(true, false, [2560, 1440], [2560, 1440]));
        assert!(!can_dispatch(true, true, [2560, 1440], [3840, 2160]));
    }

    #[test]
    fn proxy_counts_only_one_successful_dispatch_per_accepted_present() {
        let callback = Callback::default();
        assert!(!callback.take(true));
        callback.finish(OK, 0);
        assert!(!callback.take(true));
        callback.finish(ffx::ERROR, 1);
        assert!(!callback.take(true));
        callback.finish(OK, 1);
        assert!(!callback.take(false));
        assert!(!callback.take(true));
        callback.finish(OK, 1);
        assert!(callback.take(true));
        assert!(!callback.take(true));
        callback.finish(OK, 2);
        assert!(!callback.take(true));
    }

    #[test]
    fn a_late_sdk_callback_cannot_use_a_retired_context() {
        let callback = Callback::default();
        let token = std::ptr::dangling_mut::<c_void>();
        assert!(callback.active().is_none());
        callback.arm(token);
        assert_eq!(callback.active(), Some(token));
        callback.finish(OK, 1);
        callback.clear();
        assert!(callback.active().is_none());
        assert!(!callback.take(true));
        callback.arm(token);
        assert!(callback.active().is_some());
        assert!(!callback.take(true));
    }

    #[test]
    fn amd_hwnd_and_version_descriptors_follow_the_sdk_layout() {
        assert_eq!(std::mem::size_of::<ForHwnd>(), 64);
        assert_eq!(std::mem::offset_of!(ForHwnd, queue), 56);
        assert_eq!(std::mem::size_of::<super::super::CreateVersion>(), 24);
        assert_eq!(CREATE_HWND, 0x30006);
        assert_eq!(VERSION_DX12, 0x3000b);
    }

    /// Exercise the real callback and its resource lifetime, including a
    /// native frame between two independently sized generation contexts.
    #[test]
    #[ignore = "D3D12, a desktop and FSR 4 with VINT_FSR_PATH"]
    fn hdr_generation_can_pause_resize_and_resume() {
        use crate::fsrfg::{Context, Frame, Output, flags};
        use crate::host::{host, transition};
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::Win32::Graphics::Dxgi::*;
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;

        let host = host().expect("D3D12 host");
        ffx::prepare().unwrap();
        let device = &host.device;
        // SAFETY: all objects are local, the window is invisible, and each
        // pass completes on our own direct queue before its resources drop.
        unsafe {
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("VINT HDR test"),
                WS_POPUP,
                0,
                0,
                1280,
                720,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
                .unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let mut sent = 0;
            let mut finish = || {
                sent += 1;
                queue.Signal(&fence, sent).unwrap();
                fence.SetEventOnCompletion(sent, HANDLE::default()).unwrap();
                device.GetDeviceRemovedReason().unwrap();
            };
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let format = DXGI_FORMAT_R10G10B10A2_UNORM;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 1280,
                Height: 720,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32,
                ..Default::default()
            };
            let (mut proxy, chain) =
                Proxy::create(&factory, &queue, window, &desc, Preference::Fsr4).unwrap();
            let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            let texture = |[w, h]: [u32; 2], fmt| {
                crate::framegen::texture(
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: w.into(),
                        Height: h,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: fmt,
                        SampleDesc: desc.SampleDesc,
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                        ..Default::default()
                    },
                    read,
                )
                .unwrap()
            };
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 3,
                    ..Default::default()
                })
                .unwrap();
            let present = || chain.Present(0, DXGI_PRESENT_ALLOW_TEARING).ok().unwrap();
            for size in [[1280, 720], [1600, 900]] {
                if size[0] != desc.Width {
                    chain
                        .ResizeBuffers(
                            3,
                            size[0],
                            size[1],
                            format,
                            DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
                        )
                        .unwrap();
                }
                chain
                    .SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)
                    .unwrap();
                let render = [800, 448];
                let scene = texture(size, format);
                let depth = texture(render, DXGI_FORMAT_R32_FLOAT);
                let vectors = texture(render, DXGI_FORMAT_R16G16_FLOAT);
                let ctx = Context::make(
                    size,
                    format,
                    render,
                    flags(true, false, false, format, true),
                    Preference::Fsr4,
                )
                .unwrap();
                for n in 0..6 {
                    let list = host.new_list().unwrap();
                    let cmd = &list.list;
                    let mut rtv = heap.GetCPUDescriptorHandleForHeapStart();
                    for (tex, color) in [
                        (&scene, [0.2, 0.3, 0.4, 1.0]),
                        (&depth, [0.5; 4]),
                        (&vectors, [0.; 4]),
                    ] {
                        device.CreateRenderTargetView(tex, None, rtv);
                        cmd.ResourceBarrier(&[transition(
                            tex,
                            read,
                            D3D12_RESOURCE_STATE_RENDER_TARGET,
                        )]);
                        cmd.ClearRenderTargetView(rtv, &color, None);
                        cmd.ResourceBarrier(&[transition(
                            tex,
                            D3D12_RESOURCE_STATE_RENDER_TARGET,
                            read,
                        )]);
                        rtv.ptr += device
                            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV)
                            as usize;
                    }
                    if n == 3 {
                        ctx.pause();
                    } else {
                        ctx.generate(
                            cmd,
                            &Frame {
                                swap_chain: &chain,
                                picture: &scene,
                                output: Output::Proxy(&proxy),
                                depth: &depth,
                                vectors: &vectors,
                                size,
                                format,
                                render,
                                jitter: [0.; 2],
                                vectors_scale: [800., 448.],
                                planes: [1000., 0.1],
                                fov: 1.,
                                frame_ms: 33.33,
                                reset: n == 0 || n == 4,
                                position: [0.; 3],
                                right: [1., 0., 0.],
                                up: [0., 1., 0.],
                                forward: [0., 0., 1.],
                                hudless: Some(&scene),
                                hdr10: true,
                            },
                        )
                        .unwrap();
                    }
                    let buf: ID3D12Resource =
                        chain.GetBuffer(chain.GetCurrentBackBufferIndex()).unwrap();
                    cmd.ResourceBarrier(&[
                        transition(&scene, read, D3D12_RESOURCE_STATE_COPY_SOURCE),
                        transition(
                            &buf,
                            D3D12_RESOURCE_STATE_PRESENT,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                        ),
                    ]);
                    cmd.CopyResource(&buf, &scene);
                    cmd.ResourceBarrier(&[
                        transition(&scene, D3D12_RESOURCE_STATE_COPY_SOURCE, read),
                        transition(
                            &buf,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                            D3D12_RESOURCE_STATE_PRESENT,
                        ),
                    ]);
                    list.close();
                    queue.ExecuteCommandLists(&[Some(cmd.cast().unwrap())]);
                    present();
                    finish();
                    assert_eq!(ctx.dispatched(true), n != 3);
                }
                ctx.pause();
                proxy.wait();
                finish();
            }
            drop(proxy);
            drop(chain);
            DestroyWindow(window).unwrap();
        }
    }
}
