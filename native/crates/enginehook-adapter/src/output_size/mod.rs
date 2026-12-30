//! Seam `present/output-size`: the engine's output (display) size is the PC
//! client size, and its RAGE temporal upscaler draws the scene at that size.
//!
//! Decision: the settings manager apply calls the display apply at its only caller; that function reads the output size
//! from settings `+0x204/+0x208` and hands it to the one writer of the display size (read by the title's client request,
//! the display targets, the VRS image and the graphics context). The hook writes [`enginehook_contract::display::output`]
//! (the user's client resolution, default `TITLE_CLIENT`) into those two fields and runs the engine's own apply, so every
//! comparison and the resize event inside it see one consistent size.
//!
//! The second row replaces the temporal upscaler's scale function: the scene scale is 1.0 (scene = output = client), or
//! the title's own 2/3 under the menu's "Rockstar" upscaler ([`Scene::Title`]), read at each size query. The technique's
//! output scale is 1.0 in both cases (the title's own max(guard ? 1.0 : 2/3, scale) is 2/3 on PC): the title's TAA then
//! resolves the 2/3 scene to the output size.
//!
//! Below the output size the entity mask needs the title's own pass that draws
//! it at the output ([`mask_pass`]): only the FidelityFX technique runs it.
//!
//! The boot graphics block takes its output size from the same settings, but
//! the title then replaces it with the nearest of its five display modes
//! (largest 3840x2160). The boot-mode row keeps the size and takes the
//! mode's refresh rate only, so the display targets are made at the output
//! whatever its size.
//!
//! The output can change while the title runs, inside its frame reset
//! ([`resize`]); the window keeps its size and the present scales to it.
//!
//! The same hook sets the settings' legacy-UI flag and size (the authored
//! 3840x2160 layout, proved against the title's fwui reciprocals): the UI
//! root is then the authored size and the UI is drawn on its own plane at
//! that size, which the present composes into the output (contract,
//! "UI root at the authored size"). Every UI reader (layout, pause-map
//! cursor, UI targets) sees the console's 4K root, so nothing is rescaled.
//! On a start whose client is wider than 16:9 the root keeps the authored
//! height and takes the client's shape ([`wide::root`]): the title's own layout
//! puts its panes at the edges of the wider root; the pause-map cursor is
//! then published in its centred pane's units ([`wide::map_cursor`]), and
//! full-screen stretch canvases and the loading art keep their shape
//! ([`wide::wide_canvas`]).
//!
//! The screen's shape ([`wide::shape`]):
//! the title's projection takes the output's width over its height by itself;
//! the camera and gameplay code that asks for "the aspect" is pointed at that
//! same number, and animated cameras keep their angle at every shape.

mod install;
pub mod resize;
#[cfg(test)]
mod tests;
mod wide;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};

pub use install::{audit, install, install_table};

/// Seam of the output size.
pub const SEAM: &str = "present/output-size";

/// What the title's own temporal upscaler (technique type 6) draws the
/// scene at: part of the taken upscaler choice ([`crate::upscaler`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    /// Scale 1.0: scene = output (native; under FSR 4 the technique is not
    /// the active one).
    Output,
    /// The title's own scale (its immediate, 2/3): its TAA upscales to the
    /// output.
    Title,
}

/// The scene of the menu's upscaler choice.
pub fn scene_of(upscaler: enginehook_settings::model::Upscaler) -> Scene {
    match upscaler {
        enginehook_settings::model::Upscaler::Rockstar => Scene::Title,
        enginehook_settings::model::Upscaler::Native | enginehook_settings::model::Upscaler::Temporal => Scene::Output,
    }
}

/// The scene scale under [`Scene::Output`]: the scene at the output size.
pub const SCENE_SCALE: f32 = 1.0;
/// The technique's output scale: its output is the display size.
pub const OUTPUT_SCALE: f32 = 1.0;

/// The technique's two scale fields and the title's own scene scale (its
/// immediate, as bits), from the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Technique {
    pub scene_at: usize,
    pub output_at: usize,
    pub title_scale: u32,
}

static TECHNIQUE: OnceLock<Technique> = OnceLock::new();
/// The taken scene scale (bits; 0 = no choice taken yet).
static SCENE: AtomicU32 = AtomicU32::new(0);

pub(super) fn set_technique(technique: Technique) {
    let _ = TECHNIQUE.set(technique);
}

/// The scene scale under `scene`, as bits.
pub fn scene_bits(scene: Scene, technique: &Technique) -> u32 {
    match scene {
        Scene::Output => SCENE_SCALE.to_bits(),
        Scene::Title => technique.title_scale,
    }
}

/// Makes `scene` what the technique's next size query answers
/// ([`crate::upscaler::take`], its one caller).
pub(crate) fn take_scene(scene: Scene) -> Result<(), Refusal> {
    let technique = TECHNIQUE.get().ok_or(NO_SCENE)?;
    SCENE.store(scene_bits(scene, technique), Ordering::Release);
    Ok(())
}

/// Writes the technique's two scales.
///
/// # Safety
/// `object` is the title's temporal technique, at least `output_at + 4` bytes.
unsafe fn write_scales(object: *mut u8, technique: &Technique, scene: u32) {
    // SAFETY: the caller's object; the offsets are the row's fields.
    unsafe {
        object.add(technique.scene_at).cast::<u32>().write_unaligned(scene);
        object.add(technique.output_at).cast::<f32>().write_unaligned(OUTPUT_SCALE);
    }
}

/// The scales the next render and output size queries multiply the display
/// size by. Runs only in a size query (boot and the title's frame reset).
pub extern "system" fn technique_scales(object: *mut u8) {
    let scene = SCENE.load(Ordering::Acquire);
    let (Some(technique), true, false) = (TECHNIQUE.get(), scene != 0, object.is_null()) else {
        stop(SEAM, NO_SCENE);
    };
    // SAFETY: the technique object the title passed (vtable slot +0x48).
    unsafe { write_scales(object, technique, scene) };
}

/// The title's two ends of the entity mask, both `void(record*)` over the
/// technique's input record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MaskPass {
    /// The mask into its history.
    pub copy: usize,
    /// The mask resolved at the render size and drawn into the output-size pair,
    /// then the same copy.
    pub upscale: usize,
}

static MASK_PASS: OnceLock<MaskPass> = OnceLock::new();

pub(super) fn set_mask_pass(pass: MaskPass) {
    let _ = MASK_PASS.set(pass);
}

/// The function that ends the mask for a scene scale (bits). At the output size
/// the technique's resolve wrote the output pair itself. Below it, the title
/// binds the render-size pair to that resolve, and the output pair is written
/// by the title's pass alone.
fn mask_end(scene: u32, pass: &MaskPass) -> usize {
    if scene == SCENE_SCALE.to_bits() { pass.copy } else { pass.upscale }
}

/// In the place of the temporal technique's call of an engine function.
pub(super) extern "system" fn mask_pass(record: *mut u8) {
    let scene = SCENE.load(Ordering::Acquire);
    let (Some(pass), true) = (MASK_PASS.get(), scene != 0) else {
        stop(SEAM, NO_SCENE);
    };
    // SAFETY: a function of the verified rows, called with the argument the
    // title passed; both take the record alone.
    let end: extern "system" fn(*mut u8) = unsafe { std::mem::transmute::<usize, extern "system" fn(*mut u8)>(mask_end(scene, pass)) };
    end(record);
}

enginehook_telemetry::counters! {
    pub APPLY_CALLS = "output-size/settings-apply-calls";
}

pub(super) const APPLY_UNRESOLVED: Refusal = Refusal::new("output-size-apply-unresolved");
/// The size query ran before a choice was taken or the row installed.
const NO_SCENE: Refusal = Refusal::new("output-size-scene-not-taken");
pub(super) const NO_SETTINGS: Refusal = Refusal::new("output-size-settings-null");
pub(super) const EMPTY_OUTPUT: Refusal = Refusal::new("output-size-empty");

/// The engine apply and the two field offsets, set by `install` from the
/// row before any byte is patched.
static APPLY: AtomicUsize = AtomicUsize::new(0);
static WIDTH_AT: AtomicUsize = AtomicUsize::new(0);
static HEIGHT_AT: AtomicUsize = AtomicUsize::new(0);
static LEGACY: OnceLock<Legacy> = OnceLock::new();

/// The legacy-UI settings the hook writes, decoded once at install: the
/// flag's and the size's offsets in the settings block and the root's size
/// (the authored layout, or its height in the shape of a wider start).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Legacy {
    pub flag_at: usize,
    pub size_at: usize,
    pub size: (u32, u32),
}

pub(super) fn set_apply(address: usize, width_at: usize, height_at: usize, legacy: Legacy) {
    WIDTH_AT.store(width_at, Ordering::Relaxed);
    HEIGHT_AT.store(height_at, Ordering::Relaxed);
    let _ = LEGACY.set(legacy);
    APPLY.store(address, Ordering::Release);
}

/// The output size the engine is given: the display output fact, refused if
/// empty.
pub fn output_size(output: (u32, u32)) -> Result<(u32, u32), Refusal> {
    if output.0 == 0 || output.1 == 0 { Err(EMPTY_OUTPUT) } else { Ok(output) }
}

/// Writes `size` into the settings block's output fields.
///
/// # Safety
/// `settings` is the engine's settings block, at least `height_at + 4` bytes.
pub(super) unsafe fn write_size(settings: *mut u8, width_at: usize, height_at: usize, size: (u32, u32)) -> (u32, u32) {
    // SAFETY: the caller's block; the offsets are the row's fields.
    unsafe {
        let w = settings.add(width_at).cast::<u32>();
        let h = settings.add(height_at).cast::<u32>();
        let before = (w.read_unaligned(), h.read_unaligned());
        w.write_unaligned(size.0);
        h.write_unaligned(size.1);
        before
    }
}

/// Sets the legacy-UI flag (byte 1) and size in the settings block; answers
/// the flag and size before.
///
/// # Safety
/// `settings` is the engine's settings block, at least `size_at + 8` bytes.
pub(super) unsafe fn write_legacy(settings: *mut u8, legacy: &Legacy) -> (u8, (u32, u32)) {
    // SAFETY: the caller's block; the offsets are the rows' fields.
    unsafe {
        let flag = settings.add(legacy.flag_at);
        let before_flag = flag.read();
        flag.write(1);
        let before = write_size(settings, legacy.size_at, legacy.size_at + 4, legacy.size);
        (before_flag, before)
    }
}

/// The hook: the output size and the legacy-UI layout into the settings,
/// then the engine's own apply.
pub extern "system" fn settings_apply(settings: *mut u8, flag: u32) {
    enginehook_telemetry::count!(APPLY_CALLS);
    let apply = APPLY.load(Ordering::Acquire);
    if apply == 0 {
        stop(SEAM, APPLY_UNRESOLVED);
    }
    if settings.is_null() {
        stop(SEAM, NO_SETTINGS);
    }
    let size = output_size(enginehook_contract::display::output()).unwrap_or_else(|r| stop(SEAM, r));
    let (width_at, height_at) = (WIDTH_AT.load(Ordering::Relaxed), HEIGHT_AT.load(Ordering::Relaxed));
    // SAFETY: rcx of the verified call is manager + 0xC98, the settings block
    // the engine apply reads these two fields of.
    let before = unsafe { write_size(settings, width_at, height_at, size) };
    if before != size {
        tracing::info!(settings = ?before, output = ?size, "output-size: the engine output is the PC client");
    }
    let legacy = LEGACY.get().unwrap_or_else(|| stop(SEAM, APPLY_UNRESOLVED));
    // SAFETY: as above; the legacy fields sit below the output fields.
    let (legacy_flag, ui) = unsafe { write_legacy(settings, legacy) };
    if (legacy_flag, ui) != (1, legacy.size) {
        tracing::info!(legacy_flag, ui = ?ui, root = ?legacy.size, "output-size: the UI root is set (legacy-UI flag and size)");
    }
    // SAFETY: the engine apply inside the mapped image, decoded from the
    // verified call instruction; `void(settings*, u8 flag)`.
    let original: extern "system" fn(*mut u8, u32) =
        unsafe { std::mem::transmute::<usize, extern "system" fn(*mut u8, u32)>(apply) };
    original(settings, flag);
}
