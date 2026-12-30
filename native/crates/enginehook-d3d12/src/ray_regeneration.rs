// VINT, 2026-12-30. Adapted from the VINT renderer for EngineHook.
//! Ray Regeneration and Beer reflections for the EngineHook direct queue.
//! Own all SDK resources. Never expose a title texture to the SDK, or use
//! the denoised image for a later title history read.
use crate::fidelityfx as ffx;
mod gpu;
mod record;
mod retirement;
pub(crate) mod views;
pub(crate) use record::{after, lighting, pipeline};
pub(crate) use retirement::{extra_slots, shadow, submitted, submitting, timeline};
type Recording = (usize, u64);

use ffx::{Header, Resource};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

#[derive(Clone, Copy, Debug, Default)]
struct Settings {
    beer: bool,
    full: bool,
    rough: bool,
    channels: u32,
}

impl Settings {
    fn new(beer: bool, full: bool, rough: bool, scope: u32) -> Self {
        let channels = match scope {
            0 => 1 | 4, // Automatic includes opaque and glass. Water remains opt-in.
            1..=7 => scope,
            _ => 0,
        };
        let beer = beer && channels & 1 != 0;
        Self {
            beer,
            full: beer && full,
            rough: beer && rough,
            channels,
        }
    }
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Boot-time picture options. Unknown scopes leave the title in control.
pub fn configure(enabled: bool, beer: bool, full: bool, rough: bool, scope: u32) {
    if !enabled {
        return;
    }
    let options = Settings::new(beer, full, rough, scope);
    if options.channels == 0 || SETTINGS.set(options).is_err() {
        return;
    }
    match ffx::denoiser() {
        Ok(_) => ENABLED.store(true, Ordering::Release),
        Err(reason) => tracing::warn!(%reason, "Ray Regeneration kept title lighting"),
    }
}

#[inline]
pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

fn options() -> Settings {
    SETTINGS.get().copied().unwrap_or_default()
}

fn beer_detail() -> bool {
    options().beer
}
fn rough_enabled() -> bool {
    options().rough
}

#[derive(Default, Clone, Copy)]
struct Frame {
    id: u64,
    sizes: [u32; 4],
    reset: bool,
}

static FRAME: Mutex<Frame> = Mutex::new(Frame {
    id: 0,
    sizes: [0; 4],
    reset: true,
});

impl Frame {
    fn next(self, render: [u32; 2], output: [u32; 2], reset: bool) -> Self {
        let sizes = [render[0], render[1], output[0], output[1]];
        Self {
            id: self.id.wrapping_add(1),
            sizes,
            reset: reset || self.sizes != sizes,
        }
    }
}

/// The upscaler runs after reflection lighting. Its actual render extent
/// gates the following frame and an SDK reset invalidates the old camera.
pub fn upscale(render: [u32; 2], output: [u32; 2], reset: bool) {
    if !enabled() {
        return;
    }
    let frame = {
        let mut frame = FRAME.lock().unwrap_or_else(|e| e.into_inner());
        *frame = frame.next(render, output, reset);
        *frame
    };
    if report_due(frame) {
        let eligible_size = compatible(render.map(|v| v / 2), render, frame.sizes);
        for channel in [Surface::Opaque, Surface::Water, Surface::Glass] {
            if !channel.active() {
                continue;
            }
            let observed = ACTIVITY[channel.index()].take();
            if let Some(why) = skip_reason(observed) {
                tracing::info!(
                    ?channel,
                    frame = frame.id,
                    ?render,
                    ?output,
                    eligible_size,
                    why,
                    "Ray Regeneration: no lighting replacement observed in sample"
                );
            }
        }
    }
}

// Registration persists across samples. The remaining bits describe activity
// since the last report, not a single frame: recording and submission overlap.
// No per-list locks or logging on unrecognised shaders.
const REGISTERED: u8 = 1;
const PRODUCER: u8 = 2;
const HEAP_MISSING: u8 = 4;
const RECORDED: u8 = 8;
const BOUND: u8 = 16;

#[derive(Default)]
struct Activity(AtomicU8);

static ACTIVITY: [Activity; 3] = [const { Activity(AtomicU8::new(0)) }; 3];

impl Activity {
    fn mark(&self, stage: u8) {
        if self.0.load(Ordering::Relaxed) & stage == 0 {
            self.0.fetch_or(stage, Ordering::Relaxed);
        }
    }

    fn take(&self) -> u8 {
        self.0.fetch_and(REGISTERED, Ordering::Relaxed)
    }
}

fn report_due(frame: Frame) -> bool {
    frame.sizes != [0; 4] && (frame.id == 120 || frame.id.is_multiple_of(1800))
}

fn skip_reason(observed: u8) -> Option<&'static str> {
    if observed & BOUND != 0 {
        None
    } else if observed & RECORDED != 0 {
        Some("denoiser recorded without a matching lighting draw")
    } else if observed & HEAP_MISSING != 0 {
        Some("producer lacked a private descriptor heap or slots")
    } else if observed & PRODUCER != 0 {
        Some("producer seen without a successful denoiser dispatch")
    } else if observed & REGISTERED != 0 {
        Some("known producer pipeline without an eligible direct dispatch")
    } else {
        Some("no recognised producer pipeline")
    }
}

const EFFECT: u64 = 0x0005_0000;
const VERSION: u32 = (1 << 22) | (2 << 12) | 1;
const ID: u64 = 0x7456_0001_0040_2001;
const INDIRECT_SPECULAR: u32 = 1 << 5;
const RESET: u32 = 1;
const NON_ENCODED_ALBEDO: u32 = 2;

fn select(versions: &[(u64, String)]) -> Option<u64> {
    versions
        .iter()
        .find(|(id, name)| *id == ID && name == "FSR Ray Regeneration - 1.2.1")
        .map(|p| p.0)
}

fn valid_default(v: f32) -> bool {
    v.is_finite() && v > 0.0
}

#[repr(C)]
struct Create {
    header: Header,
    version: u32,
    max_size: [u32; 2],
    signals: u32,
    checkerboard: u32,
    flags: u32,
}

#[repr(C)]
struct DefaultValue {
    header: Header,
    key: u64,
    count: u64,
    data: *mut f32,
}

#[repr(C)]
struct Signal {
    header: Header,
    input: Resource,
    output: Resource,
    checkerboard_origin: u32,
}

#[repr(C)]
struct Dispatch {
    header: Header,
    list: *mut c_void,
    linear_depth: Resource,
    motion: Resource,
    normals: Resource,
    specular_albedo: Resource,
    diffuse_albedo: Resource,
    motion_scale: [f32; 3],
    jitter: [f32; 2],
    position_delta: [f32; 3],
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    bounds: [f32; 2],
    render_size: [u32; 2],
    frame: u32,
    flags: u32,
}

#[repr(C)]
struct ConfigureValue {
    header: Header,
    key: u64,
    count: u64,
    data: *const f32,
}

impl ConfigureValue {
    fn stability(setting: &f32) -> Self {
        Self {
            header: Header::new(EFFECT | 0x21),
            key: 2, // FFX_API_CONFIGURE_DENOISER_KEY_STABILITY_BIAS
            count: 1,
            data: setting,
        }
    }
}

struct Denoiser {
    api: &'static ffx::Api,
    handle: ffx::Context,
}

// SAFETY: an SDK context has no thread affinity. The owning mutex serializes
// calls and command lists retain their context until GPU retirement.
unsafe impl Send for Denoiser {}

impl Drop for Denoiser {
    fn drop(&mut self) {
        // SAFETY: unique owner, successfully created with the default allocator.
        unsafe { (self.api.destroy)(&mut self.handle, null()) };
    }
}

#[cfg(test)]
pub(crate) fn verify_provider(device: &ID3D12Device, size: [u32; 2]) -> Result<(), String> {
    Denoiser::create(device, size).map(drop)
}

impl Denoiser {
    fn create(device: &ID3D12Device, size: [u32; 2]) -> Result<Self, String> {
        let api = ffx::denoiser()?;
        let mut backend = ffx::BackendDx12 {
            header: Header::new(crate::upscale::ffx::BACKEND_DX12),
            device: device.as_raw(),
        };
        let provider = select(&ffx::versions(api, device, EFFECT))
            .ok_or("no compatible Ray Regeneration 1.2.1 provider")?;
        let mut version = ffx::OverrideVersion {
            header: Header::new(ffx::OVERRIDE_VERSION),
            version_id: provider,
        };
        backend.header.next = &mut version.header;
        let mut desc = Create {
            header: Header::new(EFFECT | 1),
            version: VERSION,
            max_size: size,
            signals: INDIRECT_SPECULAR,
            checkerboard: 0,
            flags: 0,
        };
        desc.header.next = &mut backend.header;
        let mut handle = null_mut();
        // SAFETY: the descriptors and device remain live for this call.
        let rc = unsafe { (api.create)(&mut handle, &mut desc.header, null()) };
        if rc != ffx::OK || handle.is_null() {
            return Err(format!("creating DX12 denoiser returned {rc:#x}"));
        }
        let mut ctx = Self { api, handle };
        // 1.2.1 in the signed 2.4.0 kit can leave the generic provider
        // query blank even on success. Pin by enumerated ID, reject any
        // conflicting identity, then require a live effect-specific reply.
        let mut actual = ffx::ProviderVersion {
            header: Header::new(ffx::QUERY_GET_PROVIDER_VERSION),
            id: 0,
            name: null(),
        };
        // SAFETY: valid context and matching SDK query structure.
        let rc = unsafe { (api.query)(&mut ctx.handle, &mut actual.header) };
        let answered = rc == ffx::OK;
        if !answered || (actual.id != provider && (actual.id != 0 || !actual.name.is_null())) {
            return Err(format!(
                "unexpected denoiser provider {:#x} (query {rc:#x})",
                actual.id
            ));
        }
        let mut default = |key| {
            let mut value = 0.0f32;
            let mut q = DefaultValue {
                header: Header::new(EFFECT | 0x81),
                key,
                count: 1,
                data: &mut value,
            };
            // SAFETY: each key read here returns one float into `value`.
            let rc = unsafe { (api.query)(&mut ctx.handle, &mut q.header) };
            (rc, value)
        };
        // FFX_API_CONFIGURE_DENOISER_KEY_MAX_RADIANCE and _STABILITY_BIAS
        let (rc, max_radiance) = default(3);
        let (_, stability_default) = default(2);
        if rc != ffx::OK || !valid_default(max_radiance) {
            return Err(format!("denoiser configuration unavailable ({rc:#x})"));
        }
        // Half-resolution rays cover 2x2 lighting pixels. At the default
        // bias the provider smooths even stationary mirror detail across
        // many such cells. Use the responsive end of the SDK control.
        {
            let stability = 0.0;
            let cfg = ConfigureValue::stability(&stability);
            // SAFETY: the configuration holds a live float through this call.
            let rc = unsafe { (api.configure)(&mut ctx.handle, &cfg.header) };
            if rc != ffx::OK {
                return Err(format!("denoiser stability configuration failed ({rc:#x})"));
            }
        }
        tracing::info!(
            ?size,
            max_radiance,
            stability_default,
            "Ray Regeneration 1.2.1 provider {provider:#x} ready"
        );
        Ok(ctx)
    }
}

#[derive(Clone, Copy)]
struct Camera {
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    position: [f32; 3],
    jitter: [f32; 2],
}

impl Camera {
    fn decode(data: &[f32; 120], full: [u32; 2]) -> Option<Self> {
        let rows = |start: usize| {
            std::array::from_fn::<_, 4, _>(|i| {
                std::array::from_fn::<_, 4, _>(|j| data[start + i * 4 + j])
            })
        };
        let view = rows(0);
        let mut projection = rows(16);
        let position = std::array::from_fn(|i| -data[48 + i]);
        if !data[..32].iter().chain(&position).all(|x| x.is_finite())
            || !(0.1..10.).contains(&projection[0][0])
            || !(0.1..16.).contains(&projection[1][1])
            || projection[2][3] != -1.
            || projection[3][3] != 0.
            || !(0.0001..2.).contains(&projection[3][2])
            || view[3] != [0., 0., 0., 1.]
            || view[..3].iter().enumerate().any(|(i, row)| {
                row[3] != 0.
                    || (row[..3].iter().map(|x| x * x).sum::<f32>() - 1.).abs() > 0.002
                    || view[..i]
                        .iter()
                        .any(|other| (0..3).map(|k| row[k] * other[k]).sum::<f32>().abs() > 0.002)
            })
        {
            return None;
        }
        let jitter = [
            -0.5 * full[0] as f32 * projection[2][0],
            0.5 * full[1] as f32 * projection[2][1],
        ];
        if jitter.iter().any(|x| x.abs() > 1.) {
            return None;
        }
        projection[2][0] = 0.;
        projection[2][1] = 0.;
        Some(Self {
            view,
            projection,
            position,
            jitter,
        })
    }
}

/// The title rounds each side of the FSR preset to the nearest 16 pixels
/// and caps it at the output. Half resolution alone also matches mirrors
/// and auxiliary views. Require the actual upscaler input, including padding.
fn compatible(trace: [u32; 2], full: [u32; 2], dispatch: [u32; 4]) -> bool {
    if trace != full.map(|n| n / 2) {
        return false;
    }
    if dispatch == [0; 4] {
        // Without a recorded main dispatch keep only the two original
        // verified layouts. Never infer a new view from aspect alone.
        return matches!(full, [1712, 960] | [2560, 1440]);
    }
    let [w, h, out_w, out_h] = dispatch;
    full == [w, h]
        && (1280..=3840).contains(&out_w)
        && (720..=2160).contains(&out_h)
        && (out_w * 9).abs_diff(out_h * 16) <= 9
        && (640..=out_w).contains(&w)
        && (360..=out_h).contains(&h)
        && w.is_multiple_of(16)
        && h.is_multiple_of(16)
        // 8 pixels of independent rounding on each axis. At native
        // resolution a non-aligned output may instead be rounded down.
        && ((w * 9).abs_diff(h * 16) <= 8 * (9 + 16)
            || [w, h] == [out_w / 16 * 16, out_h / 16 * 16])
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Trace {
    Spatial,
    Temporal,
    History,
}
impl Trace {
    fn from_key(key: &str) -> Option<Self> {
        match key {
            "ff6fdf23ce0b9048" => Some(Self::Spatial),
            "71883e40620a567a" => Some(Self::Temporal),
            "6fad2980c2774c90" => Some(Self::History),
            _ => None,
        }
    }
}

/// Each signal has its own SDK context, matching view and publication slot.
/// A scalar reflection setting never enables transmission or shadow processing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Surface {
    Opaque,
    Water,
    Glass,
}

impl Surface {
    fn raw(self) -> bool {
        self == Self::Opaque && options().beer
    }
    fn full_rate(self) -> bool {
        self.raw() && options().full
    }
    fn active(self) -> bool {
        options().channels & (1 << self.index()) != 0
    }

    fn index(self) -> usize {
        match self {
            Self::Opaque => 0,
            Self::Water => 1,
            Self::Glass => 2,
        }
    }

    pub(crate) fn entry(self) -> usize {
        match self {
            Self::Opaque => 57,
            Self::Water => 58,
            Self::Glass => 154,
        }
    }

    fn extent(self, full: [u32; 2]) -> [u32; 2] {
        self.grid(full, self.full_rate())
    }

    fn grid(self, full: [u32; 2], expand: bool) -> [u32; 2] {
        if expand && self == Self::Opaque {
            return full;
        }
        let scale = if self == Self::Glass { 4 } else { 2 };
        full.map(|n| n / scale)
    }

    fn from_resolve(key: &str) -> Option<Self> {
        match key {
            "9a33a94e28209a2f" => Some(Self::Water),
            "34992f2b65a789a5" => Some(Self::Glass),
            _ => None,
        }
    }

    fn from_pixel(key: &str) -> Option<Self> {
        match key {
            "2de553a08b3f5873" | "c706ecc8ef573459" | "49adec105943fef3" | "4536a8bd77616602" => {
                Some(Self::Water)
            }
            // Each inspected BreakableGlass permutation samples RGB at LOD 0
            // from table 0, byte 4928. Slot 154 alone is ambiguous. The
            // producer, resource and frame must still match on submission.
            // Intact, bump mapped, plain and cracked panes, then their
            // corresponding fire permutations.
            "5630e9f88a7bf24d" | "64412a62bd4c7374" | "0d5acb0d37ff8667" | "a98f6bc661ef42b0"
            | "273bb2989040a849" | "7495c34c8560f4aa" | "c037caa5abdff14f" | "8b5712eddfa43081"
            | "8aae0a02c6fa6a09" | "b999796548ccbcb1" | "b1f75fcb8397674f" | "c2c87ebee5108bd4"
            | "34221763629e531c" | "cd74f8686c08087b" | "df2d5d85824ab281" | "fd1077a882d40494"
            | "143c23d348172e18" | "434375508da892a6" | "70034096a9f70eae" | "94009e05b9c657d7"
            | "32708a79ebc91afe" | "205b9d931eb7d70a" | "ef71abfbafefb349" | "baef7c9540065d36" => {
                Some(Self::Glass)
            }
            _ => None,
        }
    }
}

struct Work {
    channel: Surface,
    images: gpu::Images,
    kernels: gpu::Kernels,
    full: [u32; 2],
    sdk: Mutex<Denoiser>,
}

impl Work {
    fn new(device: &ID3D12Device, full: [u32; 2], channel: Surface) -> Result<Self, String> {
        let kernels = gpu::Kernels::create(device, channel)?;
        let sdk = Mutex::new(Denoiser::create(device, channel.extent(full))?);
        let images = gpu::Images::create(device, full, channel).map_err(|e| e.to_string())?;
        Ok(Self {
            images,
            kernels,
            full,
            sdk,
            channel,
        })
    }

    fn denoise(
        &self,
        list: &ID3D12GraphicsCommandList,
        frame: u64,
        camera: &Camera,
        old: &Camera,
        reset: bool,
    ) -> u32 {
        let imgs = &self.images;
        let input = |index| ffx::resource(&imgs.inputs[index], ffx::STATE_COMPUTE_READ);
        let mut signal = Signal {
            header: Header::new(EFFECT | 0x48),
            input: input(4),
            output: ffx::resource(&imgs.filtered, ffx::STATE_UNORDERED_ACCESS),
            checkerboard_origin: 0,
        };
        let mut desc = Dispatch {
            header: Header::new(EFFECT | 0x41),
            list: list.as_raw(),
            linear_depth: input(0),
            motion: input(1),
            normals: input(2),
            specular_albedo: input(3),
            diffuse_albedo: Resource::NONE,
            motion_scale: [1.; 3],
            jitter: camera
                .jitter
                .map(|j| j * self.channel.extent(self.full)[0] as f32 / self.full[0] as f32),
            position_delta: camera.delta(old),
            view: camera.view,
            projection: camera.projection,
            bounds: [0.01, 10000.],
            render_size: self.channel.extent(self.full),
            frame: frame as u32,
            flags: NON_ENCODED_ALBEDO | if reset { RESET } else { 0 },
        };
        desc.header.next = &mut signal.header;
        let mut sdk = self.sdk.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: matching C layouts, on an open direct list. The list keeps
        // all inputs, outputs, descriptor heaps and context through retirement.
        let rc = unsafe { (sdk.api.dispatch)(&mut sdk.handle, &desc.header) };
        // The declared SDK output state was UAV, including when dispatch
        // declined to record. Restore the known state for the next frame.
        unsafe {
            list.ResourceBarrier(&[gpu::transition(
                &imgs.filtered,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        };
        rc
    }
}

/// A reset has no temporal evidence. Keep native lighting on that frame
/// while the provider seeds its history, then ease in over eight dispatches.
fn history_blend(previous: u8, reset: bool) -> (u8, f32) {
    const WARM: u8 = 8;
    let frames = if reset {
        0
    } else {
        previous.saturating_add(1).min(WARM)
    };
    let t = f32::from(frames) / f32::from(WARM);
    (frames, t * t * (3. - 2. * t))
}

impl Camera {
    fn continuous(&self, frame: u64, last: Option<(u64, Camera)>) -> bool {
        let Some((previous, old)) = last else {
            return false;
        };
        previous.checked_add(1) == Some(frame)
            && (0..2).all(|i| (self.projection[i][i] - old.projection[i][i]).abs() < 0.12)
            && (0..3).all(|axis| {
                (0..3)
                    .map(|i| self.view[i][axis] * old.view[i][axis])
                    .sum::<f32>()
                    > 0.88
            })
            && (0..3)
                .map(|i| (self.position[i] - old.position[i]).powi(2))
                .sum::<f32>()
                < 25.
    }
    fn delta(&self, old: &Camera) -> [f32; 3] {
        std::array::from_fn(|i| old.position[i] - self.position[i])
    }

    fn constants(&self, old: &Camera, full: [u32; 2]) -> [u32; 36] {
        let mut v = [0; 36];
        v[..2].copy_from_slice(&full);
        v[2..8].copy_from_slice(
            &[
                self.jitter[0],
                self.jitter[1],
                self.projection[0][0],
                self.projection[1][1],
                self.projection[2][2],
                self.projection[3][2],
            ]
            .map(f32::to_bits),
        );
        // Row-vector convention. Each axis takes current view space to
        // one component of the previous view. Keep the camera delta small.
        for (row, k) in [2, 0, 1].into_iter().enumerate() {
            for j in 0..3 {
                let dot = (0..3)
                    .map(|i| self.view[i][j] * old.view[i][k])
                    .sum::<f32>();
                v[8 + row * 4 + j] = dot.to_bits();
                v[24 + j * 4 + k] = self.view[k][j].to_bits();
            }
            v[11 + row * 4] = (-(0..3)
                .map(|i| self.delta(old)[i] * old.view[i][k])
                .sum::<f32>())
            .to_bits();
        }
        v[20] = old.projection[0][0].to_bits();
        v[21] = old.projection[1][1].to_bits();
        v[27] = old.jitter[0].to_bits();
        v[31] = old.jitter[1].to_bits();
        v
    }
}

#[cfg(test)]
mod tests;
