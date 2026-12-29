//! Optional AMD FSR Ray Regeneration. The denoiser is an independent
//! FidelityFX effect. It never replaces upscaling or enables frame generation.
//! ABI checked against the DX12 public headers in FidelityFX-SDK v2.4.0.
use crate::ffx::{self, Header, Resource};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

const EFFECT: u64 = 0x0005_0000;
const VERSION: u32 = (1 << 22) | (2 << 12) | 1;
const ID: u64 = 0x7456_0001_0040_2001;
const INDIRECT_SPECULAR: u32 = 1 << 5;
const RESET: u32 = 1;
const NON_ENCODED_ALBEDO: u32 = 2;

fn requested(value: Option<&str>) -> bool {
    value == Some("1")
}

use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

// Requested and effective states are separate. The menu thread never creates
// GPU objects or switches denoisers between two passes in the same frame.
struct Control {
    startup: bool,
    next: AtomicBool,
    active: AtomicBool,
}
impl Control {
    fn new(startup: bool) -> Self {
        Self {
            startup,
            next: AtomicBool::new(startup),
            active: AtomicBool::new(startup),
        }
    }
    fn ask(&self, choice: Option<bool>) {
        self.next
            .store(choice.unwrap_or(self.startup), Ordering::Release);
    }
    fn enabled(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }
    fn latch(&self) -> bool {
        let next = self.next.load(Ordering::Acquire);
        if next == self.enabled() {
            return false;
        }
        self.active.store(next, Ordering::Release);
        true
    }
}

static CONTROL: LazyLock<Control> = LazyLock::new(|| {
    Control::new(requested(
        std::env::var("VINT_RAY_REGENERATION").ok().as_deref(),
    ))
});
static LAST_BOUND: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static NO_PROVIDER: AtomicBool = AtomicBool::new(false);
static PRESSURE_PAUSED: AtomicBool = AtomicBool::new(false);
static UNSUPPORTED_VIEW: AtomicU64 = AtomicU64::new(0);

pub(crate) fn enabled() -> bool {
    CONTROL.enabled()
}

/// The default restores the launcher's choice. No device reset is needed.
pub fn ask(value: Option<bool>) {
    CONTROL.ask(value);
}

pub(crate) fn frame_boundary(frame: u64) {
    let changed = CONTROL.latch();
    let release = crate::cardmem::recovering();
    let pause_changed = PRESSURE_PAUSED.swap(release, Ordering::AcqRel) != release;
    if !changed && !pause_changed {
        return;
    }
    UNSUPPORTED_VIEW.store(0, Ordering::Relaxed);
    // Recovery releases private targets and the denoiser at a frame boundary.
    // Recorded lists hold their Work until retirement. Resume from native.
    for i in 0..3 {
        LAST_BOUND[i].store(0, Ordering::Relaxed);
        if let Some(state) = STATE[i].get() {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.open = None;
            guard.last = None;
            if release {
                guard.bindings.clear();
                guard.work = None;
            }
        }
        OUTPUT[i].lock().unwrap_or_else(|e| e.into_inner()).take();
    }
    tracing::info!(frame, enabled = enabled(), pressure_paused = release, "Ray Regeneration live change");
}

fn fallback_label(frame: u64, missing: bool, unsupported: u64) -> &'static str {
    if missing {
        "status.ray_missing"
    } else if unsupported != 0 && frame.saturating_sub(unsupported) <= 2 {
        "status.ray_unsupported"
    } else {
        "status.ray_waiting"
    }
}

/// Reflect what was actually bound, independently of the desired menu value.
pub fn status() -> String {
    use vint_core::i18n::text;
    let on = enabled();
    if CONTROL.next.load(Ordering::Acquire) != on {
        return text("status.picture_switching").into();
    }
    if !on || native() {
        return text("status.ray_game").into();
    }
    let frame = crate::queue::presented();
    let mut labels = Vec::new();
    for (i, name) in ["status.ray_opaque", "status.ray_water", "status.ray_glass"]
        .into_iter()
        .enumerate()
    {
        let last = LAST_BOUND[i].load(Ordering::Acquire);
        if last > 0 && frame.saturating_sub(last) <= 2 {
            labels.push(text(name));
        }
    }
    if labels.is_empty() {
        text(fallback_label(
            frame,
            NO_PROVIDER.load(Ordering::Relaxed),
            UNSUPPORTED_VIEW.load(Ordering::Relaxed),
        ))
        .into()
    } else {
        format!("FSR Ray Regeneration 1.2.1 ({})", labels.join(", "))
    }
}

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

/// `ffxConfigureDescGlobalDebug`, for one effect.
#[repr(C)]
struct GlobalDebug {
    header: Header,
    effect: u64,
    message: unsafe extern "C" fn(u32, *const u16),
    level: u32,
}

/// `ffxDispatchDescDenoiserDebugView`.
#[repr(C)]
struct DebugView {
    header: Header,
    output: Resource,
    size: [u32; 2],
    mode: u32,
    viewport: u32,
}

const ENABLE_DEBUGGING: u32 = 1;
const ENABLE_VALIDATION: u32 = 2;

/// How to create the denoiser. Only bench builds read the environment.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Setup {
    flags: u32,
    /// The SDK's own default if none.
    stability: Option<f32>,
}

impl Setup {
    fn parse(check: Option<&str>, stability: Option<&str>, view: u32, bench: bool) -> Self {
        let mut setup = Self { flags: 0, stability: Some(0.) };
        if bench {
            if requested(check) {
                setup.flags |= ENABLE_VALIDATION;
            }
            if view >= AMD_VIEW {
                setup.flags |= ENABLE_DEBUGGING;
            }
            if stability == Some("default") {
                setup.stability = None;
            } else if let Some(v) = stability.and_then(|v| v.parse::<f32>().ok())
                && (0. ..=1.).contains(&v)
            {
                setup.stability = Some(v);
            }
        }
        setup
    }

    fn requested(channel: Surface) -> Self {
        let var = |name| std::env::var(name).ok();
        let view = if channel == Surface::Opaque { beer_view() } else { 0 };
        Self::parse(
            var("VINT_RAY_CHECK").as_deref(),
            var("VINT_RAY_STABILITY").as_deref(),
            view,
            cfg!(feature = "bench"),
        )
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

impl Denoiser {
    fn create(size: [u32; 2], setup: Setup) -> Result<Self, String> {
        ffx::prepare().inspect_err(|_| NO_PROVIDER.store(true, Ordering::Relaxed))?;
        let api = ffx::api().ok_or("FidelityFX API unavailable")?;
        let mut backend = ffx::backend().ok_or("no DX12 backend")?;
        let provider = select(&ffx::versions(EFFECT)).ok_or_else(|| {
            NO_PROVIDER.store(true, Ordering::Relaxed);
            "no compatible Ray Regeneration 1.2.1 provider"
        })?;
        let mut version = ffx::OverrideVersion {
            header: Header::new(ffx::OVERRIDE_VERSION),
            version_id: provider,
        };
        backend.header.next = &mut version.header;
        if setup.flags & ENABLE_VALIDATION != 0 {
            let debug = GlobalDebug {
                header: Header::new(7), // FFX_API_CONFIGURE_DESC_TYPE_GLOBALDEBUG
                effect: EFFECT,
                message: crate::fsr::message,
                level: u32::MAX >> 4, // FFX_API_CONFIGURE_GLOBALDEBUG_LEVEL_VERBOSE
            };
            // SAFETY: a global setting takes no context. The callback is static.
            let rc = unsafe { (api.configure)(null_mut(), &debug.header) };
            if rc != ffx::OK {
                tracing::warn!("Ray Regeneration validation has no message output ({rc:#x})");
            }
        }
        let mut desc = Create {
            header: Header::new(EFFECT | 1),
            version: VERSION,
            max_size: size,
            signals: INDIRECT_SPECULAR,
            checkerboard: 0,
            flags: setup.flags,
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
        // With validation on, the provider refuses that query as malformed.
        const REFUSED: u32 = 6; // FFX_API_RETURN_ERROR_PARAMETER
        let answered =
            rc == ffx::OK || (rc == REFUSED && setup.flags & ENABLE_VALIDATION != 0);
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
        if let Some(stability) = setup.stability {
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
            ?setup,
            stability_default,
            "Ray Regeneration 1.2.1 provider {provider:#x} ready"
        );
        Ok(ctx)
    }
}

use crate::descriptor::View;
use crate::host::HostList;
use crate::object::This;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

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

#[derive(Clone, Copy)]
struct Tables([u64; 2]);
impl Tables {
    fn view(self, table: usize, entry: u64) -> Option<View> {
        let base = self.0[table];
        crate::descriptor::view(base.checked_add(entry * 32)?)
    }

    fn camera(self, full: [u32; 2], entry: u64) -> Option<Camera> {
        let View::Constant(at, 480) = self.view(1, entry)? else {
            return None;
        };
        let mut bytes = [0u8; 480];
        if !crate::host::read_title(at as *const u8, &mut bytes) {
            return None;
        }
        let data = std::array::from_fn(|i| {
            f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
        });
        Camera::decode(&data, full)
    }
}

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Each signal has its own SDK context, matching view and publication slot.
/// A scalar reflection setting never enables transmission or shadow processing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Surface {
    Opaque,
    Water,
    Glass,
}

// Keep the previous guided resolve available at both grid sizes, with the
// same rough-surface setting. Views 2 through 9 are bench inspections. From
// `AMD_VIEW` up come the SDK's own: its overview, then each viewport.
const BEER_BASELINE: u32 = 10;
const AMD_VIEW: u32 = 11;

fn beer_view() -> u32 {
    static VIEW: LazyLock<u32> = LazyLock::new(|| {
        parse_beer_view(std::env::var("VINT_RAY_VIEW").ok().as_deref(), cfg!(feature = "bench"))
    });
    *VIEW
}

fn parse_beer_view(value: Option<&str>, bench: bool) -> u32 {
    match value {
        Some("legacy") => 1,
        Some("native") if bench => 2,
        Some("raw") if bench => 3,
        Some("filtered") if bench => 4,
        Some("roughness") if bench => 5,
        Some("confidence") if bench => 6,
        Some("owner") if bench => 7,
        Some("distance") if bench => 8,
        Some("normal") if bench => 9,
        Some("baseline") => BEER_BASELINE,
        Some("amd") if bench => AMD_VIEW,
        Some(v) if bench => v
            .strip_prefix("amd-")
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|&n| n < 12) // FFX_API_DENOISER_DEBUG_VIEW_MAX_VIEWPORTS
            .map_or(0, |n| AMD_VIEW + 1 + n),
        _ => 0,
    }
}

fn beer_enabled() -> bool {
    static RAW: LazyLock<bool> =
        LazyLock::new(|| requested(std::env::var("VINT_RAY_RAW").ok().as_deref()));
    *RAW
}

fn beer_detail() -> bool {
    beer_enabled() && !matches!(beer_view(), 1 | BEER_BASELINE)
}

impl Surface {
    fn raw(self) -> bool {
        self == Self::Opaque && beer_enabled()
    }

    fn active(self) -> bool {
        static SCOPE: OnceLock<Option<String>> = OnceLock::new();
        let scope = SCOPE.get_or_init(|| std::env::var("VINT_RAY_SCOPE").ok());
        self.in_scope(scope.as_deref())
    }
    fn in_scope(self, scope: Option<&str>) -> bool {
        match scope {
            // Keep water opt-in until its motion and ripple detail are verified.
            None | Some("auto") => self != Self::Water,
            Some("all") => true,
            Some("opaque") => self == Self::Opaque,
            Some("water") => self == Self::Water,
            Some("glass") => self == Self::Glass,
            _ => false,
        }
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

    fn full_rate(self) -> bool {
        static FULL: LazyLock<bool> =
            LazyLock::new(|| requested(std::env::var("VINT_RAY_FULL").ok().as_deref()));
        self.raw() && *FULL && beer_view() != 1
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
    view: u32,
    sdk: Mutex<Denoiser>,
}

impl Work {
    fn new(full: [u32; 2], channel: Surface) -> Result<Self, String> {
        Self::with(full, channel, Setup::requested(channel), beer_view())
    }

    fn with(
        full: [u32; 2],
        channel: Surface,
        setup: Setup,
        view: u32,
    ) -> Result<Self, String> {
        let device = &crate::host::host().ok_or("host unavailable")?.device;
        let kernels = gpu::Kernels::create(device, channel)?;
        let sdk = Mutex::new(Denoiser::create(channel.extent(full), setup)?);
        let images = gpu::Images::create(device, full, channel, setup.flags & ENABLE_DEBUGGING != 0)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            images,
            kernels,
            full,
            view,
            sdk,
            channel,
        })
    }

    fn denoise(
        &self,
        list: &HostList,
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
            list: list.list.as_raw(),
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
        let mut debug = imgs.debug.as_ref().map(|output| {
            // SAFETY: a private image of this work, read last by an earlier resolve.
            unsafe { list.list.ResourceBarrier(&[crate::host::transition(
                output,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )]) };
            DebugView {
                header: Header::new(EFFECT | 0x42),
                output: ffx::resource(output, ffx::STATE_UNORDERED_ACCESS),
                size: self.full,
                mode: u32::from(self.view > AMD_VIEW),
                viewport: self.view.saturating_sub(AMD_VIEW + 1),
            }
        });
        if let Some(debug) = &mut debug {
            signal.header.next = &mut debug.header;
        }
        desc.header.next = &mut signal.header;
        let mut sdk = self.sdk.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: matching C layouts, on an open direct list. The list keeps
        // all inputs, outputs, descriptor heaps and context through retirement.
        let rc = unsafe { (sdk.api.dispatch)(&mut sdk.handle, &desc.header) };
        // The declared SDK output state was UAV, including when dispatch
        // declined to record. Restore the known state for the next frame.
        unsafe {
            list.list.ResourceBarrier(&[crate::host::transition(
                &imgs.filtered,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
            if let Some(output) = &imgs.debug {
                list.list.ResourceBarrier(&[crate::host::transition(
                    output,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                )]);
            }
        };
        rc
    }
}

// The recording mutex covers only one pass. Never wait for another
// sub-render worker. Missing, mismatched or out-of-order work falls back.
struct Open {
    list: u64,
    frame: u64,
    meta: usize,
    expected: Option<usize>,
    constants: [u32; 36],
    bindings: Arc<gpu::Bindings>,
}

// Keep a small pool per surface on the process's single host device.
// The cap limits idle allocations, never the number of lists in flight.
const CACHED_BINDINGS: usize = 8;

pub(crate) fn acquire_bindings<T, E>(
    pool: &mut Vec<Arc<T>>,
    create: impl FnOnce() -> Result<T, E>,
) -> Result<Arc<T>, E> {
    // Both the open pass and the recorded list hold a reference. The list
    // releases its copy only after retirement. Never rewrite a live heap.
    for entry in pool.iter_mut() {
        if Arc::get_mut(entry).is_some() {
            return Ok(Arc::clone(entry));
        }
    }
    let bindings = Arc::new(create()?);
    if pool.len() < CACHED_BINDINGS {
        pool.push(Arc::clone(&bindings));
    }
    Ok(bindings)
}

#[derive(Default)]
struct State {
    bindings: Vec<Arc<gpu::Bindings>>,
    work: Option<Arc<Work>>,
    last: Option<(u64, Camera)>,
    open: Option<Open>,
    unavailable: bool,
    history_frames: u8,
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

static STATE: [OnceLock<Mutex<State>>; 3] = [const { OnceLock::new() }; 3];

#[cfg(feature = "bench")]
mod audit;

#[derive(Clone)]
struct Published {
    #[cfg(feature = "bench")]
    consumers: Arc<AtomicU64>,
    frame: u64,
    source: usize,
    work: Arc<Work>,
}
static OUTPUT: [Mutex<Option<Published>>; 3] = [const { Mutex::new(None) }; 3];

#[cfg(feature = "bench")]
static NATIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Bench-only comparison control. It cannot turn on a disabled feature.
#[cfg(feature = "bench")]
pub fn compare_native(native: bool) {
    if enabled() && NATIVE.swap(native, Ordering::AcqRel) != native {
        tracing::info!(
            native,
            frame = crate::queue::presented(),
            "Ray Regeneration comparison requested"
        );
    }
}

fn native() -> bool {
    if PRESSURE_PAUSED.load(Ordering::Acquire) {
        return true;
    }
    #[cfg(feature = "bench")]
    return NATIVE.load(Ordering::Acquire);
    #[cfg(not(feature = "bench"))]
    false
}

fn fail(channel: Surface, why: &str) {
    UNSUPPORTED_VIEW.store(crate::queue::presented() + 1, Ordering::Relaxed);
    static N: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    let n = N[channel.index()].fetch_add(1, Ordering::Relaxed);
    if n < 5 || n.is_multiple_of(600) {
        tracing::warn!(
            ?channel,
            frame = crate::queue::presented() + 1,
            upscaler = ?crate::upscale::sizes(),
            why,
            "Ray Regeneration kept title lighting"
        );
    }
}

fn title_view(view: View, writes: bool, format: DXGI_FORMAT) -> Option<usize> {
    let resolved = crate::descriptor::host::placed_texture(&view);
    let (id, words) = match resolved.as_ref().unwrap_or(&view) {
        View::Shader(id, Some(d)) if !writes => (*id, d),
        View::Unordered(id, 0, Some(d)) if writes => (*id, d),
        _ => return None,
    };
    (id != 0 && words[0] == format.0 as u32 && words[1] == 4).then_some(id)
}

struct Input {
    id: usize,
    texture: Arc<crate::resource::HostTexture>,
    extent: [u32; 2],
}

impl Tables {
    fn image(self, table: usize, entry: u64, write: bool, format: DXGI_FORMAT) -> Option<Input> {
        let id = title_view(self.view(table, entry)?, write, format)?;
        let texture = crate::resource::host_copy_made(id as This)?;
        // SAFETY: held by the shared host resource.
        let d = unsafe { texture.texture.GetDesc() };
        let depth = matches!(
            (format, d.Format),
            (DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_TYPELESS)
                | (DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, DXGI_FORMAT_R32G8X24_TYPELESS)
        );
        if (!depth && d.Format != format)
            || d.MipLevels != 1
            || d.DepthOrArraySize != 1
            || d.SampleDesc.Count != 1
            || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            || d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
        {
            return None;
        }
        Some(Input {
            id,
            texture,
            extent: [d.Width.try_into().ok()?, d.Height],
        })
    }
    /// What a table entry holds, for the log.
    fn describe(self, table: usize, entry: u64) -> String {
        let Some(view) = self.view(table, entry) else {
            return "no view".into();
        };
        let resolved = crate::descriptor::host::placed_texture(&view);
        let (id, words) = match resolved.as_ref().unwrap_or(&view) {
            View::Shader(id, Some(d)) => (*id, d),
            View::Shader(_, None) => return "view without a description".into(),
            _ => return "not a shader view".into(),
        };
        let Some(texture) = crate::resource::host_copy_made(id as This) else {
            return format!("view {:?}, no host texture", &words[..2]);
        };
        // SAFETY: held by the shared host resource.
        let d = unsafe { texture.texture.GetDesc() };
        format!(
            "view {:?}, texture format {} {}x{} mips {} slices {} samples {} flags {:#x}",
            &words[..2],
            d.Format.0,
            d.Width,
            d.Height,
            d.MipLevels,
            d.DepthOrArraySize,
            d.SampleDesc.Count,
            d.Flags.0
        )
    }
    fn inputs(self) -> Option<[Input; 8]> {
        let s = [
            self.image(1, 8, false, DXGI_FORMAT_R11G11B10_FLOAT)?,
            self.image(1, 2, false, DXGI_FORMAT_R16G16_FLOAT)?,
            self.image(1, 4, false, DXGI_FORMAT_R32_UINT)?,
            self.image(1, 7, false, DXGI_FORMAT_R32_FLOAT)?,
            self.image(0, 66, false, DXGI_FORMAT_R16G16_FLOAT)?,
            self.image(1, 6, false, DXGI_FORMAT_B8G8R8A8_UNORM)?,
            self.image(0, 83, false, DXGI_FORMAT_R8G8B8A8_UNORM)?,
            self.image(0, 101, false, DXGI_FORMAT_R32_FLOAT)?,
        ];
        if !compatible(s[0].extent, s[4].extent, crate::upscale::sizes())
            || s[..4].iter().any(|x| x.extent != s[0].extent)
            || s[4..].iter().any(|x| x.extent != s[4].extent)
        {
            return None;
        }
        Some(s)
    }

    // The late passes consume both the unfiltered radiance and the ray
    // metadata. The two paths have distinct geometry and no dependency on
    // the opaque G-buffer behind the reflective surface. The last value tells
    // whether glass has the velocity and depth its title resolve reads.
    fn late(&self, channel: Surface) -> Option<(Vec<Input>, Input, Camera, bool)> {
        let (colour, target, packet) = match channel {
            Surface::Water => (13, 16, 19),
            Surface::Glass => (14, 17, 20),
            Surface::Opaque => return None,
        };
        let out = self.image(1, target, true, DXGI_FORMAT_R32_UINT)?;
        let full = out.extent;
        let mut inputs = vec![
            self.image(1, colour, false, DXGI_FORMAT_R11G11B10_FLOAT)?,
            self.image(1, 2, false, DXGI_FORMAT_R16G16_FLOAT)?,
            self.image(1, 6, false, DXGI_FORMAT_R32_UINT)?,
        ];
        if channel == Surface::Water {
            inputs.push(self.image(1, 4, false, DXGI_FORMAT_R32_FLOAT)?);
            inputs.push(self.image(1, 12, false, DXGI_FORMAT_R8G8B8A8_UNORM)?);
        } else {
            inputs.push(self.image(0, 117, false, DXGI_FORMAT_R32G32_UINT)?);
        }
        if !compatible(inputs[0].extent, full, crate::upscale::sizes())
            || inputs[1..3].iter().any(|v| v.extent != inputs[0].extent)
            || inputs[3..].iter().any(|v| v.extent != full)
        {
            return None;
        }
        let mut moving = false;
        if channel == Surface::Glass {
            // This depth shares its texture with stencil, unlike water's.
            let behind =
                [(66, DXGI_FORMAT_R16G16_FLOAT), (94, DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS)]
                    .map(|(entry, format)| self.image(0, entry, false, format));
            moving = behind.iter().all(|v| v.as_ref().is_some_and(|v| v.extent == full));
            if !moving {
                static SEEN: std::sync::Once = std::sync::Once::new();
                SEEN.call_once(|| {
                    tracing::info!(
                        ?full,
                        velocity = self.describe(0, 66),
                        depth = self.describe(0, 94),
                        "Ray Regeneration glass follows the camera only"
                    );
                });
            }
            for found in behind {
                // Keep every declared slot valid. The shader reads neither
                // substitute, as the flag keeps it to camera motion.
                let input = found.filter(|_| moving).unwrap_or_else(|| Input {
                    id: inputs[0].id,
                    texture: inputs[0].texture.clone(),
                    extent: inputs[0].extent,
                });
                inputs.push(input);
            }
        }
        Some((inputs, out, self.camera(full, packet)?, moving))
    }
}

impl State {
    fn start(&mut self, list: &HostList, channel: Surface, t: Tables, frame: u64) -> bool {
        if self.open.take().is_some() {
            self.last = None;
        }
        if self.unavailable || native() {
            self.last = None;
            return false;
        }
        let (src, packet, target, moving) = if channel == Surface::Opaque {
            let Some(src) = t.inputs() else {
                fail(channel, "unrecognised input footprint");
                return false;
            };
            let Some(camera) = t.camera(src[4].extent, 11) else {
                fail(channel, "unrecognised camera");
                return false;
            };
            (Vec::from(src), camera, None, false)
        } else {
            let Some((src, out, camera, moving)) = t.late(channel) else {
                fail(channel, "unrecognised reflection resolve");
                return false;
            };
            (src, camera, Some(out), moving)
        };
        let full = src[0].extent.map(|v| 2 * v);
        if self.work.as_ref().is_none_or(|w| w.full != full) {
            match Work::new(full, channel) {
                Ok(w) => {
                    // Cached private views belong to exactly one set of images.
                    // In-flight lists keep the old heaps and images alive together.
                    self.bindings.clear();
                    self.work = Some(Arc::new(w));
                    self.last = None;
                }
                Err(s) => {
                    self.unavailable = true;
                    fail(channel, &s);
                    return false;
                }
            }
        }
        let work = self.work.as_ref().unwrap();
        let reset = !packet.continuous(frame, self.last);
        let old = if reset { packet } else { self.last.unwrap().1 };
        let Some(host) = crate::host::host() else {
            return false;
        };
        let Ok(bindings) = acquire_bindings(&mut self.bindings, || {
            gpu::Bindings::new(&host.device, &work.images)
        }) else {
            fail(channel, "adapter heap");
            return false;
        };
        let meta = src[2].id;
        let (frames, blend) = history_blend(self.history_frames, reset);
        let mut constants = packet.constants(&old, full);
        constants[22] = blend.to_bits();
        constants[23] = match channel {
            Surface::Opaque => work.view,
            Surface::Water => 0,
            Surface::Glass => moving.into(),
        };
        let source = src.iter().map(|s| &s.texture.texture).collect::<Vec<_>>();
        bindings.prepare(list, &work.kernels, &work.images, &constants, &source);
        list.hold(Box::new((work.clone(), bindings.clone(), src)));
        let rc = work.denoise(list, frame, &packet, &old, reset);
        if rc == ffx::OK {
            let open = Open {
                list: list.id(),
                frame,
                meta,
                expected: None,
                constants,
                bindings,
            };
            self.last = Some((frame, packet));
            self.history_frames = frames;
            if reset || frame.is_multiple_of(120) {
                tracing::info!(
                    ?channel,
                    frame,
                    reset,
                    ?full,
                    beer_raw = channel.raw(),
                    beer_detail = beer_detail(),
                    beer_full = channel.full_rate(),
                    beer_rough = channel.raw() && rough_enabled(),
                    beer_view = work.view,
                    object_motion = channel == Surface::Opaque || moving,
                    "Ray Regeneration recorded indirect specular"
                );
            }
            // Water and glass write the consumer texture in the same
            // temporal pass. Opaque needs the later history update.
            if let Some(output) = target {
                Self::publish(work, list, open, output);
            } else {
                self.open = Some(open);
            }
        } else {
            self.last = None;
            self.unavailable = true;
            fail(channel, &format!("dispatch returned {rc:#x}"));
        }
        true
    }

    fn finish(&mut self, list: &HostList, t: Tables, frame: u64, pass: Trace) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        if open.frame != frame || list.id() != open.list {
            return false;
        }
        if pass == Trace::Temporal {
            let matches = t
                .view(1, 6)
                .and_then(|v| title_view(v, false, DXGI_FORMAT_R32_UINT))
                == Some(open.meta);
            if matches {
                open.expected = t
                    .view(1, 16)
                    .and_then(|v| title_view(v, true, DXGI_FORMAT_R32_UINT));
            }
            return false;
        }
        let open = self.open.take().unwrap();
        let Some(output) = t.image(1, 5, true, DXGI_FORMAT_R32_UINT) else {
            self.last = None;
            fail(Surface::Opaque, "history view");
            return false;
        };
        let work = self.work.as_ref().unwrap();
        if open.expected != Some(output.id) || output.extent != work.full {
            self.last = None;
            fail(Surface::Opaque, "unrelated history or view");
            return false;
        }
        Self::publish(work, list, open, output);
        true
    }

    fn publish(work: &Arc<Work>, list: &HostList, open: Open, output: Input) {
        let frame = open.frame;
        let channel = work.channel;
        // Only read the native result. Restore the original UAV layout before
        // the title's following barriers and keep every history surface intact.
        crate::barriers::title_transition(list, output.id, u32::MAX, 8, 64);
        open.bindings.resolve(
            list,
            &work.kernels,
            &work.images,
            &open.constants,
            &output.texture.texture,
        );
        crate::barriers::title_transition(list, output.id, u32::MAX, 64, 8);
        list.hold(Box::new(output.texture));
        #[cfg(feature = "bench")]
        let consumers = Arc::new(AtomicU64::new(0));
        #[cfg(feature = "bench")]
        audit::copy(list, work, frame, consumers.clone());
        let ready = Published {
            frame,
            source: output.id,
            work: work.clone(),
            #[cfg(feature = "bench")]
            consumers,
        };
        if channel == Surface::Glass {
            list.defer_host(move || {
                *OUTPUT[channel.index()]
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(ready.clone());
            });
        } else {
            *OUTPUT[channel.index()]
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(ready);
        }
        if frame.is_multiple_of(120) {
            tracing::info!(
                ?channel,
                frame,
                "Ray Regeneration lighting texture prepared"
            );
        }
    }
}

pub(crate) fn after(list: &HostList, key: &str, tables: [u64; 2]) -> bool {
    let (channel, pass) = if let Some(p) = Trace::from_key(key) {
        (Surface::Opaque, p)
    } else if let Some(channel) = Surface::from_resolve(key) {
        (channel, Trace::Spatial)
    } else {
        return false;
    };
    if !channel.active() {
        return false;
    }
    if list.kind == crate::allocators::COMPUTE {
        fail(channel, "non-graphics queue");
        return false;
    }
    let frame = crate::queue::presented() + 1;
    let mut state = STATE[channel.index()]
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let t = Tables(tables);
    if pass == Trace::Spatial {
        state.start(list, channel, t, frame)
    } else {
        state.finish(list, t, frame, pass)
    }
}

pub(crate) fn lighting(p: &crate::pipeline::host::HostPipeline, key: &str) -> Option<Surface> {
    if !enabled() {
        return None;
    }
    let channel = if let Some(channel) = Surface::from_pixel(key) {
        channel
    } else if p.stages.iter().any(|stage| {
        stage.shader.stage == "vertex"
            && matches!(
                stage.shader.hash.as_str(),
                "25ebc92075b62822" | "1d7b30217b395cd8" | "72c739b61097456d"
            )
    }) {
        Surface::Opaque
    } else {
        return None;
    };
    channel.active().then_some(channel)
}

fn can_bind(frame: u64, id: usize, published_frame: u64, published_id: usize) -> bool {
    id != 0 && frame == published_frame && id == published_id
}

/// The glass mesh list can be *recorded* before its producer. Start with
/// a fully valid SRV for the native result in this list's private slot.
/// Only retarget the slot if submission has actually reached the matching
/// reflection producer. No shared descriptor or GPU-visible in-flight
/// descriptor is changed. Retain the producer through the consumer fence.
pub(crate) fn defer_glass(
    list: &HostList,
    table: u64,
    host: &crate::descriptor::host::HostHeap,
    slot: u32,
) -> Option<()> {
    let channel = Surface::Glass;
    let frame = crate::queue::presented() + 1;
    if native() {
        return None;
    }
    let view = crate::descriptor::view(table.checked_add(channel.entry() as u64 * 32)?)?;
    let id = title_view(view.clone(), false, DXGI_FORMAT_R9G9B9E5_SHAREDEXP)?;
    let device = crate::host::host()?.device.clone();
    let original = host.make_held(slot, &view)?;
    let target = host.cpu(slot);
    let held = Arc::new(OnceLock::<Option<Arc<Work>>>::new());
    list.hold(Box::new((original, held.clone())));
    list.defer_host(move || {
        held.get_or_init(|| {
            let guard = OUTPUT[channel.index()]
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let current = guard.as_ref()?;
            if !can_bind(frame, id, current.frame, current.source) {
                return None;
            }
            // SAFETY: target is an otherwise unused dynamic slot from the
            // consumer list, filled once before the list's first execution.
            unsafe { device.CreateShaderResourceView(&current.work.images.colour, None, target) };
            crate::shows::wrote(
                target,
                Some(&current.work.images.colour),
                "as a deferred glass view",
            );
            #[cfg(feature = "bench")]
            current.consumers.fetch_add(1, Ordering::Release);
            mark_consumer(channel);
            Some(current.work.clone())
        });
    });
    Some(())
}

pub(crate) fn surface(list: &HostList, table: u64, channel: Surface) -> Option<ID3D12Resource> {
    let frame = crate::queue::presented() + 1;
    let id = title_view(
        crate::descriptor::view(table.checked_add(channel.entry() as u64 * 32)?)?,
        false,
        DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
    )?;
    let guard = OUTPUT[channel.index()]
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let current = guard.as_ref()?;
    if !can_bind(frame, id, current.frame, current.source) {
        return None;
    }
    #[cfg(feature = "bench")]
    current.consumers.fetch_add(1, Ordering::Release);
    list.hold(Box::new(current.work.clone()));
    Some(current.work.images.colour.clone())
}

pub(crate) fn mark_consumer(channel: Surface) {
    let frame = crate::queue::presented() + 1;
    let old = LAST_BOUND[channel.index()].swap(frame, Ordering::Relaxed);
    if frame != old && (old + 1 != frame || frame.is_multiple_of(120)) {
        tracing::info!(?channel, frame, "Ray Regeneration bound to lighting");
    }
}

pub(crate) mod gpu;

fn rough_enabled() -> bool {
    static ROUGH: LazyLock<bool> =
        LazyLock::new(|| requested(std::env::var("VINT_RAY_ROUGH").ok().as_deref()));
    *ROUGH && matches!(beer_view(), 0 | BEER_BASELINE)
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
#[path = "ray_regeneration/denoiser_tests.rs"]
mod denoiser_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn only_reuse_bindings_after_the_open_pass_and_list_release_them() {
        let mut pool = Vec::new();
        let open = acquire_bindings(&mut pool, || Ok::<_, ()>(1)).unwrap();
        let list = open.clone();
        drop(open);
        let active = acquire_bindings(&mut pool, || Ok::<_, ()>(2)).unwrap();
        assert_eq!((*list, *active), (1, 2));
        assert!(!Arc::ptr_eq(&list, &active));
        assert_eq!(acquire_bindings(&mut pool, || Err(3)), Err(3));
        drop(list);
        let retired = acquire_bindings(&mut pool, || Err(4)).unwrap();
        assert_eq!(*retired, 1);
        assert_eq!(*active, 2);
    }

    #[test]
    fn transient_list_pressure_does_not_expand_the_idle_binding_cache() {
        let mut pool = Vec::new();
        let live: Vec<_> = (0..CACHED_BINDINGS + 3)
            .map(|i| acquire_bindings(&mut pool, || Ok::<_, ()>(i)).unwrap())
            .collect();
        for (i, item) in live.iter().enumerate() {
            assert_eq!(**item, i);
        }
        drop(live);
        assert_eq!(pool.len(), CACHED_BINDINGS);
        for _ in 0..512 {
            let item = acquire_bindings(&mut pool, || Err(())).unwrap();
            assert!(*item < CACHED_BINDINGS);
        }
    }

    #[test]
    fn live_requests_are_applied_once_at_frame_boundaries_and_default_restores_startup() {
        for initial in [false, true] {
            let controls = Control::new(initial);
            assert_eq!(controls.enabled(), initial);
            controls.ask(Some(!initial));
            assert_eq!(controls.enabled(), initial);
            assert!(controls.latch());
            assert_eq!(controls.enabled(), !initial);
            assert!(!controls.latch());
            controls.ask(None);
            assert!(controls.latch());
            assert_eq!(controls.enabled(), initial);
            controls.ask(Some(false));
            controls.ask(Some(true));
            controls.latch();
            assert!(controls.enabled());
        }
    }

    #[test]
    fn late_glass_requires_a_matching_producer_and_resource() {
        assert!(can_bind(82, 41, 82, 41));
        assert!(!can_bind(82, 41, 81, 41));
        assert!(!can_bind(82, 41, 82, 42));
        assert!(!can_bind(82, 0, 82, 0));
        for shader in [
            "0d5acb0d37ff8667",
            "7495c34c8560f4aa",
            "b1f75fcb8397674f",
            "baef7c9540065d36",
        ] {
            assert_eq!(Surface::from_pixel(shader), Some(Surface::Glass));
        }
        // Unrelated pixel programs also declare an SRV at 0.154.
        for shader in ["6695d7f5e3f6d351", "f9e9c02768cf99f4", "5482212e91c4288c"] {
            assert_eq!(Surface::from_pixel(shader), None);
        }
    }

    #[test]
    fn extra_signals_are_independent_and_do_not_admit_shadow_or_transmission() {
        use Surface::*;
        for (channel, key, shader, slot, ray) in [
            (
                Water,
                "9a33a94e28209a2f",
                "2de553a08b3f5873",
                58,
                [856, 480],
            ),
            (
                Glass,
                "34992f2b65a789a5",
                "5630e9f88a7bf24d",
                154,
                [428, 240],
            ),
        ] {
            assert_eq!(Surface::from_resolve(key), Some(channel));
            assert_eq!(Surface::from_pixel(shader), Some(channel));
            assert_eq!(channel.entry(), slot);
            assert_eq!(channel.extent([1712, 960]), ray);
            assert_ne!(channel.index(), Opaque.index());
            assert_ne!(channel.entry(), Opaque.entry());
        }
        assert_ne!(Water.index(), Glass.index());
        assert_eq!(Opaque.entry(), 57);
        assert!(!Water.in_scope(None) && Glass.in_scope(None) && Opaque.in_scope(None));
        assert!(Water.in_scope(Some("all")) && Glass.in_scope(Some("all")));
        assert!(Water.in_scope(Some("water")) && !Opaque.in_scope(Some("water")));
        assert!(Opaque.in_scope(Some("opaque")) && !Water.in_scope(Some("opaque")));
        assert!(Glass.in_scope(Some("glass")) && !Glass.in_scope(Some("transmission")));
        assert_eq!(Glass.extent([2560, 1440]), [640, 360]);
        for hash in [
            "0ea6fac38d096770",
            "a1b20bc47e3c9597",
            "559fb027c6d5b1db",
            "9a33a94e",
            "5630e9f88a7bf24d0",
        ] {
            assert_eq!(Surface::from_resolve(hash), None);
            assert_eq!(Surface::from_pixel(hash), None);
        }
    }

    #[test]
    fn projected_motion_preserves_translation_and_unjittered_focal_lengths() {
        let mut a = Camera {
            view: [[0.; 4]; 4],
            projection: [[0.; 4]; 4],
            position: [1., 0., 0.],
            jitter: [0.; 2],
        };
        for i in 0..4 {
            a.view[i][i] = 1.;
        }
        a.projection[0][0] = 1.2;
        a.projection[1][1] = 2.4;
        let mut b = a;
        b.position = [1.1, 0.1, 0.2];
        b.jitter = [0.4, -0.15];
        let data = b.constants(&a, [1712, 960]).map(f32::from_bits);
        assert_eq!(&data[12..15], &[1., 0., 0.]);
        assert_eq!(&data[16..19], &[0., 1., 0.]);
        assert!((data[15] - 0.1).abs() < 1e-6 && (data[19] - 0.1).abs() < 1e-6);
        assert_eq!(&data[20..22], &[1.2, 2.4]);
        assert_eq!(data[11], 0.2);
        assert_eq!([data[24], data[29], data[34]], [1.; 3]);
    }

    #[test]
    fn camera_packet_is_row_major_with_negative_view_z_and_pixel_jitter() {
        let mut data = [0f32; 120];
        data[0] = 1.0;
        data[5] = 1.0;
        data[10] = 1.0;
        data[15] = 1.0;
        data[16] = 1.05;
        data[21] = 2.0;
        data[24] = -0.5 / 1712.0;
        data[25] = -0.25 / 960.0;
        data[26] = 0.000005;
        data[27] = -1.0;
        data[30] = 0.05;
        data[48] = 2.0;
        data[49] = -1.0;
        let camera = Camera::decode(&data, [1712, 960]).unwrap();
        assert_eq!(camera.position, [-2., 1., 0.]);
        assert!((camera.jitter[0] - 0.25).abs() < 1e-6 && (camera.jitter[1] + 0.125).abs() < 1e-6);
        assert_eq!(camera.projection[2][..2], [0.0, 0.0]);
        assert_eq!(camera.projection[2][3], -1.0);
        assert_eq!(camera.projection[3][2], 0.05);
        let mut invalid = data;
        invalid[4] = 1.0;
        invalid[5] = 0.0;
        assert!(Camera::decode(&invalid, [1712, 960]).is_none());
        data[24] = f32::NAN;
        assert!(Camera::decode(&data, [1712, 960]).is_none());
        data[24] = 0.0;
        data[27] = 1.0;
        assert!(Camera::decode(&data, [1712, 960]).is_none());
    }

    #[test]
    fn only_the_opaque_variant_and_a_verified_layout_attach() {
        assert!(Trace::from_key("ff6fdf23ce0b9048").is_some());
        assert!(Trace::from_key("71883e40620a567a").is_some());
        assert!(Trace::from_key("6fad2980c2774c90").is_some());
        for hash in ["ff6fdf23", "ff6fdf23ce0b9048-", "9999999999999999"] {
            assert!(Trace::from_key(hash).is_none());
        }
        assert!(compatible([856, 480], [1712, 960], [0; 4]));
        assert!(compatible([1280, 720], [2560, 1440], [0; 4]));
        assert!(!compatible([856, 480], [2560, 1440], [0; 4]));
        assert!(!compatible([0, 0], [0, 0], [0; 4]));
    }

    #[test]
    fn accepts_the_main_grid_at_all_five_1440p_presets() {
        for dispatch @ [w, h, _, _] in [
            [2560, 1440, 2560, 1440],
            [1712, 960, 2560, 1440],
            [1504, 848, 2560, 1440],
            [1280, 720, 2560, 1440],
            [848, 480, 2560, 1440],
            [1920, 1088, 2560, 1440],
            [1280, 720, 1920, 1080],
            [1920, 1072, 1920, 1080],
            [2560, 1440, 3840, 2160],
        ] {
            assert!(compatible([w / 2, h / 2], [w, h], dispatch));
        }
    }

    #[test]
    fn rejects_auxiliary_and_malformed_views_even_with_half_rate_rays() {
        let monitor = [1920, 1088, 2560, 1440];
        assert!(!compatible([960, 544], [1920, 1088], [0; 4]));
        assert!(!compatible([480, 272], [960, 544], monitor));
        assert!(!compatible([856, 480], [1712, 960], monitor));
        assert!(!compatible([960, 540], [1920, 1088], monitor));
        for bad @ [w, h, _, _] in [
            [1920, 1088, 1920, 1080],
            [1920, 1088, 2560, 1080],
            [1920, 1080, 2560, 1440],
            [1024, 1024, 2560, 1440],
            [1920, 1088, 0, 0],
            [u32::MAX; 4],
        ] {
            assert!(!compatible([w / 2, h / 2], [w, h], bad));
        }
    }

    #[test]
    fn fallback_explains_provider_failures_and_recent_unsupported_views() {
        assert_eq!(fallback_label(19, true, 0), "status.ray_missing");
        assert_eq!(fallback_label(19, false, 19), "status.ray_unsupported");
        assert_eq!(fallback_label(19, false, 17), "status.ray_unsupported");
        assert_eq!(fallback_label(19, false, 12), "status.ray_waiting");
        assert_eq!(fallback_label(1, false, 0), "status.ray_waiting");
    }

    #[test]
    fn beer_inspection_requires_bench_but_legacy_control_is_always_available() {
        for bench in [true, false] {
            assert_eq!(parse_beer_view(None, bench), 0);
            assert_eq!(parse_beer_view(Some("legacy"), bench), 1);
            assert_eq!(parse_beer_view(Some("baseline"), bench), 10);
            assert_eq!(parse_beer_view(Some("typo"), bench), 0);
            for (i, name) in [
                "native", "raw", "filtered", "roughness", "confidence", "owner", "distance", "normal",
            ].iter().enumerate() {
                assert_eq!(parse_beer_view(Some(name), bench), if bench { i as u32 + 2 } else { 0 });
            }
        }
    }

    #[test]
    fn full_reconstruction_changes_only_opaque_and_passes_previous_jitter() {
        let size = [1712, 960];
        assert_eq!(Surface::Opaque.grid(size, false), [856, 480]);
        assert_eq!(Surface::Opaque.grid(size, true), size);
        assert_eq!(Surface::Water.grid(size, true), [856, 480]);
        assert_eq!(Surface::Glass.grid(size, true), [428, 240]);
        let old = Camera { view: [[0.; 4]; 4], projection: [[0.; 4]; 4],
            position: [0.; 3], jitter: [0.375, -0.125] };
        let current = Camera { jitter: [-0.25, 0.5], ..old };
        let c = current.constants(&old, size).map(f32::from_bits);
        assert_eq!([c[27], c[31]], old.jitter);
        assert_eq!([c[2], c[3]], current.jitter);
    }

    #[test]
    fn both_adapter_shaders_compile_with_the_runtime_compiler() {
        for resolve in [false, true] {
            for full in [false, true] {
                for rough in [false, true] {
                    for detail in [false, true] {
                        let beer = gpu::Beer { raw: true, full, rough, detail };
                        gpu::variant_shader(resolve, Surface::Opaque, beer)
                            .expect("Beer shader");
                    }
                }
            }
            for channel in [Surface::Water, Surface::Glass] {
                let beer = gpu::Beer { detail: true, ..Default::default() };
                gpu::variant_shader(resolve, channel, beer)
                    .expect("Beer transparent shader");
            }
            for channel in [Surface::Opaque, Surface::Water, Surface::Glass] {
                if let Err(e) = gpu::variant_shader(resolve, channel, gpu::Beer::default()) {
                    panic!("{channel:?}, resolve={resolve}: {e}");
                }
            }
        }
    }

    #[test]
    fn history_starts_native_and_recovers_after_each_reset() {
        assert_eq!(history_blend(8, true), (0, 0.));
        let mut age = 0;
        let mut previous = 0.;
        for _ in 0..8 {
            let (next, weight) = history_blend(age, false);
            assert!(weight > previous && weight <= 1.);
            (age, previous) = (next, weight);
        }
        assert_eq!((age, previous), (8, 1.));
        assert_eq!(history_blend(8, false), (8, 1.));
        assert_eq!(history_blend(2, true), (0, 0.));
    }

    #[test]
    fn discontinuities_discard_history() {
        let mut a = Camera {
            view: [[0.; 4]; 4],
            projection: [[0.; 4]; 4],
            position: [1., 0., 0.],
            jitter: [0.; 2],
        };
        for i in 0..4 {
            a.view[i][i] = 1.;
        }
        let mut b = a;
        b.position[0] = 1.1;
        assert!(b.continuous(8, Some((7, a))));
        assert!(!b.continuous(10, Some((7, a))));
        assert!(!b.continuous(8, None));
        b.position[0] = 91.;
        assert!(!b.continuous(8, Some((7, a))));
        b = a;
        b.view[2][2] = -1.;
        assert!(!b.continuous(8, Some((7, a))));
        b = a;
        b.view[0][0] = -1.;
        b.view[1][1] = -1.;
        assert!(!b.continuous(8, Some((7, a))));
        b = a;
        b.projection[1][1] = 0.3;
        assert!(!b.continuous(8, Some((7, a))));
    }

    #[test]
    fn dx12_denoiser_layout_matches_sdk_2_4_0() {
        assert_eq!(size_of::<Create>(), 40);
        assert_eq!(size_of::<Signal>(), 120);
        assert_eq!(size_of::<DefaultValue>(), 40);
        assert_eq!(size_of::<ConfigureValue>(), 40);
        assert_eq!(offset_of!(ConfigureValue, data), 32);
        let level = 0.0;
        let setting = ConfigureValue::stability(&level);
        assert_eq!(setting.header.kind, 0x50021);
        assert_eq!(setting.key, 2);
        assert_eq!(setting.count, 1);
        assert_eq!(setting.data, &level as *const f32);
        assert_eq!(size_of::<GlobalDebug>(), 40);
        assert_eq!(size_of::<DebugView>(), 80);
        assert_eq!(offset_of!(DebugView, size), 64);
        assert_eq!(size_of::<Dispatch>(), 448);
        assert_eq!(offset_of!(Dispatch, linear_depth), 24);
        assert_eq!(offset_of!(Dispatch, normals), 120);
        assert_eq!(offset_of!(Dispatch, specular_albedo), 168);
        assert_eq!(offset_of!(Dispatch, motion_scale), 264);
        assert_eq!(offset_of!(Dispatch, view), 296);
        assert_eq!(offset_of!(Dispatch, projection), 360);
        assert_eq!(offset_of!(Dispatch, bounds), 424);
        assert_eq!(offset_of!(Dispatch, render_size), 432);
        assert_eq!(offset_of!(Dispatch, flags), 444);
    }

    #[test]
    fn only_bench_builds_take_sdk_diagnostics() {
        let normal = Setup { flags: 0, stability: Some(0.) };
        let view = parse_beer_view(Some("amd-11"), true);
        assert_eq!(view, AMD_VIEW + 12);
        assert_eq!(parse_beer_view(Some("amd"), true), AMD_VIEW);
        for bad in ["amd-12", "amd-", "amd-x", "other"] {
            assert_eq!(parse_beer_view(Some(bad), true), 0);
        }
        assert_eq!(parse_beer_view(Some("amd-1"), false), 0);
        assert_eq!(Setup::parse(Some("1"), Some("0.5"), view, false), normal);
        assert_eq!(Setup::parse(None, None, 0, true), normal);
        let all = Setup::parse(Some("1"), Some("0.5"), view, true);
        assert_eq!(all, Setup { flags: 3, stability: Some(0.5) });
        assert_eq!(Setup::parse(None, Some("default"), 0, true).stability, None);
        for bad in ["-1", "NaN", "2", ""] {
            assert_eq!(Setup::parse(None, Some(bad), 0, true), normal);
        }
    }

    #[test]
    fn off_for_absent_or_unknown_settings() {
        for value in [None, Some(""), Some("0"), Some("True"), Some("1 ")] {
            assert!(!requested(value));
        }
        assert!(requested(Some("1")));
    }

    #[test]
    fn only_the_validated_specular_provider_is_admitted() {
        let known = (
            0x7456_0001_0040_2001,
            "FSR Ray Regeneration - 1.2.1".to_owned(),
        );
        assert_eq!(select(&[]), None);
        assert_eq!(select(&[(known.0, "?".into())]), None);
        assert_eq!(select(&[(0, known.1.clone())]), None);
        assert_eq!(
            select(&[(17, "other".into()), known.clone()]),
            Some(known.0)
        );
        assert!(valid_default(65504.0));
        for invalid in [0.0, f32::NAN, f32::INFINITY, -1.0] {
            assert!(!valid_default(invalid));
        }
    }
}
