//! Full-screen canvases and loading art on a root wider than the authored
//! layout. Nothing here is written with the authored root.
//!
//! **Stretch canvases** ("LOAD SAVED GAME?" and its like). Mode 1 divides the
//! view by the design on each axis. A canvas of the authored size in that mode
//! is drawn 1:1 on the authored root and stretched sideways on a wider one.
//! Where the design size is asked, such a canvas first gets the view's shape
//! at its own height: the two factors are then equal and the canvas still
//! covers the view.
//!
//! **Loading art.** The loading screens are movies whose stage is 16:9 and
//! whose scale mode (`+0xF0` of the movie, read in its view update) is 3, "no
//! border": the stage grows until it covers the view, which on a wider view
//! cuts its top and bottom. The mode is read as 1, "show all" (the whole
//! stage, centred), and since the art reaches past its stage the movie's view
//! gets the stage as its scissor rectangle.

use std::sync::OnceLock;
use std::sync::atomic::AtomicUsize;

use enginehook_contract::refusal::{Refusal, stop};

use crate::output_size::SEAM;

/// A hook ran before its row was installed.
const UNRESOLVED: Refusal = Refusal::new("output-size-wide-canvas-unresolved");

/// The stretch canvas's records, from the rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Canvas {
    /// The design size's address.
    pub getter: usize,
    /// The owner's fit record and that record's mode.
    pub fit_at: usize,
    pub mode_at: usize,
    /// The pane's "has its own design size" byte and that size (two f32).
    pub own_at: usize,
    pub design_at: usize,
    /// The mode that divides the view by the design on each axis.
    pub stretch: u32,
    pub authored: [f32; 2],
}

static CANVAS: OnceLock<Canvas> = OnceLock::new();

pub(in crate::output_size) fn set_canvas(canvas: Canvas) {
    let _ = CANVAS.set(canvas);
}

/// The width a stretch canvas of the authored `design` takes in `view`: the
/// view's shape at the design's height, when that is wider.
pub fn widened(authored: [f32; 2], design: [f32; 2], view: [f32; 2]) -> Option<f32> {
    if design != authored || view[1].is_nan() || view[1] <= 0.0 {
        return None;
    }
    let width = design[1] * view[0] / view[1];
    (width > design[0]).then_some(width)
}

/// Gives the pane's design the view's shape when it is a stretch canvas of
/// the authored size.
///
/// # Safety
/// `pane`, `owner` and `view` are the title's records at the fit's call.
pub(in crate::output_size) unsafe fn widen(canvas: &Canvas, pane: *mut u8, owner: *const u8, view: *const [f32; 2]) {
    // SAFETY: by this function's contract; the offsets are the rows' fields.
    unsafe {
        let fit = owner.add(canvas.fit_at).cast::<*const u8>().read_unaligned();
        if fit.is_null() || fit.add(canvas.mode_at).cast::<u32>().read_unaligned() != canvas.stretch {
            return;
        }
        if pane.add(canvas.own_at).read() == 0 {
            return;
        }
        let design = pane.add(canvas.design_at).cast::<[f32; 2]>();
        let now = design.read_unaligned();
        if let Some(width) = widened(canvas.authored, now, view.read_unaligned()) {
            design.write_unaligned([width, now[1]]);
        }
    }
}

pub extern "system" fn design_size(pane: *mut u8, owner: *const u8, view: *const [f32; 2]) -> *const [f32; 2] {
    let Some(canvas) = CANVAS.get() else { stop(SEAM, UNRESOLVED) };
    if !pane.is_null() && !owner.is_null() && !view.is_null() {
        // SAFETY: the registers of the verified call: the pane just tested
        // by the title, the function's two arguments.
        unsafe { widen(canvas, pane, owner, view) };
    }
    // SAFETY: the call's own target, `const f32 (*)[2] (pane*)`.
    let getter: extern "system" fn(*mut u8) -> *const [f32; 2] = unsafe { std::mem::transmute(canvas.getter) };
    getter(pane)
}

/// The stub standing for the call: `sub rsp, 28h; mov rdx, rbx; mov r8, rdi;
/// call [rip+5]; add rsp, 28h; ret`, then the hook's address.
pub fn design_stub(hook: usize) -> Vec<u8> {
    let mut c = vec![0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xDA, 0x49, 0x89, 0xF8];
    c.extend_from_slice(&[0xFF, 0x15, 0x05, 0x00, 0x00, 0x00]);
    c.extend_from_slice(&[0x48, 0x83, 0xC4, 0x28, 0xC3]);
    c.extend_from_slice(&(hook as u64).to_le_bytes());
    c
}

/// `mov eax, [rsi+d32]`: the view update's load of the scale mode.
pub const MODE_LOAD: [u8; 2] = [0x8B, 0x86];

/// The stub standing for the scale mode's load: the load, then `no_border`
/// read as `show_all` (`cmp eax, i8; jne +5; mov eax, i32; ret`). The title's
/// next instruction compares `rax` again.
pub fn mode_stub(load: &[u8], no_border: u8, show_all: u32) -> Vec<u8> {
    let mut c = load.to_vec();
    c.extend_from_slice(&[0x83, 0xF8, no_border, 0x75, 0x05, 0xB8]);
    c.extend_from_slice(&show_all.to_le_bytes());
    c.push(0xC3);
    c
}

/// The movie's fields, from the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Movie {
    /// The scale mode and the value that covers the view.
    pub mode_at: usize,
    pub no_border: u32,
    /// The view's `left, top, width, height` (four i32), its scissor
    /// rectangle (four i32) and its flags.
    pub view_at: usize,
    pub scissor_at: usize,
    pub flags_at: usize,
    /// The flag that turns the scissor rectangle on.
    pub use_scissor: u32,
    /// The stage's shape.
    pub stage: (i32, i32),
}

static MOVIE: OnceLock<Movie> = OnceLock::new();
/// The view update itself, behind the detour.
pub(in crate::output_size) static VIEW_UPDATE: AtomicUsize = AtomicUsize::new(0);

pub(in crate::output_size) fn set_movie(movie: Movie) {
    let _ = MOVIE.set(movie);
}

/// The stage of shape `stage` centred in a view `left, top, width, height`
/// that is wider than it: the scissor rectangle. `None` when the view is not
/// wider.
pub fn stage_rect(view: [i32; 4], stage: (i32, i32)) -> Option<[i32; 4]> {
    let [left, top, width, height] = view;
    if width <= 0 || height <= 0 || stage.0 <= 0 || stage.1 <= 0 {
        return None;
    }
    let wide = i32::try_from(i64::from(height) * i64::from(stage.0) / i64::from(stage.1)).ok()?;
    (wide < width).then(|| [left + (width - wide) / 2, top, wide, height])
}

/// Clips a covering movie to its stage.
///
/// # Safety
/// `movie` is the title's movie at its view update.
pub(in crate::output_size) unsafe fn clip(fields: &Movie, movie: *mut u8) {
    // SAFETY: by this function's contract; the offsets are the row's fields.
    unsafe {
        if movie.add(fields.mode_at).cast::<u32>().read_unaligned() != fields.no_border {
            return;
        }
        let view = movie.add(fields.view_at).cast::<[i32; 4]>().read_unaligned();
        if let Some(rect) = stage_rect(view, fields.stage) {
            movie.add(fields.scissor_at).cast::<[i32; 4]>().write_unaligned(rect);
            let flags = movie.add(fields.flags_at).cast::<u32>();
            flags.write_unaligned(flags.read_unaligned() | fields.use_scissor);
        }
    }
}

/// The movie's view update.
pub extern "system" fn view_update(movie: *mut u8) -> u32 {
    let original = VIEW_UPDATE.load(std::sync::atomic::Ordering::Acquire);
    let (Some(fields), true) = (MOVIE.get(), original != 0) else { stop(SEAM, UNRESOLVED) };
    if !movie.is_null() {
        // SAFETY: the function's own argument.
        unsafe { clip(fields, movie) };
    }
    // SAFETY: the detour's copy of the function's entry, `int (movie*)`.
    let update: extern "system" fn(*mut u8) -> u32 = unsafe { std::mem::transmute(original) };
    update(movie)
}
