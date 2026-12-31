// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
//! The presentation lane owns the context. Only private textures participate
//! in legacy transitions. Both the generation dispatch and the draw that
//! consumes its image run in order on the same direct queue.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::{Direct3D12::*, Dxgi::{Common::*, IDXGISwapChain3}};

use super::{ACTIVE, Camera, Inputs, ffx};
use crate::present::{compose::HostColour, transition};

const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
// CopyResource can copy to the corresponding typed member of the
// source's format family. Never reinterpret PQ in an eight-bit surface.
fn compatible(colour: HostColour, format: DXGI_FORMAT) -> bool {
    match colour {
        HostColour::Sdr709 => matches!(format,
            DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB),
        HostColour::Hdr10 => matches!(format, DXGI_FORMAT_R10G10B10A2_UNORM | DXGI_FORMAT_R10G10B10A2_TYPELESS),
    }
}

fn hdr_writable(device: &ID3D12Device) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: DXGI_FORMAT_R10G10B10A2_UNORM,
        ..Default::default()
    };
    // SAFETY: a live device and a correctly sized in/out feature record.
    let checked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            (&raw mut support).cast(),
            size_of::<D3D12_FEATURE_DATA_FORMAT_SUPPORT>() as u32,
        )
    };
    checked.is_ok() && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0
}

// The same camera convention as VINT's View::of, including inverted depth.
// Reject an unrelated camera even when it has a plausible orientation.
fn axes(camera: Camera, planes: [f32; 2], fov: f32) -> Option<[[f32; 3]; 4]> {
    let [right, up, back, position] = camera.matrix.map(|[x, y, z, _]| [x, y, z]);
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let close = |a: f32, b: f32| (a - b).abs() <= 1e-3 * a.abs().max(b.abs());
    let [a, b] = planes;
    let (near, far) = (a.min(b), a.max(b));
    if !camera.matrix.iter().flatten().all(|x| x.is_finite())
        || ![a, b, camera.near, camera.far, camera.fov_degrees].iter().all(|x| x.is_finite())
        || !(far > near && near > 0.0 && fov > 0.01 && fov < 3.1)
        || !(camera.aspect > 0.1 && camera.aspect < 10.0)
        || !close(camera.fov_degrees.to_radians(), fov)
        || !close(camera.near.min(camera.far), near)
        || !close(camera.near.max(camera.far), far)
        || ![right, up, back].iter().all(|&v| (dot(v, v) - 1.0).abs() < 0.02)
        || dot(right, up).abs() >= 0.02
        || dot(up, back).abs() >= 0.02
        || dot(back, right).abs() >= 0.02
    {
        return None;
    }
    Some([right, up, back.map(|x| -x), position])
}

fn image(device: &ID3D12Device, [w, h]: [u32; 2], format: DXGI_FORMAT, output: bool) -> Result<ID3D12Resource, String> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: u64::from(w), Height: h,
        DepthOrArraySize: 1, MipLevels: 1, Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: if output { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let mut image = None;
    let initial = if output { WRITE } else { READ };
    // SAFETY: one private single-sample texture with no shared handles.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, initial, None, &mut image) }
        .map_err(|e| format!("frame texture allocation: {e}"))?;
    image.ok_or_else(|| "frame texture unavailable".into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    colour: HostColour,
    render: [u32; 2],
    size: [u32; 2],
}

fn matches_image(desc: &D3D12_RESOURCE_DESC, [w, h]: [u32; 2]) -> bool {
    desc.Width == u64::from(w) && desc.Height == h && desc.SampleDesc.Quality == 0
        && crate::present::compose::plane_shape(desc)
}

fn check(inputs: &Inputs, desc: &D3D12_RESOURCE_DESC, extent: (u32, u32)) -> bool {
    // SAFETY: the owner of the two private resources is retained.
    let (depth, vectors) = unsafe { (inputs.depth.GetDesc(), inputs.vectors.GetDesc()) };
    inputs.output == [extent.0, extent.1]
        && matches_image(desc, inputs.output)
        && inputs.render[0] <= extent.0 && inputs.render[1] <= extent.1
        && matches_image(&depth, inputs.render) && depth.Format == DXGI_FORMAT_R32_FLOAT
        && matches_image(&vectors, inputs.render) && vectors.Format == DXGI_FORMAT_R16G16_FLOAT
        && inputs.jitter.iter().chain(&inputs.vectors_scale).all(|n| n.is_finite())
        && inputs.frame_ms.is_finite() && inputs.frame_ms > 0.0
}

struct Resources {
    key: Key,
    sdk: ffx::Context,
    picture: ID3D12Resource,
    output: ID3D12Resource,
}

impl Resources {
    fn make(device: &ID3D12Device, key: Key) -> Result<Self, String> {
        let hdr10 = key.colour == HostColour::Hdr10;
        if hdr10 && !hdr_writable(device) {
            return Err("HDR10 typed UAV stores unavailable".into());
        }
        let format = key.colour.chain_format();
        let flags = ffx::flags(true, false, false, hdr10);
        let sdk = ffx::Context::make(device, key.size, format, key.render, flags)?;
        Ok(Self {
            key, sdk,
            picture: image(device, key.size, format, false)?,
            output: image(device, key.size, format, true)?,
        })
    }
}

#[derive(Default)]
struct History {
    previous: Option<(u64, u64, Instant)>,
}

impl History {
    fn prime(&mut self, token: u64, epoch: u64, now: Instant, reset: bool) -> bool {
        let previous = self.previous.replace((token, epoch, now));
        reset || !previous.is_some_and(|(prev, generation, at)| {
            generation == epoch && prev.checked_add(1) == Some(token)
                && now.saturating_duration_since(at) < Duration::from_millis(250)
        })
    }
}

#[derive(Default)]
pub(crate) struct Generator {
    history: History,
    resources: Option<Resources>,
    failed: bool,
    warnings: Vec<&'static str>,
}

pub(crate) enum Output<'a> {
    Skip,
    Discard,
    Prime,
    Picture(&'a ID3D12Resource),
}

impl Generator {
    pub(crate) fn skip(&mut self, reason: &'static str) {
        self.history = History::default();
        ACTIVE.store(false, Ordering::Release);
        if !self.warnings.contains(&reason) {
            self.warnings.push(reason);
            tracing::info!(reason, "FSR generation: presenting original only");
        }
    }

    /// A successful call leaves the input and output in their supplied
    /// states. A failed dispatch can have partially recorded commands. Drop
    /// that recording and retire the old context under its last use.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &mut self,
        device: &ID3D12Device,
        chain: &IDXGISwapChain3,
        list: &ID3D12GraphicsCommandList,
        base: &ID3D12Resource,
        desc: &D3D12_RESOURCE_DESC,
        extent: (u32, u32),
        colour: HostColour,
        token: u64,
        epoch: u64,
        inputs: &Arc<Inputs>,
        retired: bool,
    ) -> Output<'_> {
        if self.failed {
            return Output::Skip;
        }
        if !compatible(colour, desc.Format) || !check(inputs, desc, extent) {
            self.skip("unsupported plane or temporal metadata");
            return Output::Skip;
        }
        let Some([right, up, forward, position]) = inputs.camera.and_then(|c| axes(c, inputs.planes, inputs.fov)) else {
            self.skip("missing camera or mismatched projection");
            return Output::Skip;
        };
        let key = Key { colour, size: inputs.output, render: inputs.render };
        if self.resources.as_ref().is_none_or(|old| old.key != key) {
            if !retired {
                self.skip("previous generation size still in flight");
                return Output::Skip;
            }
            self.history = History::default();
            self.resources = None;
            match Resources::make(device, key) {
                Ok(r) => {
                    *super::PROVIDER.write().unwrap_or_else(std::sync::PoisonError::into_inner) =
                        Some(format!("FSR {} FG", r.sdk.provider).into());
                    tracing::info!(size = ?key.size, render = ?key.render, ?colour, format = key.colour.chain_format().0, "FSR generation: 2x direct queue");
                    self.resources = Some(r);
                }
                Err(reason) => {
                    self.failed = true;
                    ACTIVE.store(false, Ordering::Release);
                    tracing::warn!(%reason, "FSR generation unavailable: keeping originals");
                    return Output::Skip;
                }
            }
        }
        let r = self.resources.as_mut().unwrap();
        let prime = self.history.prime(token, epoch, Instant::now(), inputs.reset || inputs.frame_ms >= 250.0);
        // SAFETY: the checked title plane is in COMMON, readable as a copy
        // source. Its last write and every use of these private textures
        // precede this command list on the direct queue.
        unsafe {
            list.ResourceBarrier(&[transition(&r.picture, READ, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.CopyResource(&r.picture, base);
            list.ResourceBarrier(&[transition(&r.picture, D3D12_RESOURCE_STATE_COPY_DEST, READ)]);
        }
        let frame = ffx::Frame {
            swap_chain: chain, depth: &inputs.depth, vectors: &inputs.vectors,
            picture: &r.picture, output: &r.output, size: key.size, render: key.render,
            format: key.colour.chain_format(), hdr10: colour == HostColour::Hdr10,
            jitter: inputs.jitter, vectors_scale: inputs.vectors_scale,
            planes: inputs.planes, fov: inputs.fov, frame_ms: inputs.frame_ms.min(250.0),
            reset: prime, position, up, right, forward,
        };
        if let Err(reason) = r.sdk.generate(list, &frame) {
            self.failed = true;
            ACTIVE.store(false, Ordering::Release);
            tracing::warn!(%reason, "FSR generation: dispatch refused, discarding list and keeping originals");
            return Output::Discard;
        }
        if prime {
            ACTIVE.store(false, Ordering::Release);
            Output::Prime
        } else {
            Output::Picture(&r.output)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_preserves_pq_and_separates_contexts_by_input_colour() {
        let sdr = Key { colour: HostColour::Sdr709, render: [1280, 720], size: [1920, 1080] };
        let hdr = Key { colour: HostColour::Hdr10, ..sdr };
        assert!(sdr != hdr);
        assert_eq!(hdr.colour.chain_format(), DXGI_FORMAT_R10G10B10A2_UNORM);
        for format in [DXGI_FORMAT_R10G10B10A2_TYPELESS, DXGI_FORMAT_R10G10B10A2_UNORM] {
            assert!(compatible(hdr.colour, format));
            assert!(!compatible(sdr.colour, format));
        }
        for format in [DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM] {
            assert!(!compatible(hdr.colour, format));
            assert!(compatible(sdr.colour, format));
        }
        assert!(!compatible(hdr.colour, DXGI_FORMAT_R16G16B16A16_FLOAT));
    }

    fn camera() -> Camera {
        Camera {
            matrix: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [2.0, 3.0, 4.0, 1.0],
            ],
            near: 0.1, far: 9000.0, fov_degrees: 55.0, aspect: 16.0 / 9.0,
        }
    }

    #[test]
    fn match_projection_and_world_axes_with_inverted_depth() {
        let mut c = camera();
        let fov = c.fov_degrees.to_radians();
        let planes = [c.far, c.near];
        let expected = Some([[1., 0., 0.], [0., 1., 0.], [0., 0., -1.], [2., 3., 4.]]);
        assert_eq!(axes(c, planes, fov), expected);
        assert_eq!(axes(c, [c.near, c.far], fov), expected);
        assert_eq!(axes(c, [0.1, f32::NAN], fov), None);
        assert_eq!(axes(c, planes, fov + 0.1), None);
        assert_eq!(axes(c, [500., 0.1], fov), None);
        c.matrix[1] = c.matrix[2];
        assert_eq!(axes(c, planes, fov), None);
    }

    #[test]
    fn prime_after_a_gap_cut_loading_transition_or_stall() {
        let mut h = History::default();
        let t = Instant::now();
        assert!(h.prime(4, 2, t, false));
        assert!(!h.prime(5, 2, t, false));
        assert!(h.prime(7, 2, t, false));
        assert!(h.prime(8, 2, t, true));
        assert!(!h.prime(9, 2, t, false));
        assert!(h.prime(10, 3, t, false));
        assert!(h.prime(11, 3, t + Duration::from_secs(1), false));
        assert!(!h.prime(12, 3, t + Duration::from_secs(1), false));
    }
}
