//! Site rows and installation of the output-size seam: every row is verified
//! against the loaded image first, then the call is redirected and the
//! technique's scale function replaced.
//!
//! - `settings-apply-call`: a 5-byte `call rel32` goes to [`settings_apply`];
//!   `apply_rva` must equal the call's own target; `width_offset` and
//!   `height_offset` are the settings block's output fields,
//!   `legacy_flag_offset` and `legacy_size_offset` its legacy-UI flag and size.
//! - `technique-scales`: the whole of an engine function; `old` must equal the
//!   scene-scale immediate, the call must reach `guard_rva` and the `vmaxss`
//!   read the scene scale's field. The function is replaced by
//!   [`technique_scales`], which writes the same two fields.
//! - `ui-root-block`: the UI block builder's reads of the legacy flag and
//!   size (read only); their displacements must be the apply row's offsets.
//! - `ui-layout-scale`: the title's fwui layout `vmulss` pair, read only:
//!   their rip targets must be `constants_rva` and `+4`; install requires the
//!   two f32 there to be `1 / authored`, the size the legacy size is set to.
//! - `boot-mode-copy`: `vmovups xmm0, [rax]; vmovups [rsi+d32], xmm0` (12
//!   bytes), the nearest display mode of the title's table (size and refresh
//!   rate) over the boot block's output; `d32` must be `size_offset`. It
//!   becomes a copy of the refresh rate alone, so the output keeps its size.
//! - `current-settings-call` (read only), `display-targets-call`: 5-byte
//!   calls to `target_rva`; the second goes to [`display_targets`].
//! - `display-targets-choice`, `display-targets-count`: read only; their rip
//!   operands are the addresses [`resize::Targets`](super::resize::Targets)
//!   holds, `target_rva` the function that makes the targets.
//! - `device-aspect-store` (read only), `camera-aspect-load`,
//!   `animated-fov-aspect`: the screen's shape, [`super::wide::shape`].
//! - `map-cursor-write`: a binding write (`vmovss xmm1, [rbx..]` + `lea`)
//!   becomes a call to a stub that transforms the value; `map-cursor-read`: a
//!   pixel read `vmovsd xmmN, [base + binding_offset]` becomes a call to a
//!   stub that loads `norm_offset` times the root; `map-cursor-pass`: one
//!   instruction replaced by `new` (same length). Written only for a root
//!   other than the authored one ([`super::wide::map_cursor`]).
//! - `canvas-*` and `movie-*`: stretch canvases and loading art on such a
//!   root ([`super::wide::wide_canvas`]); five read-only rows give the records'
//!   offsets, `canvas-design-call` and `movie-scale-mode` become calls to
//!   stubs, `movie-view-update` is detoured.
//! - `mask-copy-call`: the temporal technique's 5-byte call to `target_rva`
//!   goes to [`mask_pass`]; `mask-upscale-pass` (read only) is the function
//!   that hook runs instead below the output size: `call resolve_rva`, then a
//!   tail jump to `copy_rva`, which must be the call's own target.

use enginehook_contract::refusal::Refusal;
pub use enginehook_seam::call_target;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable, decode_hex};
use enginehook_seam::{call_site, call_stub, detour, patch, replace};

use super::resize::{Targets, display_targets, set_targets};
use super::wide::map_cursor::{self, CursorPlan};
use super::wide::shape;
use super::wide::wide_canvas::{self, Canvas, Movie};
use super::{Legacy, MaskPass, SEAM, Technique, mask_pass, set_apply, set_mask_pass, set_technique, settings_apply, technique_scales};

const ROWS: &str = include_str!("../../sites/output-size.toml");

const BAD_TABLE: Refusal = Refusal::new("output-size-site-table");
const BAD_IMAGE: Refusal = Refusal::new("output-size-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("output-size-site-row");
const BAD_BYTES: Refusal = Refusal::new("output-size-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("output-size-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };
/// The image's layout reciprocals differ from the row's authored size.
pub(super) const BAD_CONSTANTS: Refusal = Refusal::new("output-size-ui-layout-constants");

/// `technique-scales`, the whole function: `push rsi; sub rsp, 20h; mov rsi,
/// rcx` (8), `mov dword [rcx+d32], imm32` (10), `call rel32` (5), `vmaxss xmm0,
/// xmm0, [rsi+d32]` (8), `vmovss [rsi+d32], xmm0` (8), epilogue (6).
const SCALES_LEN: usize = 45;
/// Its first whole instructions: what the replacement's jump covers.
pub const SCALES_ENTRY: [u8; 8] = [0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE];
const SCALES_EXIT: [u8; 6] = [0x48, 0x83, 0xC4, 0x20, 0x5E, 0xC3];
/// `mov dword [rcx+d32], imm32`.
const MOV_RCX: [u8; 2] = [0xC7, 0x81];
const MAXSS_RSI: [u8; 4] = [0xC5, 0xFA, 0x5F, 0x86];
const MOVSS_TO_RSI: [u8; 4] = [0xC5, 0xFA, 0x11, 0x86];

/// `vmulss xmm, xmm, [rip+d32]` (VEX `c5 .. 59`, mod 00 rm 101).
const MULSS_RIP_LEN: usize = 8;

/// The UI block builder's legacy reads (33 bytes): the flag load
/// `mov r8b, [rax+d32]` at 0, `cmovnz ecx, [rax+d32]` (width) at 10 and
/// `cmovnz edx, [rax+d32]` (height) at 26; the bytes between are the `test`,
/// the width store and `mov rcx, rsi`.
const ROOT_BLOCK_LEN: usize = 33;
const FLAG_LOAD: [u8; 3] = [0x44, 0x8A, 0x80];
const CMOV_ECX: [u8; 3] = [0x0F, 0x45, 0x88];
const CMOV_EDX: [u8; 3] = [0x0F, 0x45, 0x90];

/// `boot-mode-copy`: `vmovups xmm0, [rax]` (4), `vmovups [rsi+d32], xmm0` (8).
const MODE_COPY_LEN: usize = 12;
const MOVUPS_FROM_RAX: [u8; 4] = [0xC5, 0xF8, 0x10, 0x00];
const MOVUPS_TO_RSI: [u8; 4] = [0xC5, 0xF8, 0x11, 0x86];
/// `mov rax, [rax+8]`: the mode's refresh rate, after its width and height.
const MOV_RAX_RATE: [u8; 4] = [0x48, 0x8B, 0x40, 0x08];
/// `mov [rsi+d32], rax`.
const MOV_TO_RSI: [u8; 3] = [0x48, 0x89, 0x86];
const NOP: u8 = 0x90;

/// `display-targets-choice`: `mov rax, [rip+d32]` (7), `cmp qword [rax], 0`,
/// `setne al` (7), `cmp byte [rip+d32], al` (6).
const CHOICE_LEN: usize = 20;
const MOV_RAX_RIP: [u8; 3] = [0x48, 0x8B, 0x05];
const CHOICE_TEST: [u8; 7] = [0x48, 0x83, 0x38, 0x00, 0x0F, 0x95, 0xC0];
const CMP_RIP_AL: [u8; 2] = [0x38, 0x05];
/// `display-targets-count`: `call rel32` (5), `mov eax, [rip+d32]` (6),
/// `mov [rip+d32], eax` (6).
const COUNT_LEN: usize = 17;
const MOV_EAX_RIP: [u8; 2] = [0x8B, 0x05];
const MOV_RIP_EAX: [u8; 2] = [0x89, 0x05];

/// `canvas-fit-entry`: `mov rbx, rcx; mov rdi, rdx`.
const CANVAS_ENTRY: [u8; 6] = [0x48, 0x89, 0xCB, 0x48, 0x89, 0xD7];
/// `mov rcx, [rbx+d32]` and `lea rdx, [rcx+d32]`.
const MOV_RCX_RBX: [u8; 3] = [0x48, 0x8B, 0x8B];
const LEA_RDX_RCX: [u8; 3] = [0x48, 0x8D, 0x91];
/// `movie-view-update`: `push rsi; push rdi; push rbp; push rbx; sub rsp, 0C8h`.
const MOVIE_ENTRY: [u8; 11] = [0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xC8, 0x00, 0x00, 0x00];

/// `mask-upscale-pass`: `push rsi; sub rsp, 20h; mov rsi, rcx` (8), `call
/// rel32` (5), `mov rcx, rsi; add rsp, 20h; pop rsi` (8), `jmp rel32` (5).
const MASK_PASS_LEN: usize = 26;
const MASK_PASS_EXIT: [u8; 8] = [0x48, 0x89, 0xF1, 0x48, 0x83, 0xC4, 0x20, 0x5E];

pub enum Row<'a> {
    Apply { rva: usize, bytes: &'a [u8], apply_rva: usize, width_at: usize, height_at: usize, flag_at: usize, size_at: usize },
    Scales { rva: usize, bytes: &'a [u8], technique: Technique },
    RootBlock { rva: usize, bytes: &'a [u8], flag_at: usize, size_at: usize },
    Layout { rva: usize, bytes: &'a [u8], constants_rva: usize, authored: (u32, u32) },
    ModeCopy { rva: usize, bytes: &'a [u8], new: [u8; MODE_COPY_LEN] },
    CurrentSettings { rva: usize, bytes: &'a [u8], target_rva: usize },
    TargetsCall { rva: usize, bytes: &'a [u8; 5], target_rva: usize },
    TargetsChoice { rva: usize, bytes: &'a [u8], ui_list_rva: usize, ui_plane_rva: usize },
    TargetsCount { rva: usize, bytes: &'a [u8], to_make_rva: usize, live_rva: usize },
    /// The apply's store of the device's aspect (read only).
    DeviceAspect { rva: usize, bytes: &'a [u8], aspect_rva: usize },
    /// The camera code's aspect load: `new` reads the device's aspect.
    CameraAspect { rva: usize, bytes: &'a [u8], getter: shape::Getter },
    /// The animated camera's aspect step with its branch always taken.
    AnimatedFov { rva: usize, bytes: &'a [u8], aspect_rva: usize, new: [u8; shape::ANIMATED_LEN] },
    /// The pause-map cursor's binding write of one axis.
    CursorWrite { rva: usize, bytes: &'a [u8], load_len: usize, axis: usize },
    /// A logic read of the cursor's pixels.
    CursorRead { rva: usize, bytes: &'a [u8], register: u8, norm_offset: u32 },
    /// The pixel pair handed to the map instance.
    CursorPass { rva: usize, bytes: &'a [u8], new: Vec<u8> },
    /// The fit's owner and view kept in `rbx` and `rdi` (read only).
    CanvasEntry { rva: usize, bytes: &'a [u8] },
    /// The fit's call for the pane's design size.
    CanvasCall { rva: usize, bytes: &'a [u8], getter_rva: usize },
    /// The owner's fit record handed to the scale function (read only).
    CanvasFit { rva: usize, bytes: &'a [u8], fit_at: usize },
    /// The design size's getter, whole (read only).
    CanvasGetter { rva: usize, bytes: &'a [u8], own_at: usize, design_at: usize },
    /// The fit record's mode load (read only).
    CanvasMode { rva: usize, bytes: &'a [u8], mode_at: usize, stretch: u32 },
    /// The movie's view update entry.
    MovieUpdate { rva: usize, bytes: &'a [u8], movie: Movie },
    /// The view update's load of the scale mode.
    MovieMode { rva: usize, bytes: &'a [u8], mode_at: usize, no_border: u8, show_all: u32 },
    /// The temporal technique's call of the mask's copy into its history.
    MaskCopy { rva: usize, bytes: &'a [u8; 5], copy_rva: usize },
    /// The title's mask pass for a scene below the output size (read only).
    MaskUpscale { rva: usize, bytes: &'a [u8], copy_rva: usize },
}

impl Row<'_> {
    pub fn span(&self) -> (usize, usize) {
        let (rva, bytes) = self.site();
        (rva, bytes.len())
    }

    fn site(&self) -> (usize, &[u8]) {
        match self {
            Row::Apply { rva, bytes, .. }
            | Row::Scales { rva, bytes, .. }
            | Row::RootBlock { rva, bytes, .. }
            | Row::Layout { rva, bytes, .. }
            | Row::ModeCopy { rva, bytes, .. }
            | Row::CurrentSettings { rva, bytes, .. }
            | Row::TargetsChoice { rva, bytes, .. }
            | Row::TargetsCount { rva, bytes, .. }
            | Row::DeviceAspect { rva, bytes, .. }
            | Row::CameraAspect { rva, bytes, .. }
            | Row::AnimatedFov { rva, bytes, .. }
            | Row::CursorWrite { rva, bytes, .. }
            | Row::CursorRead { rva, bytes, .. }
            | Row::CursorPass { rva, bytes, .. }
            | Row::CanvasEntry { rva, bytes }
            | Row::CanvasCall { rva, bytes, .. }
            | Row::CanvasFit { rva, bytes, .. }
            | Row::CanvasGetter { rva, bytes, .. }
            | Row::CanvasMode { rva, bytes, .. }
            | Row::MovieUpdate { rva, bytes, .. }
            | Row::MovieMode { rva, bytes, .. }
            | Row::MaskUpscale { rva, bytes, .. } => (*rva, bytes),
            Row::TargetsCall { rva, bytes, .. } | Row::MaskCopy { rva, bytes, .. } => (*rva, &bytes[..]),
        }
    }

    /// Whether install writes this row (the others are read only).
    pub fn writes(&self) -> bool {
        matches!(
            self,
            Row::Apply { .. }
                | Row::Scales { .. }
                | Row::ModeCopy { .. }
                | Row::TargetsCall { .. }
                | Row::CameraAspect { .. }
                | Row::AnimatedFov { .. }
                | Row::CursorWrite { .. }
                | Row::CursorRead { .. }
                | Row::CursorPass { .. }
                | Row::CanvasCall { .. }
                | Row::MovieUpdate { .. }
                | Row::MovieMode { .. }
                | Row::MaskCopy { .. }
        )
    }
}

/// The `d32` after a four-byte prefix at `at`, if `bytes` has `op` there.
fn disp_after4(bytes: &[u8], at: usize, op: [u8; 4]) -> Option<usize> {
    if bytes.get(at..at + 4)? != op {
        return None;
    }
    usize::try_from(i32::from_le_bytes(bytes.get(at + 4..at + 8)?.try_into().ok()?)).ok()
}

/// The rip target of a `vmulss xmm, xmm, [rip+d32]` at `rva`.
fn mulss_rip_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    if bytes.len() != MULSS_RIP_LEN || bytes[0] != 0xC5 || bytes[2] != 0x59 || bytes[3] & 0xC7 != 0x05 {
        return None;
    }
    let disp = i32::from_le_bytes(bytes[4..8].try_into().ok()?);
    usize::try_from((rva + MULSS_RIP_LEN) as i64 + i64::from(disp)).ok()
}

/// The `d32` after a three-byte opcode prefix at `at`, if `bytes` has `op` there.
fn disp_after(bytes: &[u8], at: usize, op: [u8; 3]) -> Option<usize> {
    if bytes.get(at..at + 3)? != op {
        return None;
    }
    usize::try_from(i32::from_le_bytes(bytes.get(at + 3..at + 7)?.try_into().ok()?)).ok()
}

/// The rip target of the instruction at `at` of `len` bytes that starts with
/// `op` and ends with its `d32`.
fn rip_target(rva: usize, bytes: &[u8], at: usize, len: usize, op: &[u8]) -> Option<usize> {
    let instruction = bytes.get(at..at + len)?;
    if op.len() + 4 != len || !instruction.starts_with(op) {
        return None;
    }
    let disp = i32::from_le_bytes(instruction[op.len()..].try_into().ok()?);
    usize::try_from((rva + at + len) as i64 + i64::from(disp)).ok()
}

fn int(entry: &SiteEntry, key: &str) -> Result<usize, Refusal> {
    entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("settings-apply-call") => {
            let apply_rva = int(entry, "apply_rva")?;
            let (width_at, height_at) = (int(entry, "width_offset")?, int(entry, "height_offset")?);
            let (flag_at, size_at) = (int(entry, "legacy_flag_offset")?, int(entry, "legacy_size_offset")?);
            if bytes.len() != 5
                || call_target(rva, bytes) != Some(apply_rva)
                || height_at != width_at + 4
                || size_at + 8 > width_at
                || flag_at >= size_at
            {
                return Err(BAD_ROW);
            }
            Ok(Row::Apply { rva, bytes, apply_rva, width_at, height_at, flag_at, size_at })
        }
        Some("technique-scales") => {
            let title_scale = u32::try_from(int(entry, "old")?).map_err(|_| BAD_ROW)?;
            if bytes.len() != SCALES_LEN
                || bytes[..8] != SCALES_ENTRY
                || bytes[8..10] != MOV_RCX
                || bytes[14..18] != title_scale.to_le_bytes()
                || call_target(rva + 18, &bytes[18..23]) != Some(int(entry, "guard_rva")?)
                || bytes[39..] != SCALES_EXIT
            {
                return Err(BAD_ROW);
            }
            let scene_at = usize::try_from(i32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]])).map_err(|_| BAD_ROW)?;
            let read_at = disp_after4(bytes, 23, MAXSS_RSI).ok_or(BAD_ROW)?;
            let output_at = disp_after4(bytes, 31, MOVSS_TO_RSI).ok_or(BAD_ROW)?;
            if read_at != scene_at || output_at == scene_at {
                return Err(BAD_ROW);
            }
            Ok(Row::Scales { rva, bytes, technique: Technique { scene_at, output_at, title_scale } })
        }
        Some("ui-root-block") => {
            if bytes.len() != ROOT_BLOCK_LEN {
                return Err(BAD_ROW);
            }
            let flag_at = disp_after(bytes, 0, FLAG_LOAD).ok_or(BAD_ROW)?;
            let width = disp_after(bytes, 10, CMOV_ECX).ok_or(BAD_ROW)?;
            let height = disp_after(bytes, 26, CMOV_EDX).ok_or(BAD_ROW)?;
            if height != width + 4 {
                return Err(BAD_ROW);
            }
            Ok(Row::RootBlock { rva, bytes, flag_at, size_at: width })
        }
        Some("ui-layout-scale") => {
            let constants_rva = int(entry, "constants_rva")?;
            let authored = (
                u32::try_from(int(entry, "authored_width")?).map_err(|_| BAD_ROW)?,
                u32::try_from(int(entry, "authored_height")?).map_err(|_| BAD_ROW)?,
            );
            if bytes.len() != 2 * MULSS_RIP_LEN
                || authored.0 == 0
                || authored.1 == 0
                || mulss_rip_target(rva, &bytes[..MULSS_RIP_LEN]) != Some(constants_rva)
                || mulss_rip_target(rva + MULSS_RIP_LEN, &bytes[MULSS_RIP_LEN..]) != Some(constants_rva + 4)
            {
                return Err(BAD_ROW);
            }
            Ok(Row::Layout { rva, bytes, constants_rva, authored })
        }
        Some("boot-mode-copy") => {
            let size_at = int(entry, "size_offset")?;
            if bytes.len() != MODE_COPY_LEN
                || bytes[..4] != MOVUPS_FROM_RAX
                || disp_after4(bytes, 4, MOVUPS_TO_RSI) != Some(size_at)
            {
                return Err(BAD_ROW);
            }
            let rate_at = u32::try_from(size_at + 8).map_err(|_| BAD_ROW)?;
            let mut new = [NOP; MODE_COPY_LEN];
            new[..4].copy_from_slice(&MOV_RAX_RATE);
            new[4..7].copy_from_slice(&MOV_TO_RSI);
            new[7..11].copy_from_slice(&rate_at.to_le_bytes());
            Ok(Row::ModeCopy { rva, bytes, new })
        }
        Some(form @ ("current-settings-call" | "display-targets-call" | "mask-copy-call")) => {
            let bytes: &[u8; 5] = bytes.try_into().map_err(|_| BAD_ROW)?;
            let target_rva = int(entry, "target_rva")?;
            if call_target(rva, bytes) != Some(target_rva) {
                return Err(BAD_ROW);
            }
            Ok(match form {
                "current-settings-call" => Row::CurrentSettings { rva, bytes, target_rva },
                "mask-copy-call" => Row::MaskCopy { rva, bytes, copy_rva: target_rva },
                _ => Row::TargetsCall { rva, bytes, target_rva },
            })
        }
        Some("display-targets-choice") => {
            let ui_list_rva = rip_target(rva, bytes, 0, 7, &MOV_RAX_RIP).ok_or(BAD_ROW)?;
            let ui_plane_rva = rip_target(rva, bytes, 14, 6, &CMP_RIP_AL).ok_or(BAD_ROW)?;
            if bytes.len() != CHOICE_LEN || bytes[7..14] != CHOICE_TEST {
                return Err(BAD_ROW);
            }
            Ok(Row::TargetsChoice { rva, bytes, ui_list_rva, ui_plane_rva })
        }
        Some("display-targets-count") => {
            let to_make_rva = rip_target(rva, bytes, 5, 6, &MOV_EAX_RIP).ok_or(BAD_ROW)?;
            let live_rva = rip_target(rva, bytes, 11, 6, &MOV_RIP_EAX).ok_or(BAD_ROW)?;
            if bytes.len() != COUNT_LEN || call_target(rva, &bytes[..5]) != Some(int(entry, "target_rva")?) || to_make_rva == live_rva {
                return Err(BAD_ROW);
            }
            Ok(Row::TargetsCount { rva, bytes, to_make_rva, live_rva })
        }
        Some("device-aspect-store") => {
            let aspect_rva = shape::device_aspect(rva, bytes, int(entry, "width_rva")?, int(entry, "height_rva")?).ok_or(BAD_ROW)?;
            Ok(Row::DeviceAspect { rva, bytes, aspect_rva })
        }
        Some("camera-aspect-load") => {
            let getter = shape::getter(rva, bytes, int(entry, "cached_rva")?).ok_or(BAD_ROW)?;
            Ok(Row::CameraAspect { rva, bytes, getter })
        }
        Some("animated-fov-aspect") => {
            let aspect_rva = int(entry, "aspect_rva")?;
            let calls = [aspect_rva, int(entry, "same_shape_rva")?, int(entry, "nearest_shape_rva")?];
            let new = shape::animated(rva, bytes, calls).ok_or(BAD_ROW)?;
            Ok(Row::AnimatedFov { rva, bytes, aspect_rva, new })
        }
        Some("map-cursor-write") => {
            let (load_len, axis) = (int(entry, "load_len")?, int(entry, "axis")?);
            if axis > 1 || !map_cursor::write_shape(bytes, load_len) {
                return Err(BAD_ROW);
            }
            Ok(Row::CursorWrite { rva, bytes, load_len, axis })
        }
        Some("map-cursor-read") => {
            let binding = u32::try_from(int(entry, "binding_offset")?).map_err(|_| BAD_ROW)?;
            let norm_offset = u32::try_from(int(entry, "norm_offset")?).map_err(|_| BAD_ROW)?;
            let register = map_cursor::read_register(bytes, binding).ok_or(BAD_ROW)?;
            Ok(Row::CursorRead { rva, bytes, register, norm_offset })
        }
        Some("map-cursor-pass") => {
            let new = entry.fields.get("new").and_then(|f| f.as_str()).and_then(|hex| decode_hex(hex).ok()).ok_or(BAD_ROW)?;
            if new.len() != bytes.len() || new[..3] != bytes[..3] || new[4..] != bytes[4..] {
                return Err(BAD_ROW);
            }
            Ok(Row::CursorPass { rva, bytes, new })
        }
        Some("canvas-fit-entry") => {
            if bytes != CANVAS_ENTRY { Err(BAD_ROW) } else { Ok(Row::CanvasEntry { rva, bytes }) }
        }
        Some("canvas-design-call") => {
            let getter_rva = int(entry, "getter_rva")?;
            if call_target(rva, bytes) != Some(getter_rva) {
                return Err(BAD_ROW);
            }
            Ok(Row::CanvasCall { rva, bytes, getter_rva })
        }
        Some("canvas-fit-object") => {
            let fit_at = disp_after(bytes, 0, MOV_RCX_RBX).ok_or(BAD_ROW)?;
            if bytes.len() != 12 || call_target(rva + 7, &bytes[7..]) != Some(int(entry, "fit_rva")?) {
                return Err(BAD_ROW);
            }
            Ok(Row::CanvasFit { rva, bytes, fit_at })
        }
        Some("canvas-design-getter") => {
            // cmp byte [rcx+d32], 0; lea rdx, [rcx+d32]; lea rax, [rip+d32]; cmovne rax, rdx; ret.
            let whole = bytes.len() == 26
                && bytes[..2] == [0x80, 0xB9]
                && bytes[6] == 0
                && bytes[14..17] == [0x48, 0x8D, 0x05]
                && bytes[21..] == [0x48, 0x0F, 0x45, 0xC2, 0xC3];
            let own_at = usize::try_from(i32::from_le_bytes(bytes.get(2..6).ok_or(BAD_ROW)?.try_into().map_err(|_| BAD_ROW)?));
            let (Ok(own_at), Some(design_at), true) = (own_at, disp_after(bytes, 7, LEA_RDX_RCX), whole) else {
                return Err(BAD_ROW);
            };
            Ok(Row::CanvasGetter { rva, bytes, own_at, design_at })
        }
        Some("canvas-fit-mode") => {
            // test rcx, rcx; je +0Ch; mov ecx, [rcx+d8].
            if bytes.len() != 8 || bytes[..7] != [0x48, 0x85, 0xC9, 0x74, 0x0C, 0x8B, 0x49] || bytes[7] >= 0x80 {
                return Err(BAD_ROW);
            }
            let stretch = u32::try_from(int(entry, "stretch_mode")?).map_err(|_| BAD_ROW)?;
            Ok(Row::CanvasMode { rva, bytes, mode_at: usize::from(bytes[7]), stretch })
        }
        Some("movie-view-update") => {
            let small = |key: &str| int(entry, key).and_then(|v| i32::try_from(v).map_err(|_| BAD_ROW));
            let movie = Movie {
                mode_at: 0,
                no_border: 0,
                view_at: int(entry, "view_offset")?,
                scissor_at: int(entry, "scissor_offset")?,
                flags_at: int(entry, "flags_offset")?,
                use_scissor: u32::try_from(int(entry, "use_scissor")?).map_err(|_| BAD_ROW)?,
                stage: (small("stage_width")?, small("stage_height")?),
            };
            // The view's four i32, then the scissor's four, then the flags.
            let laid = movie.scissor_at == movie.view_at + 16 && movie.flags_at == movie.scissor_at + 16;
            if bytes != MOVIE_ENTRY || !laid || movie.use_scissor == 0 || movie.stage.0 <= 0 || movie.stage.1 <= 0 {
                return Err(BAD_ROW);
            }
            Ok(Row::MovieUpdate { rva, bytes, movie })
        }
        Some("movie-scale-mode") => {
            let mode_at = (bytes.len() == 6 && bytes[..2] == wide_canvas::MODE_LOAD)
                .then(|| usize::try_from(i32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]])).ok())
                .flatten()
                .ok_or(BAD_ROW)?;
            let no_border = u8::try_from(int(entry, "no_border")?).map_err(|_| BAD_ROW)?;
            let show_all = u32::try_from(int(entry, "show_all")?).map_err(|_| BAD_ROW)?;
            if no_border >= 0x80 || show_all == u32::from(no_border) {
                return Err(BAD_ROW);
            }
            Ok(Row::MovieMode { rva, bytes, mode_at, no_border, show_all })
        }
        Some("mask-upscale-pass") => {
            let copy_rva = rip_target(rva, bytes, 21, 5, &[0xE9]).ok_or(BAD_ROW)?;
            if bytes.len() != MASK_PASS_LEN
                || bytes[..8] != SCALES_ENTRY
                || call_target(rva + 8, &bytes[8..13]) != Some(int(entry, "resolve_rva")?)
                || bytes[13..21] != MASK_PASS_EXIT
                || copy_rva != int(entry, "copy_rva")?
            {
                return Err(BAD_ROW);
            }
            Ok(Row::MaskUpscale { rva, bytes, copy_rva })
        }
        _ => Err(BAD_ROW),
    }
}

/// The mask's two functions from their two rows, once each: the pass must end
/// in the copy the technique calls.
fn mask_plan(rows: &[Row<'_>], image_base: usize) -> Result<MaskPass, Refusal> {
    let (mut copy, mut upscale) = (None, None);
    for row in rows {
        match *row {
            Row::MaskCopy { copy_rva, .. } if copy.is_none() => copy = Some(copy_rva),
            Row::MaskUpscale { rva, copy_rva, .. } if upscale.is_none() => upscale = Some((rva, copy_rva)),
            Row::MaskCopy { .. } | Row::MaskUpscale { .. } => return Err(BAD_ROW),
            _ => {}
        }
    }
    match (copy, upscale) {
        (Some(copy), Some((upscale, tail))) if copy == tail => Ok(MaskPass { copy: image_base + copy, upscale: image_base + upscale }),
        _ => Err(BAD_ROW),
    }
}

/// The camera code's aspect load pointed at the device's aspect: the three
/// shape rows, once each, and the animated camera asking that same load.
fn shape_plan(rows: &[Row<'_>]) -> Result<[u8; shape::GETTER_LEN], Refusal> {
    let (mut device, mut camera, mut animated) = (None, None, None);
    for row in rows {
        match *row {
            Row::DeviceAspect { aspect_rva, .. } if device.is_none() => device = Some(aspect_rva),
            Row::CameraAspect { rva, getter, .. } if camera.is_none() => camera = Some((rva, getter)),
            Row::AnimatedFov { aspect_rva, .. } if animated.is_none() => animated = Some(aspect_rva),
            Row::DeviceAspect { .. } | Row::CameraAspect { .. } | Row::AnimatedFov { .. } => return Err(BAD_ROW),
            _ => {}
        }
    }
    let (Some(device), Some((rva, getter)), Some(asked)) = (device, camera, animated) else {
        return Err(BAD_ROW);
    };
    if asked != rva {
        return Err(BAD_ROW);
    }
    getter.reading(rva, device).ok_or(BAD_ROW)
}

/// One row of each form, and the block reads at the apply row's offsets.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let count = |f: fn(&Row<'_>) -> bool| rows.iter().filter(|r| f(r)).count();
    let counts = (
        count(|r| matches!(r, Row::Apply { .. })),
        count(|r| matches!(r, Row::Scales { .. })),
        count(|r| matches!(r, Row::RootBlock { .. })),
        count(|r| matches!(r, Row::Layout { .. })),
        count(|r| matches!(r, Row::ModeCopy { .. })),
    );
    let cursor = (
        count(|r| matches!(r, Row::CursorWrite { axis: 0, .. })),
        count(|r| matches!(r, Row::CursorWrite { axis: 1, .. })),
        count(|r| matches!(r, Row::CursorRead { .. })),
        count(|r| matches!(r, Row::CursorPass { .. })),
    );
    if counts != (1, 1, 1, 1, 1) || cursor != (1, 1, 5, 1) || rows.len() != 29 {
        return Err(BAD_ROW);
    }
    canvas_plan(rows, 0)?;
    targets_plan(rows, 0)?;
    shape_plan(rows)?;
    mask_plan(rows, 0)?;
    let apply = rows.iter().find_map(|r| match r {
        Row::Apply { flag_at, size_at, .. } => Some((*flag_at, *size_at)),
        _ => None,
    });
    let block = rows.iter().find_map(|r| match r {
        Row::RootBlock { flag_at, size_at, .. } => Some((*flag_at, *size_at)),
        _ => None,
    });
    if apply == block { Ok(()) } else { Err(BAD_ROW) }
}

/// The authored layout size, checked against the reciprocals the title's
/// layout multiplies by (`reciprocal` = the two f32 at `constants_rva`).
pub fn authored_size(authored: (u32, u32), reciprocal: [f32; 2]) -> Result<(u32, u32), Refusal> {
    if authored.0 == 0 || authored.1 == 0 || reciprocal != [1.0 / authored.0 as f32, 1.0 / authored.1 as f32] {
        return Err(BAD_CONSTANTS);
    }
    Ok(authored)
}

/// The display targets' functions and globals from their four rows.
fn targets_plan(rows: &[Row<'_>], image_base: usize) -> Result<Targets, Refusal> {
    let (mut settings, mut call, mut choice, mut count) = (None, None, None, None);
    for row in rows {
        match *row {
            Row::CurrentSettings { target_rva, .. } => settings = Some(target_rva),
            Row::TargetsCall { target_rva, .. } => call = Some(target_rva),
            Row::TargetsChoice { ui_list_rva, ui_plane_rva, .. } => choice = Some((ui_list_rva, ui_plane_rva)),
            Row::TargetsCount { to_make_rva, live_rva, .. } => count = Some((to_make_rva, live_rva)),
            _ => {}
        }
    }
    let (Some(settings), Some(remake), Some((ui_list, ui_plane)), Some((to_make, live))) = (settings, call, choice, count) else {
        return Err(BAD_ROW);
    };
    Ok(Targets {
        current_settings: image_base + settings,
        remake: image_base + remake,
        ui_list: image_base + ui_list,
        ui_plane: image_base + ui_plane,
        to_make: image_base + to_make,
        live: image_base + live,
    })
}

/// The legacy-UI plan from the rows, the loaded image's layout constants and
/// the start's client (the window's, chosen once before any seam installs).
fn legacy_plan(rows: &[Row<'_>], image_base: usize, client: (u32, u32)) -> Result<Legacy, Refusal> {
    let Some(&Row::Layout { constants_rva, authored, .. }) = rows.iter().find(|r| matches!(r, Row::Layout { .. })) else {
        return Err(BAD_ROW);
    };
    let Some(&Row::Apply { flag_at, size_at, .. }) = rows.iter().find(|r| matches!(r, Row::Apply { .. })) else {
        return Err(BAD_ROW);
    };
    // SAFETY: two f32 of the loaded image's .rdata, the row's verified rip targets.
    let reciprocal = unsafe {
        let at = (image_base + constants_rva) as *const f32;
        [at.read_unaligned(), at.add(1).read_unaligned()]
    };
    let size = super::wide::root::root(authored_size(authored, reciprocal)?, client)?;
    Ok(Legacy { flag_at, size_at, size })
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// The pause-map cursor's plan for the root the legacy plan carries: `None`
/// with the authored root.
fn cursor_plan(rows: &[Row<'_>], root: (u32, u32)) -> Result<Option<CursorPlan>, Refusal> {
    let Some(&Row::Layout { authored, .. }) = rows.iter().find(|r| matches!(r, Row::Layout { .. })) else {
        return Err(BAD_ROW);
    };
    map_cursor::plan(authored, root)
}

/// The stretch canvas's and the movie's records from their seven rows, once
/// each: the design call must reach the getter row, the mode load sits in
/// the function the entry row starts.
fn canvas_plan(rows: &[Row<'_>], image_base: usize) -> Result<(Canvas, Movie), Refusal> {
    let one = |f: fn(&Row<'_>) -> bool| {
        let mut found = rows.iter().filter(|r| f(r));
        found.next().filter(|_| found.next().is_none()).ok_or(BAD_ROW)
    };
    one(|r| matches!(r, Row::CanvasEntry { .. }))?;
    let (
        &Row::Layout { authored, .. },
        &Row::CanvasCall { getter_rva, .. },
        &Row::CanvasFit { fit_at, .. },
        &Row::CanvasGetter { rva: getter_at, own_at, design_at, .. },
        &Row::CanvasMode { mode_at, stretch, .. },
        &Row::MovieUpdate { rva: update_rva, movie, .. },
        &Row::MovieMode { rva: load_rva, mode_at: movie_mode_at, no_border, .. },
    ) = (
        one(|r| matches!(r, Row::Layout { .. }))?,
        one(|r| matches!(r, Row::CanvasCall { .. }))?,
        one(|r| matches!(r, Row::CanvasFit { .. }))?,
        one(|r| matches!(r, Row::CanvasGetter { .. }))?,
        one(|r| matches!(r, Row::CanvasMode { .. }))?,
        one(|r| matches!(r, Row::MovieUpdate { .. }))?,
        one(|r| matches!(r, Row::MovieMode { .. }))?,
    )
    else {
        return Err(BAD_ROW);
    };
    if getter_rva != getter_at || load_rva <= update_rva {
        return Err(BAD_ROW);
    }
    let canvas = Canvas {
        getter: image_base + getter_rva,
        fit_at,
        mode_at,
        own_at,
        design_at,
        stretch,
        authored: [authored.0 as f32, authored.1 as f32],
    };
    Ok((canvas, Movie { mode_at: movie_mode_at, no_border: u32::from(no_border), ..movie }))
}

/// [`install`] over a given table, for the start's client
/// ([`enginehook_contract::display::client`], chosen before any seam installs).
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    install_for(table, image_base, observed, enginehook_contract::display::client())
}

/// [`install_table`] for a given client: every check before the first write.
pub(super) fn install_for(table: &SiteTable, image_base: usize, observed: &ImageIdentity, client: (u32, u32)) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| row.site()), REFUSALS) }?;
    let legacy = legacy_plan(&rows, image_base, client)?;
    let cursor = cursor_plan(&rows, legacy.size)?;
    let (canvas, movie) = canvas_plan(&rows, image_base)?;
    // A root of the authored shape needs none of the wide rows.
    let wide = cursor.is_some();
    let camera_aspect = shape_plan(&rows)?;
    set_targets(targets_plan(&rows, image_base)?);
    set_mask_pass(mask_plan(&rows, image_base)?);
    for (index, row) in rows.iter().enumerate() {
        let written = match row {
            Row::Apply { rva, bytes, apply_rva, width_at, height_at, .. } => {
                set_apply(image_base + apply_rva, *width_at, *height_at, legacy);
                let old: &[u8; 5] = (*bytes).try_into().map_err(|_| BAD_ROW)?;
                // SAFETY: bytes just compared with the image; the title has not
                // started (the patch writer refuses otherwise).
                unsafe { call_site(image_base + rva, old, settings_apply as *const () as usize) }.is_ok()
            }
            Row::Scales { rva, technique, .. } => {
                set_technique(*technique);
                // SAFETY: as above; the hook has the function's signature and
                // writes the two fields the function wrote.
                unsafe { replace(image_base + rva, &SCALES_ENTRY, technique_scales as *const () as usize) }.is_ok()
            }
            // SAFETY: as above; the span is whole instructions, no branch
            // enters it, the new bytes are as long.
            Row::ModeCopy { rva, bytes, new } => unsafe { patch(image_base + rva, bytes, new) }.is_ok(),
            // SAFETY: as above; the hook has the function's signature.
            Row::TargetsCall { rva, bytes, .. } => {
                unsafe { call_site(image_base + rva, bytes, display_targets as *const () as usize) }.is_ok()
            }
            // SAFETY: as above; the function whole, the new bytes as long.
            Row::CameraAspect { rva, bytes, .. } => unsafe { patch(image_base + rva, bytes, &camera_aspect) }.is_ok(),
            // SAFETY: as above; one opcode byte of a whole instruction changes.
            Row::AnimatedFov { rva, bytes, new, .. } => unsafe { patch(image_base + rva, bytes, new) }.is_ok(),
            Row::CursorWrite { rva, bytes, load_len, axis } => cursor.is_none_or(|plan| {
                let stub = map_cursor::write_stub(bytes, *load_len, plan.inv, plan.off[*axis]);
                // SAFETY: as above; whole instructions, the stub replays them.
                unsafe { call_stub(image_base + rva, bytes, &stub) }.is_ok()
            }),
            Row::CursorRead { rva, bytes, register, norm_offset } => cursor.is_none_or(|plan| {
                let stub = map_cursor::read_stub(bytes, *register, *norm_offset, plan.physical);
                // SAFETY: as above; one whole load, the stub loads in its place.
                unsafe { call_stub(image_base + rva, bytes, &stub) }.is_ok()
            }),
            // SAFETY: as above; one whole instruction of the same length.
            Row::CursorPass { rva, bytes, new } => cursor.is_none() || unsafe { patch(image_base + rva, bytes, new) }.is_ok(),
            Row::CanvasCall { rva, bytes, .. } => !wide || {
                wide_canvas::set_canvas(canvas);
                let stub = wide_canvas::design_stub(wide_canvas::design_size as *const () as usize);
                // SAFETY: as above; the call whole, the stub calls in its place
                // with the function's two kept registers as arguments.
                unsafe { call_stub(image_base + rva, bytes, &stub) }.is_ok()
            },
            Row::MovieUpdate { rva, bytes, .. } => !wide || {
                wide_canvas::set_movie(movie);
                let hook = wide_canvas::view_update as *const () as usize;
                // SAFETY: as above; the entry's five whole instructions, none
                // relative; the hook has the function's signature.
                unsafe { detour(image_base + rva, bytes, &[], hook, &wide_canvas::VIEW_UPDATE) }.is_ok()
            },
            Row::MovieMode { rva, bytes, no_border, show_all, .. } => !wide || {
                let stub = wide_canvas::mode_stub(bytes, *no_border, *show_all);
                // SAFETY: as above; one whole load, the stub loads in its place.
                unsafe { call_stub(image_base + rva, bytes, &stub) }.is_ok()
            },
            // SAFETY: as above; the hook has the function's signature.
            Row::MaskCopy { rva, bytes, .. } => {
                unsafe { call_site(image_base + rva, bytes, mask_pass as *const () as usize) }.is_ok()
            }
            Row::RootBlock { .. }
            | Row::Layout { .. }
            | Row::CurrentSettings { .. }
            | Row::TargetsChoice { .. }
            | Row::TargetsCount { .. }
            | Row::DeviceAspect { .. }
            | Row::CanvasEntry { .. }
            | Row::CanvasFit { .. }
            | Row::CanvasGetter { .. }
            | Row::CanvasMode { .. }
            | Row::MaskUpscale { .. } => true,
        };
        if !written {
            for done in rows[..index].iter().rev().filter(|r| r.writes()) {
                let (rva, bytes) = done.site();
                let len = bytes.len();
                // SAFETY: a site this function wrote: its bytes as they are
                // now, replaced by the row's own.
                unsafe {
                    let now = std::slice::from_raw_parts((image_base + rva) as *const u8, len).to_vec();
                    let _ = patch(image_base + rva, &now, bytes);
                }
            }
            return Err(PATCH_FAILED);
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("output-size", BAD_TABLE);
    };
    crate::audit::run(
        "output-size",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| {
            let (rva, len) = row.span();
            (rva, len, row.writes())
        },
        shape,
    )
}
