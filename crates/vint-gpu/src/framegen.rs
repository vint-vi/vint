//! AMD FSR frame generation (`crate::fsrfg`) between the title's presented
//! frames. Whether a frame is generated to each of the title's (2x) is
//! asked for at any time ([`ask`], [`ask_line`], from the layer's settings:
//! at the start and from its menu), where AMD's runtime offers it
//! ([`offered`]); off until asked. The layer's answer to the title's
//! upscaler dispatch gives it its inputs, and gives them to Intel's XeSS
//! frame generation ([`crate::xefg`]) in its place.
//!
//! The context is made and driven through AMD's runtime ([`crate::ffx`]).
//! It needs three things of each of the title's frames:
//!
//! - its depth and motion vectors, which the title names in its upscaler
//!   dispatch and may write again before its present: `dispatched` copies
//!   them, in the title's list where the dispatch stands, into textures of
//!   ours;
//! - its camera, read from the title's viewport record at the same point
//!   (through what `apps/vint` set with [`set_camera_source`]);
//! - its final picture, which is what the title presents: `present`.
//!
//! The title records a frame's dispatch, submits its lists and presents on
//! different threads, and it records the next frame while this one is still
//! to be presented; so what `dispatched` gathers waits by title list until
//! that list is submitted (`submitted`, on the thread that also presents).
//!
//! On eligible Smooth FSR 2x launches, [`crate::fsrfg::swapchain`] uses
//! an AMD swap chain. VINT prepares generation and composes the original.
//! The SDK interpolates during Present, with the scene before composition
//! as a UI-free reference, and schedules both flips.
//!
//! On the manual path the frames between the last picture and this one are
//! generated on a list of ours and the first is shown at once; the others
//! and the title's own picture, kept in a texture of ours, are shown at
//! even steps of the title's frame time by a thread of ours (`pacer`).
//! With manual Smooth pacing, FSR 2x buffers both pictures
//! and applies backpressure before reusing either of two texture sets.
//!
//! Where the title presents more planes than its picture (`crate::planes`:
//! its interface, of another size), frames are generated from the picture
//! alone, at its own size. The other planes are copied into textures of
//! ours at the present, since the title draws into its own again before
//! the last of the frame's pictures is shown, and every picture shown is
//! drawn over the window with those copies blended over it: the generated
//! ones carry the interface of the frame they lead up to, and no interface
//! goes through the generation.
//!
//! A count asked for is taken at the title's next present (`switch`),
//! the one point where nothing of ours is between two of its frames but
//! what still waits to be shown of the last, which every present catches
//! up with:
//!
//! - on: the presenting side (`Presenting`) is made there and the pacer
//!   started; inputs gathered before are let go, so the first frame
//!   generated to is one whose dispatch was copied after; the feature is
//!   made at the first frame with inputs;
//! - off: what waits of the last frame is caught up with, our lists are
//!   waited for, and the presenting side, the feature, our pictures and
//!   input copies are released; the title's presents go the plain way, as
//!   in a run that never had frame generation.
//!
//! Generation given up after failures (`give_up`) goes off at the next
//! present and stays off: a count asked of it later is not taken, and
//! [`offered`] says why. A context the runtime refuses to make is not asked
//! of it again for the same picture, render size and flags; the title's
//! frames are presented as they are meanwhile.

mod reserve;
pub use reserve::{ask_reserve, reserve_status};
mod retirement;
pub(crate) mod smooth;
pub(crate) mod telemetry;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, ID3D12CommandAllocator,
    ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;

use crate::host::{Host, HostList, transition};
use crate::object::This;

/// The state our input copies are in between the lists that use them.
const INPUT_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// The state our pictures (the kept frame and the generated ones) are in
/// between the lists that use them: the two they are shown from, a copy
/// where a picture has the window's size and nothing lies over it, a draw
/// where not.
const PICTURE_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(
    D3D12_RESOURCE_STATE_COPY_SOURCE.0 | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0,
);

/// With no manual outputs the proxy owns interpolation. Leave its
/// input in the exact state described to FidelityFX.
fn kept_rest(outputs: usize) -> D3D12_RESOURCE_STATES {
    if outputs == 0 {
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
    } else {
        PICTURE_REST
    }
}

/// The state our copies of the planes over the picture are in between the
/// lists that use them: the one they are drawn from.
const OVER_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;

/// Evaluations that fail in a row before generation is given up for the
/// run.
const FAILURES_TO_GIVE_UP: u32 = 8;

/// The frames FSR generates to one of the title's: the one between two of
/// them (`frame-interpolation.md`).
const MOST_GENERATED: u32 = 1;

/// The count last given to [`ask`].
static ASKED: AtomicU32 = AtomicU32::new(0);

/// [`prepare`]'s findings: the most frames generated to one of the title's,
/// or why there is no frame generation.
static OFFERED: OnceLock<Result<u32, String>> = OnceLock::new();

/// The versions of FSR frame generation AMD's runtime offers on the card,
/// newest first; and the one it runs for the last context made.
static FSR_VERSIONS: OnceLock<Vec<String>> = OnceLock::new();
static FSR_RUNS: Mutex<Option<(crate::fsrfg::Preference, String)>> = Mutex::new(None);

/// Why generation was given up for the run, once it was.
static GAVE_UP: OnceLock<String> = OnceLock::new();

/// Frame generation does without [`prepare`] only where the layer does not
/// answer the title's upscaler.
const NO_UPSCALER: &str = "the layer does not answer the title's upscaler, and the frame's depth and motion vectors come from its dispatch";

const NO_CAMERA_HOOK: &str = "no hook for this build (the title's viewport records): no camera";

/// The most frames that can be generated to one of the title's (1); or why
/// there is no frame generation in this run (no upscaler of the layer's, no
/// camera hook, no AMD runtime, given up after failures, ...).
pub fn offered() -> Result<u32, String> {
    if let Some(why) = GAVE_UP.get() {
        return Err(format!("FSR: given up for the rest of the run: {why}"));
    }
    OFFERED
        .get()
        .cloned()
        .unwrap_or_else(|| Err(NO_UPSCALER.to_owned()))
        .map_err(|why| format!("FSR: {why}"))
}

/// Asks for `count` frames generated to each of the title's (0: off), from
/// any thread at any time; taken at the title's next present. What will be
/// generated: `count` within what [`offered`] says, 0 where it offers none.
pub fn ask(count: u32) -> u32 {
    ASKED.store(count.min(MOST_GENERATED), Relaxed);
    wanted()
}

/// F10 and the launcher share one line. 0 off, 1 XeSS 2x, 2 FSR 3.1,
/// 3 FSR 4, 4 FSR Auto, None restores the launch switches. Applied at
/// the next present. XeSS's and the layer's own never run together (XeSS
/// takes the upscaler's inputs only while the layer's is off). XeSS runs only where its swap chain was made at the
/// start (`VINT_XESS_FG`, `crate::xefg::can_run`); FSR runs at once in any run with an upscaler of the layer's.
pub fn ask_line(choice: Option<u32>) {
    // At load, the count switch has already been read.
    static STARTED: OnceLock<u32> = OnceLock::new();
    let &count = STARTED.get_or_init(asked);
    let choice = choice.unwrap_or(NO_LINE);
    ASKED_LINE.store(choice, Relaxed);
    match choice {
        NO_LINE => {
            crate::xefg::ask_running(crate::xefg::on());
            let _ = ask(count);
        }
        1 => {
            let _ = ask(0);
            crate::xefg::ask_running(true);
        }
        2..=4 => {
            crate::xefg::ask_running(false);
            let _ = ask(1);
        }
        _ => {
            crate::xefg::ask_running(false);
            let _ = ask(0);
        }
    }
}

/// The frame generation line's last choice ([`ask_line`]); [`NO_LINE`] before any.
static ASKED_LINE: AtomicU32 = AtomicU32::new(NO_LINE);
const NO_LINE: u32 = u32::MAX;

/// For the settings menu: how the frame generation line's last choice ([`ask_line`]) stands; empty with nothing to
/// say.
pub fn line_status() -> String {
    match ASKED_LINE.load(Relaxed) {
        1 if !crate::xefg::can_run() => {
            vint_core::i18n::text("status.xess_fg_next_start").to_owned()
        }
        1 => match crate::xefg::status() {
            Some((version, shown)) => format!("XeSS FG {version} {shown}x"),
            None => vint_core::i18n::format("status.fg_next_present", &[&"XeSS"]),
        },
        2..=4 => status(),
        _ => String::new(),
    }
}

/// For the settings menu: how frame generation stands against what was
/// asked for; empty while none is asked for.
pub fn status() -> String {
    let asked = asked();
    if asked == 0 {
        return String::new();
    }
    let most = match offered() {
        Ok(found) => found,
        Err(why) => return vint_core::i18n::format("status.not_there", &[&why]),
    };
    // The layer's upscaler, whose dispatch gives the inputs: as the title
    // was last told, without fixing what it is told first.
    if !crate::upscale::on() {
        return vint_core::i18n::text("status.fg_needs_upscaler").to_owned();
    }
    let count = asked.min(most);
    match fsr_version() {
        Some(version) if generated_each() == count => {
            vint_core::i18n::format("status.fg_fsr_active", &[&count, &(count + 1), &version])
        }
        _ => vint_core::i18n::format("status.fg_next_present", &[&"FSR"]),
    }
}

fn fsr_preference() -> crate::fsrfg::Preference {
    crate::fsrfg::Preference::from_line(ASKED_LINE.load(Relaxed))
}

/// Show only a context actually created for the current choice. A provider
/// in the device capability list is not proof that the driver selected it.
pub(crate) fn fsr_version() -> Option<String> {
    let requested = fsr_preference();
    held(&FSR_RUNS)
        .as_ref()
        .filter(|(preference, _)| *preference == requested)
        .map(|(_, name)| name.clone())
}

/// What was asked for.
fn asked() -> u32 {
    ASKED.load(Relaxed)
}

/// The count asked for within what is offered.
fn wanted() -> u32 {
    offered().map_or(0, |most| asked().min(most))
}

/// Only a launch requesting Smooth FSR 2x needs AMD's presentation
/// threads. The SDK can subsequently be paused for native or manual use.
pub(crate) fn smooth_fsr_launch() -> Option<crate::fsrfg::Preference> {
    (crate::pacing::requested() && wanted() == 1).then(fsr_preference)
}

/// The frames generated to each of the title's as of its last present (0:
/// off); changed only by [`switch`], under the lock of [`PRESENTING`], which holds a presenting
/// side exactly while they are not 0.
static GENERATED_EACH: AtomicU32 = AtomicU32::new(0);

// A configured presenter may still be missing camera inputs or have a
// refused feature. Slow the title only while producing extra pictures.
pub(crate) static PROXY_GENERATED: AtomicBool = AtomicBool::new(false);
static PRODUCED_EACH: AtomicU32 = AtomicU32::new(0);

pub(crate) fn produced_each() -> u32 {
    PRODUCED_EACH.load(Relaxed)
}

/// The frames generated to each of the title's now (0: off).
pub fn generated_each() -> u32 {
    GENERATED_EACH.load(Relaxed)
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's camera for the frame it is drawing: its camera matrix (rows
/// right, up, back and position in the world; a point of the camera's
/// space times the matrix is the point in the world) and its projection's
/// near and far distance, vertical field of view in degrees and aspect.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub matrix: [[f32; 4]; 4],
    pub near: f32,
    pub far: f32,
    pub fov_degrees: f32,
    pub aspect: f32,
}

static CAMERA_SOURCE: OnceLock<fn() -> Option<Camera>> = OnceLock::new();

/// Sets what reads the title's camera on the thread that records its
/// upscaler dispatch. Without one no frame is generated.
pub fn set_camera_source(source: fn() -> Option<Camera>) {
    let _ = CAMERA_SOURCE.set(source);
}

pub(crate) fn current_camera() -> Option<Camera> {
    CAMERA_SOURCE.get().and_then(|read| read())
}

/// Asks AMD's runtime, once [`crate::ffx::prepare`] loaded it, whether it
/// generates frames, and keeps the answer for [`offered`]. The lines to
/// print: its answer, and what frame generation starts with.
pub fn prepare() -> Vec<String> {
    let found = OFFERED.get_or_init(available);
    let mut lines = vec![match found {
        Ok(most) => format!(
            "frame generation by FSR available: at most {most} generated to each frame of the title ({}x); versions {}",
            most + 1,
            FSR_VERSIONS.get().map_or(String::new(), |v| v.join(", "))
        ),
        Err(why) => format!("frame generation by FSR not there: {why}"),
    }];
    lines.push(format!(
        "frame generation {}; changed in the layer's menu, made at the first present it is on for",
        match wanted() {
            0 => "off at the start".to_owned(),
            n => format!(
                "by FSR at the start, {n} generated to each frame ({}x)",
                n + 1
            ),
        },
    ));
    lines
}

/// The most frames FSR generates to one of the title's, or why it is not
/// there: AMD's runtime, and a version of its frame generation for the card.
fn available() -> Result<u32, String> {
    crate::ffx::prepare().map_err(|why| format!("AMD's FidelityFX runtime is not there: {why}"))?;
    if CAMERA_SOURCE.get().is_none() {
        return Err(NO_CAMERA_HOOK.to_owned());
    }
    let versions: Vec<String> = crate::ffx::versions(crate::ffx::CREATE_FRAMEGENERATION)
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    if versions.is_empty() {
        return Err("AMD's FidelityFX runtime offers no frame generation on this card".to_owned());
    }
    let _ = FSR_VERSIONS.set(versions);
    Ok(MOST_GENERATED)
}

/// What the layer's answer to the title's upscaler dispatch
/// knows of the frame.
pub(crate) struct Dispatched {
    /// The title's depth and motion vector textures.
    pub depth: This,
    pub vectors: This,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    pub vectors_scale: [f32; 2],
    /// As passed to the upscaler, in render pixels.
    pub jitter: [f32; 2],
    pub reset: bool,
    /// The two plane distances of the description (the title swaps them
    /// when its depth is inverted) and its vertical field of view, radians.
    pub planes: [f32; 2],
    pub fov: f32,
    pub depth_inverted: bool,
    pub vectors_jittered: bool,
    pub vectors_at_output: bool,
}

/// Our copies of a frame's depth and motion vectors. Whoever names them in
/// a list holds a share until the list has run.
struct InputCopies {
    depth: ID3D12Resource,
    vectors: ID3D12Resource,
    /// Width, height and format of the title's two textures.
    made_for: [(u64, u32, i32); 2],
}

/// A frame's inputs, from its dispatch to its present.
struct Inputs {
    copies: Arc<InputCopies>,
    render: [u32; 2],
    /// The part of the motion vector texture the frame uses.
    vectors_size: [u32; 2],
    vectors_scale: [f32; 2],
    jitter: [f32; 2],
    reset: bool,
    planes: [f32; 2],
    fov: f32,
    depth_inverted: bool,
    vectors_jittered: bool,
    vectors_at_output: bool,
    camera: Option<Camera>,
}

static COPIES: Mutex<Option<Arc<InputCopies>>> = Mutex::new(None);

/// Inputs by the title list their dispatch was recorded into, until that
/// list is submitted; and whether there are any.
static PENDING: Mutex<Vec<(usize, Inputs)>> = Mutex::new(Vec::new());
static PENDING_ANY: AtomicBool = AtomicBool::new(false);

/// The inputs of the dispatch last submitted, until a present takes them.
static SUBMITTED: Mutex<Option<Inputs>> = Mutex::new(None);

// Since the last report.
static GENERATED: AtomicU64 = AtomicU64::new(0);
static PRESENTED: AtomicU64 = AtomicU64::new(0);
static TITLE_FRAMES: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static NO_INPUTS: AtomicU64 = AtomicU64::new(0);
static NO_CAMERA: AtomicU64 = AtomicU64::new(0);
static STEPPED_ASIDE: AtomicU64 = AtomicU64::new(0);
static RESETS: AtomicU64 = AtomicU64::new(0);
static LATE: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static COPIED: AtomicU64 = AtomicU64::new(0);
static UNSUBMITTED: AtomicU64 = AtomicU64::new(0);
/// Since the start.
static FEATURES: AtomicU64 = AtomicU64::new(0);
static COPIES_MADE: AtomicU64 = AtomicU64::new(0);

fn describe(texture: &ID3D12Resource) -> (D3D12_RESOURCE_DESC, (u64, u32, i32)) {
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    (desc, (desc.Width, desc.Height, desc.Format.0))
}

/// A texture of ours like `desc`, in `state`.
pub(crate) fn texture(
    desc: &D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a texture.
    match unsafe {
        host.device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            desc,
            state,
            None,
            &mut made,
        )
    } {
        Ok(()) => made.inspect(|t| {
            crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, t);
            crate::residency::set_resource(&host.device, t, crate::residency::Priority::Critical);
        }),
        Err(e) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    error = %e,
                    width = desc.Width,
                    height = desc.Height,
                    format = desc.Format.0,
                    "frame generation: a texture of ours could not be made (said once)"
                );
            }
            None
        }
    }
}

/// Our copies for a depth and a motion vector texture of the title: the
/// ones there are if they fit, else new ones.
fn input_copies(depth: &ID3D12Resource, vectors: &ID3D12Resource) -> Option<Arc<InputCopies>> {
    let (depth_desc, depth_key) = describe(depth);
    let (vectors_desc, vectors_key) = describe(vectors);
    let mut slot = held(&COPIES);
    if let Some(copies) = slot
        .as_ref()
        .filter(|c| c.made_for == [depth_key, vectors_key])
    {
        return Some(copies.clone());
    }
    // As the title's, less what only its own use needs: a copy is written
    // by copies and read by the feature.
    let like = |mut desc: D3D12_RESOURCE_DESC| {
        desc.Alignment = 0;
        desc.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        desc
    };
    let made = Arc::new(InputCopies {
        depth: texture(&like(depth_desc), INPUT_REST)?,
        vectors: texture(&like(vectors_desc), INPUT_REST)?,
        made_for: [depth_key, vectors_key],
    });
    COPIES_MADE.fetch_add(1, Relaxed);
    tracing::debug!(
        depth = format_args!("{}x{} format {}", depth_key.0, depth_key.1, depth_key.2),
        motion_vectors = format_args!(
            "{}x{} format {}",
            vectors_key.0, vectors_key.1, vectors_key.2
        ),
        "frame generation: copies of the frame's depth and motion vectors made"
    );
    *slot = Some(made.clone());
    Some(made)
}

/// The title's upscaler dispatch was answered on `list`, the host side of
/// `title_list`: the frame's depth and motion vectors are copied where the
/// dispatch stands, and its camera is read.
pub(crate) fn dispatched(list: &HostList, title_list: This, d: &Dispatched) {
    if generated_each() == 0 && !crate::xefg::on() {
        return;
    }
    let _zone = vint_tracy::zone!("frame generation: copy the frame's inputs");
    let (Some(depth), Some(vectors)) = (
        crate::resource::host_resource(d.depth),
        crate::resource::host_resource(d.vectors),
    ) else {
        return;
    };
    let Some(copies) = input_copies(depth, vectors) else {
        return;
    };
    const COPY_SOURCE: u32 = 0x800;
    crate::list::uses(list, d.depth, COPY_SOURCE);
    crate::list::uses(list, d.vectors, COPY_SOURCE);
    // SAFETY: an open host list; the title's two textures in the layouts
    // it hands them to its upscaler in, which shaders read and so a copy
    // may (`crate::barriers`); our two, which every list leaves in their
    // state of rest.
    unsafe {
        list.list.ResourceBarrier(&[
            transition(&copies.depth, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST),
            transition(&copies.vectors, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST),
        ]);
        list.list.CopyResource(&copies.depth, depth);
        list.list.CopyResource(&copies.vectors, vectors);
        list.list.ResourceBarrier(&[
            transition(&copies.depth, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST),
            transition(&copies.vectors, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST),
        ]);
    }
    list.hold(Box::new(copies.clone()));
    COPIED.fetch_add(1, Relaxed);
    let inputs = Inputs {
        copies,
        render: d.render,
        vectors_size: if d.vectors_at_output {
            d.upscale
        } else {
            d.render
        },
        vectors_scale: d.vectors_scale,
        jitter: d.jitter,
        reset: d.reset,
        planes: d.planes,
        fov: d.fov,
        depth_inverted: d.depth_inverted,
        vectors_jittered: d.vectors_jittered,
        vectors_at_output: d.vectors_at_output,
        camera: current_camera(),
    };
    let key = title_list as usize;
    let mut pending = held(&PENDING);
    // A list recorded again without having been submitted, and lists the
    // title threw away.
    pending.retain(|(k, _)| *k != key);
    if pending.len() >= 8 {
        pending.remove(0);
        UNSUBMITTED.fetch_add(1, Relaxed);
    }
    pending.push((key, inputs));
    PENDING_ANY.store(true, Relaxed);
}

/// The title submits `lists`, in this order, on the thread that presents:
/// on the card's queue now, or held by their queue and run by the next
/// present at the latest (`crate::queue::release_held`).
pub(crate) fn submitted(lists: &[This]) {
    if !PENDING_ANY.load(Relaxed) {
        return;
    }
    let mut pending = held(&PENDING);
    for &list in lists {
        if let Some(i) = pending.iter().position(|(k, _)| *k == list as usize) {
            let (_, mut inputs) = pending.remove(i);
            let mut submitted = held(&SUBMITTED);
            // A dispatch no present took: its reset still counts.
            inputs.reset |= submitted.as_ref().is_some_and(|earlier| earlier.reset);
            *submitted = Some(inputs);
        }
    }
    PENDING_ANY.store(!pending.is_empty(), Relaxed);
}

/// What XeSS frame generation ([`crate::xefg`]) takes of the frame the title presents next: our copies of its depth
/// and motion vectors (kept by the layer until the next dispatch), the part of the motion vectors used, their scale, the
/// jitter, a reset, the flags, and the camera as world-to-view and view-to-clip matrices (row vectors, row-major), if
/// the title's record is its camera.
pub(crate) struct XefgInputs {
    pub(crate) depth: ID3D12Resource,
    pub(crate) vectors: ID3D12Resource,
    pub(crate) vectors_size: [u32; 2],
    pub(crate) vectors_scale: [f32; 2],
    pub(crate) jitter: [f32; 2],
    pub(crate) reset: bool,
    pub(crate) depth_inverted: bool,
    pub(crate) vectors_jittered: bool,
    pub(crate) vectors_at_output: bool,
    pub(crate) camera: Option<([[f32; 4]; 4], [[f32; 4]; 4])>,
}

/// The inputs of the last frame submitted, taken. Our copies rest in [`INPUT_REST`] between lists.
pub(crate) fn take_for_xefg() -> Option<XefgInputs> {
    let i = held(&SUBMITTED).take()?;
    let camera = i
        .camera
        .as_ref()
        .and_then(|c| View::of(c, &i))
        .map(|v| (single(&v.from_world), single(&v.to_clip)));
    Some(XefgInputs {
        depth: i.copies.depth.clone(),
        vectors: i.copies.vectors.clone(),
        vectors_size: i.vectors_size,
        vectors_scale: i.vectors_scale,
        jitter: i.jitter,
        reset: i.reset,
        depth_inverted: i.depth_inverted,
        vectors_jittered: i.vectors_jittered,
        vectors_at_output: i.vectors_at_output,
        camera,
    })
}

/// The state our input copies rest in between lists.
pub(crate) const XEFG_INPUT_STATE: D3D12_RESOURCE_STATES = INPUT_REST;

type M4 = [[f64; 4]; 4];

fn single(m: &M4) -> [[f32; 4]; 4] {
    m.map(|row| row.map(|v| v as f32))
}

/// A camera as the feature wants it. Vectors are rows and a matrix stands
/// to their right, as in the title: translation in the fourth row.
#[derive(Clone, Copy)]
struct View {
    /// Camera space to the world, and back.
    to_world: M4,
    from_world: M4,
    /// Camera space to clip space without jitter.
    to_clip: M4,
}

impl View {
    /// From the title's camera, if it is one: finite, its axes of length
    /// one and at right angles, and its projection the one the dispatch
    /// names.
    fn of(camera: &Camera, inputs: &Inputs) -> Option<View> {
        let m = camera.matrix;
        let axis = |i: usize| [f64::from(m[i][0]), f64::from(m[i][1]), f64::from(m[i][2])];
        let (right, up, back, at) = (axis(0), axis(1), axis(2), axis(3));
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let all = [right, up, back, at];
        if !all.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        let unit = |a: [f64; 3]| (dot(a, a) - 1.0).abs() < 0.02;
        let square = |a: [f64; 3], b: [f64; 3]| dot(a, b).abs() < 0.02;
        if !(unit(right)
            && unit(up)
            && unit(back)
            && square(right, up)
            && square(up, back)
            && square(back, right))
        {
            return None;
        }
        // Whichever way round the record has them (the title swaps the
        // dispatch's two when its depth is inverted).
        let (near, far) = (
            f64::from(camera.near.min(camera.far)),
            f64::from(camera.near.max(camera.far)),
        );
        let fov = f64::from(camera.fov_degrees).to_radians();
        let aspect = f64::from(camera.aspect);
        if !(near > 0.0
            && far > near
            && far.is_finite()
            && fov > 0.01
            && fov < 3.1
            && aspect > 0.1
            && aspect < 10.0)
        {
            return None;
        }
        // The dispatch's planes and field of view come from this record.
        let (least, most) = (
            f64::from(inputs.planes[0].min(inputs.planes[1])),
            f64::from(inputs.planes[0].max(inputs.planes[1])),
        );
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-3 * a.abs().max(b.abs());
        if !(close(near, least) && close(far, most) && close(fov, f64::from(inputs.fov))) {
            return None;
        }
        let to_world = [
            [right[0], right[1], right[2], 0.0],
            [up[0], up[1], up[2], 0.0],
            [back[0], back[1], back[2], 0.0],
            [at[0], at[1], at[2], 1.0],
        ];
        // The inverse of a rotation and a translation.
        let from_world = [
            [right[0], up[0], back[0], 0.0],
            [right[1], up[1], back[1], 0.0],
            [right[2], up[2], back[2], 0.0],
            [-dot(at, right), -dot(at, up), -dot(at, back), 1.0],
        ];
        // The camera looks down its negative third axis; depth runs from 0
        // at the near plane to 1 at the far one, or the other way round.
        let (sx, sy) = (1.0 / ((fov / 2.0).tan() * aspect), 1.0 / (fov / 2.0).tan());
        let (a, b) = if inputs.depth_inverted {
            (near / (far - near), near * far / (far - near))
        } else {
            (far / (near - far), near * far / (near - far))
        };
        let to_clip = [
            [sx, 0.0, 0.0, 0.0],
            [0.0, sy, 0.0, 0.0],
            [0.0, 0.0, a, -1.0],
            [0.0, 0.0, b, 0.0],
        ];
        Some(View {
            to_world,
            from_world,
            to_clip,
        })
    }

    /// The camera in the world: its right, up and forward axes and its
    /// position.
    fn axes(&self) -> [[f32; 3]; 4] {
        let row = |i: usize, sign: f64| [0, 1, 2].map(|j| (self.to_world[i][j] * sign) as f32);
        [row(0, 1.0), row(1, 1.0), row(2, -1.0), row(3, 1.0)]
    }
}

/// A list of ours and its allocator, and our fence's value behind its
/// last run.
struct OwnList {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    sent: u64,
}

/// The pictures of ours a frame goes through: the title's own, kept until
/// it is shown, and the generated ones; and our copies of the planes the
/// title lays over its picture, each with the format it is read in.
struct Pictures {
    kept: ID3D12Resource,
    generated: Vec<ID3D12Resource>,
    over: Vec<(ID3D12Resource, DXGI_FORMAT, crate::hdr::Space)>,
    made_for: (u32, u32, i32),
    /// The base's space and the output; kept with the pictures because `show`
    /// and the evaluation read them.
    base_space: crate::hdr::Space,
    out: Option<crate::hdr::Out>,
    /// Width, height, format and space of each plane over it.
    over_for: Vec<(u64, u32, i32, u32)>,
}

/// What a context is made for: one is made again when any of it changes.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Made {
    proxy: bool,
    fsr: crate::fsrfg::Preference,
    /// The pictures' width, height and format.
    picture: (u32, u32, i32),
    render: [u32; 2],
    /// The creation flags ([`crate::fsrfg::flags`]).
    flags: u32,
    /// The pictures are HDR10 PQ (an R10 chain with `Out::Pq`).
    hdr10: bool,
}

/// AMD's context.
struct Feature {
    context: crate::fsrfg::Context,
    made_for: Made,
}

#[test]
fn frame_gen_provider_change_requires_fresh_history() {
    use crate::fsrfg::Preference;
    let original = Made {
        proxy: false,
        fsr: Preference::Fsr31,
        picture: (2560, 1440, 28),
        render: [1920, 1088],
        flags: 8,
        hdr10: false,
    };
    let ml = Made {
        fsr: Preference::Fsr4,
        ..original
    };
    let auto = Made {
        fsr: Preference::Auto,
        ..original
    };
    assert_ne!(ml, original);
    assert_ne!(ml, Made { proxy: true, ..ml });
    assert_ne!(ml, auto);
    assert_ne!(auto, original);
    assert_eq!(
        Made {
            fsr: Preference::Fsr31,
            ..ml
        },
        original
    );
}

/// One of our pictures to show.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Generated(usize),
    Kept,
}

#[derive(Default)]
struct Receipt {
    accepted: bool,
    proxy_generated: bool,
}

struct Pending {
    due: Instant,
    arrival: Instant,
    shown: Shown,
    pictures: Arc<Pictures>,
}

/// A prepared frame that waits for its time before AMD's swap chain presents
/// it. Shown by [`pacer`], or by the title's next present if that is sooner.
struct Timed {
    pending: Pending,
    start: crate::motion::Start,
    ready: Instant,
    blocked: Duration,
    /// Composed and copied on the present queue: the time is settled once
    /// the card has finished that.
    copied: Option<Copied>,
    /// Its lists have been sent, so only the present is left.
    composed: bool,
    /// What the frame reads, until the fence behind its present.
    keep: retirement::Hold,
}

type Copied = (Arc<crate::present_queue::PresentQueue>, u64);

/// Everything the presenting side has, under one lock: the thread that
/// presents the title's frames and [`pacer`] take turns.
struct Presenting {
    swap_chain: IDXGISwapChain3,
    proxy_failed: bool,
    /// The size and format of the swap chain's buffers.
    window: ([u32; 2], DXGI_FORMAT),
    fence: ID3D12Fence,
    /// The value last signalled behind a list of ours.
    sent: u64,
    lists: Vec<OwnList>,
    pictures: Option<Arc<Pictures>>,
    feature: Option<Arc<Feature>>,
    /// What a feature that could not be made was asked for: not asked again.
    refused: Option<Made>,
    /// Things lists of ours name, each until our fence passes its value.
    retiring: retirement::Retirements,
    waiting: VecDeque<Pending>,
    spare: Option<Arc<Pictures>>,
    clock: Option<smooth::Clock>,
    /// Smooth+'s times, and the frame the AMD swap chain is yet to present.
    motion: crate::motion::Clock,
    timed: Option<Timed>,
    reserve: reserve::Clock,
    /// The title's last present, and the time between its presents.
    last: Option<Instant>,
    interval: Duration,
    /// The frame before this one was generated to.
    earlier: bool,
    /// The next evaluation starts anew: the frame before it was not given
    /// to the feature.
    anew: bool,
    /// The time between the title's last two presents.
    step: Duration,
    failures: u32,
}

// SAFETY: host objects that are free-threaded (a swap chain, a fence, lists
// used by whoever holds the lock) and plain values.
unsafe impl Send for Presenting {}

static PRESENTING: Mutex<Option<Presenting>> = Mutex::new(None);

/// Told when [`Presenting::waiting`] gains a picture.
static WAITING: Condvar = Condvar::new();

impl Presenting {
    fn new(
        host: &Host,
        swap_chain: &IDXGISwapChain3,
        window: ([u32; 2], DXGI_FORMAT),
    ) -> Option<Presenting> {
        // SAFETY: plain object creation.
        let fence = unsafe {
            host.device
                .CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE)
        }
        .ok()?;
        crate::host::name(&fence, || "VINT frame generation fence".into());
        Some(Presenting {
            swap_chain: swap_chain.clone(),
            proxy_failed: false,
            window,
            fence,
            sent: 0,
            lists: Vec::new(),
            pictures: None,
            feature: None,
            refused: None,
            retiring: retirement::Retirements::default(),
            waiting: VecDeque::new(),
            spare: None,
            clock: None,
            motion: crate::motion::Clock::default(),
            timed: None,
            reserve: reserve::Clock::default(),
            last: None,
            interval: Duration::from_micros(33_333),
            earlier: false,
            anew: true,
            step: Duration::from_micros(33_333),
            failures: 0,
        })
    }

    /// Records with `record` into a list of ours whose last run has
    /// finished (a new one if none has), runs it on the graphics queue and
    /// signals our fence behind it. False if there was no list or it did
    /// not run.
    fn run(&mut self, host: &Host, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> bool {
        // SAFETY: our fence.
        let finished = unsafe { self.fence.GetCompletedValue() };
        if !self.retiring.complete(finished) {
            crate::host::fail(format_args!(
                "frame generation: device removed before list reuse"
            ));
        }
        let index = match self.lists.iter().position(|l| l.sent <= finished) {
            Some(i) => i,
            None => {
                // SAFETY: plain object creation.
                let made = unsafe {
                    (|| -> windows::core::Result<OwnList> {
                        let allocator: ID3D12CommandAllocator = host
                            .device
                            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                        let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(
                            0,
                            D3D12_COMMAND_LIST_TYPE_DIRECT,
                            &allocator,
                            None,
                        )?;
                        list.Close()?;
                        crate::host::name(&list, || {
                            format!("VINT frame generation list {}", self.lists.len())
                        });
                        Ok(OwnList {
                            allocator,
                            list,
                            sent: 0,
                        })
                    })()
                };
                match made {
                    Ok(list) => {
                        self.lists.push(list);
                        self.lists.len() - 1
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "frame generation: no host list");
                        return false;
                    }
                }
            }
        };
        let own = &mut self.lists[index];
        // SAFETY: the list's last run has finished; `record` records into
        // an open list; the list is closed before it runs.
        let ran = unsafe {
            (|| -> windows::core::Result<()> {
                own.allocator.Reset()?;
                own.list.Reset(&own.allocator, None)?;
                record(&own.list);
                own.list.Close()?;
                host.run_own(&own.list, &self.fence, self.sent + 1)
            })()
        };
        match ran {
            Ok(()) => {
                self.sent += 1;
                own.sent = self.sent;
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "frame generation: a list of ours did not run");
                false
            }
        }
    }

    fn pause_proxy(&mut self) {
        PROXY_GENERATED.store(false, Relaxed);
        self.reserve = reserve::Clock::default();
        reserve::ACTIVE.store(false, Relaxed);
        if let Some(feature) = &self.feature
            && feature.made_for.proxy
        {
            feature.context.pause();
        }
    }

    /// Presents a prepared frame through AMD's swap chain, which generates
    /// and spaces the pair. False: it did not, and generation starts anew.
    fn show_proxy(&mut self, host: &Host, pending: Pending, keep: retirement::Hold) -> bool {
        let receipt = self.show(host, pending);
        self.shown_proxy(host, receipt, keep)
    }

    fn shown_proxy(&mut self, host: &Host, receipt: Receipt, keep: retirement::Hold) -> bool {
        // The SDK dispatched on the game queue while presenting. The
        // earlier composition fence alone does not cover this work.
        if let Err(error) = host.signal_after_present(&self.fence, self.sent + 1) {
            // The old fence covers composition only. A fallback using it
            // could release resources the SDK still reads.
            crate::host::fail(format_args!(
                "FSR swap chain: post-present signal failed ({error})"
            ));
        }
        self.sent += 1;
        self.retire(keep);
        if receipt.proxy_generated {
            return true;
        }
        self.pause_proxy();
        if receipt.accepted {
            self.proxy_failed = true;
            tracing::warn!("FSR swap chain: no successful dispatch, resuming manual generation");
        }
        self.anew = true;
        self.earlier = false;
        PRODUCED_EACH.store(0, Relaxed);
        FAILED.fetch_add(1, Relaxed);
        false
    }

    /// Lets go of the frame Smooth+ holds, where the AMD swap chain is
    /// paused: presenting it then would count as a failed generation.
    fn drop_timed(&mut self) {
        self.motion = crate::motion::Clock::default();
        if let Some(timed) = self.timed.take() {
            // Prepared but never presented. Its lists may still run.
            self.retire(timed.keep);
            DROPPED.fetch_add(1, Relaxed);
        }
    }

    /// Shows the frame Smooth+ holds, at its time.
    fn show_timed(&mut self, host: &Host) {
        if let Some((queue, value)) = self.timed.as_ref().and_then(|t| t.copied.clone()) {
            queue.wait(value);
            self.settle_timed();
        }
        let Some(timed) = self.timed.take() else {
            return;
        };
        let due = timed.pending.due;
        crate::frame::pace_sleep(due.saturating_duration_since(Instant::now()));
        if timed.composed {
            let receipt = self.flip(timed.pending);
            self.shown_proxy(host, receipt, timed.keep);
        } else {
            self.show_proxy(host, timed.pending, timed.keep);
        }
        crate::motion::record(timed.start, timed.ready, due, timed.blocked);
    }

    /// The card has finished the held picture: when to show it.
    fn settle_timed(&mut self) {
        if let Some(timed) = &mut self.timed
            && timed.copied.take().is_some()
        {
            timed.ready = Instant::now();
            timed.pending.due = (self.motion.due(timed.start, timed.ready, timed.blocked))
                .map_or(timed.ready, |(due, _)| due);
        }
    }

    /// Keeps `thing` until the list of ours run last has finished.
    fn retire(&mut self, thing: retirement::Hold) {
        self.retiring.keep(self.sent, thing);
    }

    /// Shows one of our pictures: put into the swap chain's buffer on a
    /// list of ours, with the planes over it, then presented.
    fn show(&mut self, host: &Host, pending: Pending) -> Receipt {
        if self.compose(host, &pending).is_none() {
            return Receipt::default();
        }
        self.flip(pending)
    }

    /// The first half of [`Self::show`]: the lists. None: they did not run.
    /// Else the copy on the present queue, where there is one.
    fn compose(&mut self, host: &Host, pending: &Pending) -> Option<Option<Copied>> {
        let Pending {
            pictures, shown, ..
        } = pending;
        let shown = *shown;
        // The FSR swap chain reports both types at the actual flips.
        if !self.feature.as_ref().is_some_and(|f| f.made_for.proxy) {
            crate::antilag::frame_type(matches!(shown, Shown::Generated(_)));
        }
        let source = match shown {
            Shown::Kept => &pictures.kept,
            Shown::Generated(i) => &pictures.generated[i],
        };
        // SAFETY: our swap chain.
        let back = unsafe {
            let index = self.swap_chain.GetCurrentBackBufferIndex();
            self.swap_chain.GetBuffer::<ID3D12Resource>(index)
        };
        let buffer = back.ok()?;
        let own = crate::present_queue::current();
        let back = match &own {
            Some(own) => own.picture(&host.device, &buffer).ok()?,
            None => buffer.clone(),
        };
        let (size, format) = self.window;
        let hdr = pictures.out == Some(crate::hdr::Out::Pq);
        // Copied where it has the window's size, drawn stretched where not. An
        // HDR picture with an interface is composed in one pass instead.
        let whole = [pictures.made_for.0, pictures.made_for.1] == size
            && (hdr || !crate::planes::exposure_active())
            && crate::planes::aspect_viewport(size).is_none()
            && !(hdr && !pictures.over.is_empty());
        // The layer's panel over the picture, if one shows: its buffer.
        let mut panel = None;
        let mut shot = None;
        let ran = self.run(host, |list| {
            let mut state = D3D12_RESOURCE_STATE_PRESENT;
            let to = |state: &mut D3D12_RESOURCE_STATES, next: D3D12_RESOURCE_STATES| {
                if *state != next {
                    // SAFETY: an open list of ours and the swap chain's
                    // current buffer, in the state the list left it in.
                    unsafe { list.ResourceBarrier(&[transition(&back, *state, next)]) };
                    *state = next;
                }
            };
            // SAFETY: an open list of ours, the swap chain's current buffer
            // and textures of ours in their states of rest.
            unsafe {
                // The SDK reads the HUD-less scene during Present. Bracket
                // our composition and leave it ready for that compute read.
                if pictures.generated.is_empty() {
                    list.ResourceBarrier(&[transition(&pictures.kept,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, PICTURE_REST)]);
                }
                if whole {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                    list.CopyResource(&back, source);
                }
                if !whole || !pictures.over.is_empty() {
                    to(&mut state, D3D12_RESOURCE_STATE_RENDER_TARGET);
                    if hdr {
                        if pictures.over.len() > 1 {
                            static SAID: AtomicBool = AtomicBool::new(false);
                            if !SAID.swap(true, Relaxed) {
                                tracing::debug!(
                                    planes = pictures.over.len(),
                                    "frame generation: HDR compositing reads the first interface plane only"
                                );
                            }
                        }
                        let overlay = pictures.over.first().map(|(plane, viewed, space)| (plane, *viewed, *space));
                        // `kept` and the generated pictures are always PQ on
                        // an HDR10 chain: the title's scene was converted
                        // before generation where it was not.
                        crate::planes::record_hdr(
                            host,
                            list,
                            &back,
                            size,
                            format,
                            (source, DXGI_FORMAT(pictures.made_for.2), crate::hdr::Space::Pq2020),
                            overlay,
                            crate::hdr::Out::Pq,
                            true,
                        );
                    } else {
                        if !whole {
                            crate::planes::record(host, list, &back, size, format, source, DXGI_FORMAT(pictures.made_for.2), false);
                        }
                        for (plane, viewed, _) in &pictures.over {
                            crate::planes::record(host, list, &back, size, format, plane, *viewed, true);
                        }
                    }
                }
                if crate::overlay::shown() {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                    panel = crate::overlay::record(host, list, &back, format, size[0], size[1]);
                }
                // Clipboard screenshot (Shift+2): taken on the real kept frame after the overlay copy.
                if shown == Shown::Kept && crate::screenshot::take() {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_SOURCE);
                    shot = crate::screenshot::record(&host.device, list, &back);
                }
                to(&mut state, D3D12_RESOURCE_STATE_PRESENT);
                if pictures.generated.is_empty() {
                    list.ResourceBarrier(&[transition(&pictures.kept, PICTURE_REST,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                }
            }
        });
        if let Some(panel) = panel {
            // Until that list has run (or at once, if it did not).
            self.retire(Box::new(panel));
        }
        if let Some(shot) = shot
            && ran
        {
            shot.finish_after_fence(self.fence.clone(), self.sent);
        }
        if !ran {
            return None;
        }
        Some(own.map(|own| match own.send(&buffer) {
            Ok(value) => (own, value),
            Err(error) => crate::host::fail(format_args!(
                "Smooth+: the picture's copy failed ({error})"
            )),
        }))
    }

    /// The second half: presents what [`Self::compose`] put in the buffer.
    fn flip(&mut self, pending: Pending) -> Receipt {
        let Pending {
            pictures, shown, ..
        } = &pending;
        // Only the AMD proxy has zero manual outputs. The scene and UI
        // have already been queued. Spend any remaining reserve once,
        // before the SDK schedules both flips, never on an individual flip.
        let mut hold = Duration::ZERO;
        let proxy = pictures.generated.is_empty();
        let due = if proxy {
            self.reserve.deadline(
                pending.arrival,
                reserve::requested(),
                crate::frame::output_interval(),
            )
        } else {
            None
        };
        if let Some(due) = due {
            let now = Instant::now();
            if due > now {
                crate::frame::pace_sleep(due - now);
                hold = now.elapsed();
            }
        }
        let scheduled = !proxy && self.clock.is_some();
        if scheduled {
            crate::pacing::deadline(pending.due);
        }
        let receipt = self.present(matches!(*shown, Shown::Generated(_)), pending.arrival, hold);
        if scheduled {
            crate::pacing::display(&self.swap_chain);
        }
        if proxy {
            reserve::ACTIVE.store(due.is_some() && receipt.proxy_generated, Relaxed);
        }
        receipt
    }

    fn present(&self, generated: bool, arrival: Instant, hold: Duration) -> Receipt {
        let _zone = vint_tracy::zone!("frame generation: swap chain Present");
        let timer = crate::play_profile::Timer::begin();
        let noted = telemetry::watching(crate::stall::Doing::GenerationPresent);
        let before = telemetry::start();
        // SAFETY: our swap chain, whose current buffer a list on the queue writes.
        let result = unsafe { self.swap_chain.Present(0, crate::host::present_flags()) };
        let timing =
            before.map(|start| (start.saturating_duration_since(arrival), start.elapsed()));
        drop(noted);
        let accepted = result.0 == 0;
        let proxy_generated = self.feature.as_deref().is_some_and(|feature| {
            feature.made_for.proxy && feature.context.dispatched(accepted)
        });
        #[cfg(feature = "bench")]
        smooth::record(arrival, generated, result.0, proxy_generated);
        crate::play_profile::swap(timer, result.0, generated, proxy_generated);
        crate::host::presented(result, generated);
        if accepted {
            PRESENTED.fetch_add(1 + u64::from(proxy_generated), Relaxed);
        }
        if proxy_generated {
            crate::host::proxy_generated();
            if let Some((prepare, present)) = timing {
                telemetry::record(telemetry::Event::Proxy {
                    gap: self.step,
                    prepare: prepare.saturating_sub(hold),
                    hold,
                    present,
                });
            }
        }
        Receipt {
            accepted,
            proxy_generated,
        }
    }

    /// The title's next frame is here: of what still waits, the generated
    /// pictures are let go and the title's own picture is shown now.
    fn catch_up(&mut self, host: &Host) {
        let buffered = self.clock.take().is_some();
        while let Some(item) = self.waiting.pop_front() {
            if buffered {
                self.show(host, item);
                continue;
            }
            match item.shown {
                Shown::Generated(_) => {
                    DROPPED.fetch_add(1, Relaxed);
                }
                Shown::Kept => {
                    LATE.fetch_add(1, Relaxed);
                    self.show(host, item);
                }
            }
        }
    }

    fn rotate(&mut self, host: &Host) {
        // A pair ends with Kept. With at most the most recent pair left,
        // the older slot is reusable in graphics queue order. Never overwrite
        // planes while an unsubmitted presentation still references them.
        while self.waiting.len() > 2 {
            let item = self.waiting.pop_front().unwrap();
            crate::frame::pace_sleep(item.due.saturating_duration_since(Instant::now()));
            self.show(host, item);
        }
        std::mem::swap(&mut self.pictures, &mut self.spare);
    }

    /// Do not replace resources without proof of GPU completion, even if
    /// the bounded wait expires or the driver reports a removed device.
    fn wait(&self) {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            let expired = Instant::now() >= until;
            // SAFETY: our fence.
            let completed = unsafe { self.fence.GetCompletedValue() };
            match retirement::drained(completed, self.sent, expired) {
                Ok(true) => return,
                Ok(false) => std::thread::sleep(Duration::from_micros(200)),
                Err(why) => crate::host::fail(format_args!(
                    "frame generation: {why} draining lists (completed {completed}, sent {})",
                    self.sent
                )),
            }
        }
    }

    /// Our pictures for a frame of this size and format, with `count`
    /// generated ones, and our copies for the planes `over` it.
    fn pictures_for(
        &mut self,
        size: [u32; 2],
        format: DXGI_FORMAT,
        count: usize,
        over: &[Over],
        base_space: crate::hdr::Space,
        out: Option<crate::hdr::Out>,
    ) -> Option<Arc<Pictures>> {
        let key = (size[0], size[1], format.0);
        let (over_descs, over_for): (Vec<_>, Vec<_>) = over
            .iter()
            .map(|plane| {
                let (desc, at) = describe(&plane.0.texture);
                (desc, (at.0, at.1, at.2, plane.2 as u32))
            })
            .unzip();
        if let Some(p) = self.pictures.as_ref().filter(|p| {
            p.made_for == key
                && p.generated.len() == count
                && p.over_for == over_for
                && p.base_space == base_space
                && p.out == out
        }) {
            return Some(p.clone());
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        // The kept picture is also a render target when the title's scene has
        // to be converted to the chain's space before generation.
        let mut kept_desc = desc;
        kept_desc.Flags =
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
        let kept = texture(&kept_desc, kept_rest(count))?;
        crate::host::name(&kept, || {
            format!("VINT frame generation scene {}x{}", size[0], size[1])
        });
        let generated = (0..count)
            .map(|_| texture(&desc, PICTURE_REST))
            .collect::<Option<Vec<_>>>()?;
        // As the title's, less what only its own use needs: a copy is
        // written by copies and read by the draw.
        let over = over_descs
            .into_iter()
            .zip(over)
            .map(|(mut desc, plane)| {
                desc.Alignment = 0;
                desc.Flags = D3D12_RESOURCE_FLAG_NONE;
                Some((texture(&desc, OVER_REST)?, plane.1, plane.2))
            })
            .collect::<Option<Vec<_>>>()?;
        let made = Arc::new(Pictures {
            kept,
            generated,
            over,
            made_for: key,
            base_space,
            out,
            over_for,
        });
        if let Some(old) = self.pictures.replace(made.clone()) {
            self.retire(Box::new(old));
        }
        Some(made)
    }
}

/// Makes the context `made` names.
fn make_feature(made: Made) -> Option<Feature> {
    let _zone = vint_tracy::zone!("frame generation: make the feature");
    let (picture, render) = (made.picture, made.render);
    // (What the feature takes of the card is in no pool of the account:
    // the system's figures around its making say it.)
    let memory = |when| {
        if let Some(host) = crate::host::host() {
            host.log_video_memory(when);
        }
    };
    memory("right before the frame generation feature is made");
    let context = match crate::fsrfg::Context::make(
        [picture.0, picture.1],
        DXGI_FORMAT(picture.2),
        render,
        made.flags,
        made.fsr,
    ) {
        Ok(context) => Some(context),
        Err(why) => {
            tracing::error!(
                picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
                render = format_args!("{}x{}", render[0], render[1]),
                flags = format_args!("{:#x}", made.flags),
                "FSR frame generation: {why}; the title's frames are presented as they are"
            );
            None
        }
    };
    memory("right after the frame generation feature is made");
    let context = context?;
    FEATURES.fetch_add(1, Relaxed);
    *held(&FSR_RUNS) = Some((made.fsr, context.provider.clone()));
    tracing::info!(
        picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
        render = format_args!("{}x{}", render[0], render[1]),
        flags = format_args!("{:#x}", made.flags),
        hdr10 = made.hdr10,
        version = %context.provider,
        requested = ?made.fsr,
        card_memory_mb = context.memory / (1 << 20),
        "FSR frame generation: context made"
    );
    Some(Feature {
        context,
        made_for: made,
    })
}

/// A plane the title lays over its picture (a title texture's host copy),
/// the format it is read in and how the title says it is encoded.
pub(crate) type Over<'a> = (
    &'a crate::resource::HostTexture,
    DXGI_FORMAT,
    crate::hdr::Space,
);

/// Generation goes off at the title's next present ([`switch`]) and stays
/// off: what failed would fail again.
fn give_up(why: std::fmt::Arguments) {
    if GAVE_UP.set(why.to_string()).is_ok() {
        tracing::error!(
            "FSR frame generation is off for the rest of the run: {why}; the title's frames are presented as they are"
        );
    }
}

/// Inputs gathered so far are let go: no present takes them.
fn forget_inputs() {
    // Publish the empty state before another recorder can add its first
    // entry. submitted() takes these two locks in the same order.
    let mut pending = held(&PENDING);
    pending.clear();
    PENDING_ANY.store(false, Relaxed);
    *held(&SUBMITTED) = None;
    *held(&COPIES) = None;
}

/// An upscaler change can replace the render grid without a swap-chain
/// resize. Finish the old generation lists before the title replaces the
/// inputs. Already composed pictures remain valid for the window and the
/// pacer can show them. The next dispatch must supply fresh depth, motion
/// and camera history even when the output dimensions are unchanged.
pub(crate) fn render_reset() {
    let mut presenting = held(&PRESENTING);
    let Some(p) = presenting.as_mut() else { return };
    p.anew = true;
    p.earlier = false;
    p.pause_proxy();
    p.drop_timed();
    p.wait();
    forget_inputs();
    tracing::debug!("frame generation: reset inputs for a live upscaler change");
}

/// Takes up `wanted`, the count asked for, at this present
/// of the title's where it is not the one in use (the module's comment
/// says what each change does); the count in use after.
fn switch(
    presenting: &mut Option<Presenting>,
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    window: ([u32; 2], DXGI_FORMAT),
    wanted: u32,
) -> u32 {
    let current = generated_each();
    if wanted == current {
        return current;
    }
    *held(&FSR_RUNS) = None;
    if wanted == 0 {
        if let Some(mut p) = presenting.take() {
            // The last frame's own picture before the caller presents this
            // one; then nothing of ours runs when all of it is released.
            p.pause_proxy();
            p.catch_up(host);
            p.wait();
        }
        forget_inputs();
        PRODUCED_EACH.store(0, Relaxed);
        GENERATED_EACH.store(0, Relaxed);
        crate::hudless::release();
        tracing::info!("frame generation: off; the title's frames are presented as they are");
        return 0;
    }
    match presenting {
        Some(p) => {
            p.anew = true;
            p.earlier = false;
            p.failures = 0;
        }
        None => {
            // Of frames before it was on, and maybe of one long before.
            forget_inputs();
            let Some(made) = Presenting::new(host, swap_chain, window) else {
                give_up(format_args!("no fence"));
                return 0;
            };
            *presenting = Some(made);
            static PACER: Once = Once::new();
            PACER.call_once(|| {
                let _ = std::thread::Builder::new()
                    .name("vint-frame-pacer".into())
                    .spawn(pacer);
            });
        }
    }
    GENERATED_EACH.store(wanted, Relaxed);
    tracing::info!(
        generated_each = wanted,
        "FSR frame generation: on, {wanted} generated to each frame of the title ({}x)",
        wanted + 1
    );
    wanted
}

/// The title presents `shown` (a title texture's host copy of `size`)
/// with the planes `over` it, in a window of `window`; `format` is the
/// swap chain's, which fits `shown`. True: its picture is shown by us,
/// after the frames generated before it. False: the caller presents it as
/// it always did (`plain`: it has to, the frame is read back at once), and
/// nothing of ours waits to be shown.
pub(crate) fn present(
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    amd_chain: Option<&crate::fsrfg::swapchain::Proxy>,
    shown: &crate::resource::HostTexture,
    base_viewed: DXGI_FORMAT,
    base_space: crate::hdr::Space,
    out: Option<crate::hdr::Out>,
    over: &[Over],
    size: [u32; 2],
    window: [u32; 2],
    format: DXGI_FORMAT,
    plain: bool,
) -> bool {
    let arrival = Instant::now();
    // The frame's colour without the interface: this present's texture joins the
    // ring of textures the title presents, and the first copy submitted for it
    // since its last present, if any, is it (`crate::hudless`). Consumed
    // here whether or not this frame is generated: a copy of an earlier
    // frame's composite is never taken for a later one's.
    let hudless = crate::hudless::presented(&shown.texture);
    let target = wanted();
    if target == 0 && generated_each() == 0 {
        // Off, and nothing of ours is left.
        return false;
    }
    let mut presenting = held(&PRESENTING);
    let _zone = vint_tracy::zone!("frame generation: present");
    // The frame before this one, before anything below can pause or replace
    // what it was prepared for. Its wait is ours, not the game's.
    let blocked = if let Some(p) = presenting.as_mut() {
        p.show_timed(host);
        arrival.elapsed()
    } else {
        Duration::ZERO
    };
    // The title's frame is rendered: Anti-Lag 2's end-of-frame mark (AMD's SDK for frame generation).
    if generated_each() != 0 {
        crate::antilag::end_of_rendering();
    }
    let each = switch(&mut presenting, host, swap_chain, (window, format), target);
    if each == 0 {
        return false;
    }
    let Some(p) = presenting.as_mut() else {
        return false;
    };
    let smooth = crate::pacing::requested() && each == 1 && !plain;
    if p.swap_chain != *swap_chain {
        p.pause_proxy();
        p.catch_up(host);
        p.wait();
        p.swap_chain = swap_chain.clone();
        p.proxy_failed = false;
        p.anew = true;
    }
    let preference = fsr_preference();
    let proxy = crate::fsrfg::swapchain::can_dispatch(amd_chain.is_some(), smooth, size, window)
        && !p.proxy_failed
        && preference != crate::fsrfg::Preference::Fsr31
        && (!over.is_empty() || out == Some(crate::hdr::Out::Pq) || hudless.is_none());
    let buffered = smooth && !proxy;
    if !buffered || p.clock.is_none() || p.window != (window, format) {
        p.catch_up(host);
    }
    p.window = (window, format);
    TITLE_FRAMES.fetch_add(1, Relaxed);
    let now = Instant::now();
    if let Some(last) = p.last.replace(now) {
        p.step = now.duration_since(last);
        // Half the last step and half the one before: one long frame does
        // not double the next frame's steps.
        let step = p
            .step
            .clamp(Duration::from_millis(4), Duration::from_millis(100));
        p.interval = (p.interval + step) / 2;
    }
    let inputs = held(&SUBMITTED).take();
    // Why this frame is presented as it is, if it is.
    let aside = |p: &mut Presenting, counter: &AtomicU64| {
        p.pause_proxy();
        PRODUCED_EACH.store(0, Relaxed);
        p.catch_up(host);
        counter.fetch_add(1, Relaxed);
        p.anew = true;
        p.earlier = false;
        false
    };
    if plain {
        return aside(p, &STEPPED_ASIDE);
    }
    let Some(inputs) = inputs else {
        return aside(p, &NO_INPUTS);
    };
    let Some(view) = inputs
        .camera
        .as_ref()
        .and_then(|camera| View::of(camera, &inputs))
    else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                camera = ?inputs.camera,
                planes = ?inputs.planes,
                fov = inputs.fov,
                "frame generation: the title's viewport record is not the camera of its upscaler dispatch (no \
                 record, axes not of length one and at right angles, or other planes or field of view); such frames \
                 are presented as they are (said once; counted)"
            );
        }
        return aside(p, &NO_CAMERA);
    };
    {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::debug!(
                camera = ?inputs.camera,
                render = format_args!("{}x{}", inputs.render[0], inputs.render[1]),
                motion_vectors = format_args!("{}x{} scale {} {}", inputs.vectors_size[0], inputs.vectors_size[1], inputs.vectors_scale[0], inputs.vectors_scale[1]),
                jitter = format_args!("{} {}", inputs.jitter[0], inputs.jitter[1]),
                depth_inverted = inputs.depth_inverted,
                picture = format_args!("{}x{} format {}", size[0], size[1], format.0),
                window = format_args!("{}x{}", window[0], window[1]),
                planes_over = over.len(),
                "frame generation: the first frame with inputs"
            );
        }
    }
    let picture = (size[0], size[1], format.0);
    let hdr10 = out == Some(crate::hdr::Out::Pq);
    let wanted = Made {
        fsr: preference,
        proxy,
        picture,
        render: inputs.render,
        flags: crate::fsrfg::flags(
            inputs.depth_inverted,
            inputs.vectors_jittered,
            inputs.vectors_at_output,
            format,
            hdr10,
        ),
        hdr10,
    };
    if p.feature.as_ref().is_some_and(|old| old.made_for != wanted) {
        p.pause_proxy();
    }
    if p.refused == Some(wanted) {
        return aside(p, &FAILED);
    }
    let mut drained = Duration::ZERO;
    if buffered {
        crate::pacing::occupancy(p.waiting.len());
        let start = (p.waiting.len() > 2
            && (crate::pacing::plus()
                || crate::runtime_v2::pacing()
                || crate::runtime_v2::profile()
                || crate::runtime_v3::pacing()
                || crate::runtime_v3::profile()))
        .then(Instant::now);
        p.rotate(host);
        if let Some(start) = start {
            drained = start.elapsed();
        }
    }
    let outputs = if proxy { 0 } else { each as usize };
    let Some(pictures) = p.pictures_for(size, format, outputs, over, base_space, out) else {
        give_up(format_args!("no textures for the generated frames"));
        return aside(p, &FAILED);
    };
    let mut feature = p.feature.clone().filter(|f| f.made_for == wanted);
    let reset = p.anew || inputs.reset || !p.earlier || feature.is_none();
    let mut made = None;
    // Why the generation failed, if it did.
    let mut failure: Option<String> = None;
    // The scene could not be put into the chain's space: the kept picture
    // must not be shown.
    let mut convert_failed = false;
    let frame_ms = p.step.as_secs_f32() * 1000.0;
    // The colour without the interface is only wanted where the interface is no
    // plane of the present ([`crate::hudless`]). Under HDR the kept picture is
    // already the scene without the interface, in the chain's PQ space.
    let hudless = if over.is_empty() && !hdr10 {
        hudless
    } else {
        None
    };
    // The generator reads an HDR10 PQ scene. A title scene already in PQ
    // 10-bit is copied; one in scRGB or SDR is composed into the chain's
    // space first.
    let native = unsafe { shown.texture.GetDesc().Format };
    let convert = hdr10
        && (!crate::hdr::passthrough(base_space, native)
            || crate::hdr::mapping().peak > 0.0
            || crate::planes::exposure_active());
    if convert {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::info!(
                base_format = native.0,
                chain_format = format.0,
                base_space = ?base_space,
                "frame generation: converting the scene to HDR10 PQ for generation"
            );
        }
    }
    let ran = p.run(host, |list| {
        if feature.is_none() {
            made = Some(make_feature(wanted).map(Arc::new));
            feature = made.clone().flatten();
        }
        // SAFETY: an open list of ours; the title's textures, read where
        // the layouts they have hold a copy's read or bracketed to where
        // one does (`crate::barriers::bracket`); our pictures and copies in
        // their states of rest, which they are left in.
        unsafe {
            let shown_access = if convert {
                crate::barriers::ACCESS_SHADER_RESOURCE
            } else {
                crate::barriers::ACCESS_COPY_SOURCE
            };
            let (mut read, mut unread) = crate::barriers::bracket(shown, shown_access);
            for plane in over {
                let (there, from) =
                    crate::barriers::bracket(plane.0, crate::barriers::ACCESS_COPY_SOURCE);
                read.extend(there);
                unread.extend(from);
            }
            crate::barriers::record_textures(list, &read);
            if convert {
                list.ResourceBarrier(&[transition(
                    &pictures.kept,
                    kept_rest(outputs),
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                )]);
                if !crate::planes::record_hdr_whole(
                    host,
                    list,
                    &pictures.kept,
                    size,
                    format,
                    (&shown.texture, base_viewed, base_space),
                    None,
                    crate::hdr::Out::Pq,
                ) {
                    failure = Some("the HDR scene could not be converted for generation".into());
                    convert_failed = true;
                }
                list.ResourceBarrier(&[transition(
                    &pictures.kept,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                )]);
            } else {
                list.ResourceBarrier(&[transition(
                    &pictures.kept,
                    kept_rest(outputs),
                    D3D12_RESOURCE_STATE_COPY_DEST,
                )]);
                list.CopyResource(&pictures.kept, &shown.texture);
                list.ResourceBarrier(&[transition(
                    &pictures.kept,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                )]);
            }
            for ((ours, _, _), plane) in pictures.over.iter().zip(over) {
                list.ResourceBarrier(&[transition(
                    ours,
                    OVER_REST,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                )]);
                list.CopyResource(ours, &plane.0.texture);
                list.ResourceBarrier(&[transition(
                    ours,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    OVER_REST,
                )]);
            }
            crate::barriers::record_textures(list, &unread);
            if failure.is_none()
                && let Some(feature) = &feature
            {
                let to_write: Vec<_> = pictures
                    .generated
                    .iter()
                    .map(|g| transition(g, PICTURE_REST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS))
                    .collect();
                if !to_write.is_empty() {
                    list.ResourceBarrier(&to_write);
                }
                // The colour without the interface, read by the evaluation
                // (ours, a copy's destination at rest).
                if let Some(hudless) = &hudless {
                    list.ResourceBarrier(&[transition(
                        hudless,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    )]);
                }
                let [right, up, forward, position] = view.axes();
                let frame = crate::fsrfg::Frame {
                    swap_chain,
                    depth: &inputs.copies.depth,
                    vectors: &inputs.copies.vectors,
                    picture: &pictures.kept,
                    output: match (proxy, amd_chain) {
                        (true, Some(chain)) => crate::fsrfg::Output::Proxy(chain),
                        _ => crate::fsrfg::Output::Manual(&pictures.generated[0]),
                    },
                    size,
                    format,
                    render: inputs.render,
                    jitter: inputs.jitter,
                    vectors_scale: inputs.vectors_scale,
                    planes: inputs.planes,
                    fov: inputs.fov,
                    frame_ms,
                    reset,
                    position,
                    up,
                    right,
                    forward,
                    hudless: if proxy {
                        Some(&pictures.kept)
                    } else {
                        hudless.as_ref()
                    },
                    hdr10,
                };
                let _noted = telemetry::watching(crate::stall::Doing::FsrPrepare);
                failure = feature.context.generate(list, &frame).err();
                let to_show: Vec<_> = pictures
                    .generated
                    .iter()
                    .map(|g| transition(g, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, PICTURE_REST))
                    .collect();
                if !to_show.is_empty() {
                    list.ResourceBarrier(&to_show);
                }
                if let Some(hudless) = &hudless {
                    list.ResourceBarrier(&[transition(
                        hudless,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                }
            }
            if !proxy {
                list.ResourceBarrier(&[transition(
                    &pictures.kept,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    PICTURE_REST,
                )]);
            }
        }
    });
    // Title submission retirement does not cover run_own. Keep the original
    // scene and every UI source as well as our copies through the last signal.
    let keep = retirement::keep_frame(
        (
            pictures.clone(),
            inputs.copies.clone(),
            feature.clone(),
            hudless.clone(),
        ),
        &shown.texture,
        over.iter().map(|plane| &plane.0.texture),
    );
    match made {
        Some(Some(new)) => {
            if let Some(old) = p.feature.replace(new) {
                p.retire(Box::new(old));
            }
        }
        Some(None) => p.refused = Some(wanted),
        None => {}
    }
    let start = (smooth && crate::pacing::plus())
        .then(crate::motion::shown)
        .flatten();
    if start.is_none() {
        p.motion = crate::motion::Clock::default();
    }
    let mut timed = false;
    if proxy && ran && !convert_failed && failure.is_none() && feature.is_some() {
        let mut pending = Pending {
            pictures: pictures.clone(),
            shown: Shown::Kept,
            due: now,
            arrival,
        };
        if let Some(start) = start {
            let ready = Instant::now();
            pending.due = ready;
            // Composed now, ahead of the next frame's work. Only the present
            // waits.
            let copied = if crate::present_queue::current().is_some() {
                p.compose(host, &pending)
            } else {
                None
            };
            let composed = copied.is_some();
            if !composed {
                pending.due = (p.motion.due(start, ready, blocked)).map_or(ready, |(due, _)| due);
            }
            // Shown by the pacer, so the title can go on with its next frame.
            p.timed = Some(Timed {
                pending,
                start,
                ready,
                blocked,
                copied: copied.flatten(),
                composed,
                keep,
            });
            timed = true;
        } else {
            let ready = Instant::now();
            if !p.show_proxy(host, pending, keep) {
                return true;
            }
            if let Some(start) = crate::motion::traced() {
                crate::motion::record(start, ready, ready, blocked);
            }
        }
    } else {
        p.retire(keep);
    }
    if !ran {
        // Nothing of ours ran: the caller's copy shows the frame.
        give_up(format_args!("a list of ours did not run"));
        return aside(p, &FAILED);
    }
    if convert_failed {
        return aside(p, &FAILED);
    }
    if feature.is_none() || failure.is_some() {
        p.pause_proxy();
        if proxy {
            p.proxy_failed = true;
        }
        PRODUCED_EACH.store(0, Relaxed);
        FAILED.fetch_add(1, Relaxed);
        if let Some(why) = failure {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::error!(
                    "FSR frame generation: {why}; the frame is presented as it is (said once; counted)"
                );
            }
            p.failures += 1;
            if p.failures >= FAILURES_TO_GIVE_UP {
                give_up(format_args!(
                    "{FAILURES_TO_GIVE_UP} generations failed in a row, the last: {why}"
                ));
            }
        }
        // The title's picture is in ours: shown from there, once.
        crate::pacing::active(false);
        p.anew = true;
        p.earlier = false;
        p.catch_up(host);
        p.show(
            host,
            Pending {
                pictures,
                shown: Shown::Kept,
                due: now,
                arrival,
            },
        );
        return true;
    }
    p.failures = 0;
    p.anew = false;
    p.earlier = true;
    RESETS.fetch_add(u64::from(reset), Relaxed);
    PROXY_GENERATED.store(proxy, Relaxed);
    PRODUCED_EACH.store(each, Relaxed);
    GENERATED.fetch_add(u64::from(each), Relaxed);
    crate::upscale::generated_frame();
    if proxy {
        if timed {
            crate::pacing::active_plus();
            drop(presenting);
            WAITING.notify_one();
        } else {
            crate::pacing::active(true);
        }
        return true;
    }
    // The first generated frame now; the others and the title's own at
    // even steps of its frame time.
    let picture = |due, shown| Pending {
        due,
        arrival,
        shown,
        pictures: pictures.clone(),
    };
    crate::pacing::active(buffered);
    if buffered {
        if p.clock.is_none() {
            tracing::debug!("starting Smooth FSR 2x scheduler");
        }
        let output = crate::frame::output_interval();
        let ready =
            if output.is_none() && (crate::runtime_v2::pacing() || crate::runtime_v3::pacing()) {
                Instant::now()
            } else {
                now
            };
        let clock = p.clock.get_or_insert_with(Default::default);
        let [a, b] = if let Some(start) = start {
            crate::pacing::active_plus();
            *clock = smooth::Clock::default();
            // The generated picture lies halfway back to the frame before.
            let ready = Instant::now();
            p.motion
                .due(start, ready, blocked + drained)
                .map_or([ready; 2], |(due, step)| [due, due + step / 2])
        } else {
            clock.playback(ready, p.interval, false, output, drained)
        };
        p.waiting.push_back(picture(a, Shown::Generated(0)));
        p.waiting.push_back(picture(b, Shown::Kept));
    } else {
        p.show(host, picture(now, Shown::Generated(0)));
        let step = crate::frame::output_interval().unwrap_or(p.interval / (each + 1));
        for k in 1..each {
            p.waiting
                .push_back(picture(now + step * k, Shown::Generated(k as usize)));
        }
        p.waiting.push_back(picture(now + step * each, Shown::Kept));
    }
    drop(presenting);
    WAITING.notify_one();
    true
}

/// The swap chain's buffers are about to be made again: nothing of ours
/// waits to be shown, and no list of ours that names a buffer still runs.
pub(crate) fn before_resize() {
    let mut presenting = held(&PRESENTING);
    let Some(p) = presenting.as_mut() else { return };
    p.pause_proxy();
    p.drop_timed();
    DROPPED.fetch_add(p.waiting.len() as u64, Relaxed);
    p.waiting.clear();
    p.clock = None;
    p.anew = true;
    p.earlier = false;
    p.wait();
}

/// The thread that shows the pictures that wait, each at its time.
fn pacer() {
    crate::host::frame_thread();
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut presenting = held(&PRESENTING);
    loop {
        if let Some((queue, value)) = (presenting.as_ref())
            .and_then(|p| p.timed.as_ref())
            .and_then(|t| t.copied.clone())
        {
            // Without the lock: the title may come with its next frame.
            drop(presenting);
            queue.wait(value);
            presenting = held(&PRESENTING);
            if let Some(p) = presenting.as_mut()
                && p.timed.as_ref().and_then(|t| t.copied.as_ref()).is_some_and(|c| c.1 == value)
            {
                p.settle_timed();
            }
            continue;
        }
        let due = presenting
            .as_ref()
            .and_then(|p| {
                let timed = p.timed.as_ref().map(|t| t.pending.due);
                timed.or_else(|| p.waiting.front().map(|item| item.due))
            });
        presenting = match due {
            None => WAITING.wait(presenting).unwrap_or_else(|e| e.into_inner()),
            Some(at) => {
                let now = Instant::now();
                if at > now && presenting.as_ref().is_some_and(|p| p.clock.is_some() || p.timed.is_some()) {
                    // Do not keep the presentation lock during the precise wait.
                    drop(presenting);
                    crate::frame::pace_sleep((at - now).min(Duration::from_millis(8)));
                    held(&PRESENTING)
                } else if at > now {
                    WAITING
                        .wait_timeout(presenting, at - now)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                } else {
                    if let Some(p) = presenting.as_mut()
                        && p.timed.is_some()
                    {
                        p.show_timed(host);
                    } else if let Some(p) = presenting.as_mut()
                        && let Some(shown) = p.waiting.pop_front()
                    {
                        let _zone = vint_tracy::zone!("frame generation: show a waiting picture");
                        p.show(host, shown);
                    }
                    presenting
                }
            }
        };
    }
}

/// The report's line (diagnostics builds): what was counted since the last;
/// none for a stretch it was off all through.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let seconds = held(&LAST)
        .replace(Instant::now())
        .map_or(0.0, |last| last.elapsed().as_secs_f64());
    if generated_each() == 0 && TITLE_FRAMES.load(Relaxed) == 0 {
        return;
    }
    let take = |v: &AtomicU64| v.swap(0, Relaxed) as f64;
    let per_second = |v: f64| if seconds > 0.0 { v / seconds } else { 0.0 };
    let (presented, title) = (take(&PRESENTED), take(&TITLE_FRAMES));
    tracing::debug!(
        "  frame generation {}: per second {:.1} frames generated by FSR, {:.1} presented by \
         it, {:.1} of the title's frames; per frame of the title {:.2} input copies, {:.2} presented as they are \
         for no submitted dispatch, {:.2} for no camera, {:.2} read back at once, {:.2} failed \
         (generation, context or list), {:.2} resets, {:.2} of its own pictures shown late (the \
         next frame was there), {:.2} generated pictures let go; {} inputs of lists never submitted; since the \
         start {} FSR contexts made, {} input copy pairs",
        match generated_each() {
            0 => "off".to_owned(),
            n => format!("FSR {}x", n + 1),
        },
        per_second(take(&GENERATED)),
        per_second(presented),
        per_second(title),
        take(&COPIED) / frames,
        take(&NO_INPUTS) / frames,
        take(&NO_CAMERA) / frames,
        take(&STEPPED_ASIDE) / frames,
        take(&FAILED) / frames,
        take(&RESETS) / frames,
        take(&LATE) / frames,
        take(&DROPPED) / frames,
        UNSUBMITTED.swap(0, Relaxed),
        FEATURES.load(Relaxed),
        COPIES_MADE.load(Relaxed),
    );
}
