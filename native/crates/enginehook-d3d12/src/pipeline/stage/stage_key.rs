//! The names of a translated stage.
//!
//! - The *source key* names a console program in one of its forms, whatever
//!   the card and the settings are: the BLAKE3 of the container and of what the
//!   create asks of it ([`PixelForm`]). What is kept on disk across cards,
//!   builds and settings holds source keys: the pre-create list, the
//!   interface's programs, the file names of the native replacements, the rows
//!   of single programs. Its format therefore stays.
//! - The *stage key* names what the translator makes of it here: the source
//!   key, what the translator is told of the card, and the screen effects left
//!   out. The stage store is kept under it. The translator itself, the build
//!   flavour and the choice of passes are in the store's identity
//!   ([`super::super::prepare::disk::stage_identity`]).
//!
//! The process books every stage key it makes with its source key
//! ([`source_of`]).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};

use enginehook_decompiler::effects::Effects;
use enginehook_decompiler::engine::Driver;

use super::super::PixelForm;

/// Rows a masked pixel's position can take (a DXIL signature's).
pub(in crate::pipeline) const ROWS: u32 = 32;

/// The source key of `container` in `form`: of the stage's own form
/// ([`PixelForm::of`]), so a key says nothing the program does not depend on.
pub fn source_key(container: &[u8], form: PixelForm) -> [u8; 32] {
    source_key_of(blake3::hash(container).as_bytes(), form)
}

/// [`source_key`] of the container whose BLAKE3 is `content`.
fn source_key_of(content: &[u8; 32], form: PixelForm) -> [u8; 32] {
    let PixelForm { force_z_order, quad_mask, mask_early, mesh_limit, mask_row } = form;
    let mut h = blake3::Hasher::new();
    h.update(b"enginehook-source-key/1");
    h.update(content);
    // The masked form ignores the force flag, and only it has the others.
    h.update(&[u8::from(quad_mask), u8::from(force_z_order && !quad_mask)]);
    if let Some(row) = mask_row.filter(|_| quad_mask) {
        h.update(b"pixel-mask-row");
        h.update(&row.to_le_bytes());
    }
    if mask_early && quad_mask {
        h.update(b"pixel-mask-early");
    }
    if mesh_limit {
        h.update(b"mesh-limit");
    }
    *h.finalize().as_bytes()
}

/// Every form a create can ask of a program, whatever its stage.
fn forms() -> impl Iterator<Item = PixelForm> {
    let plain = PixelForm::default();
    let rows = || std::iter::once(None).chain((0..ROWS).map(Some));
    let masked = [false, true].into_iter().flat_map(move |mask_early| {
        rows().map(move |mask_row| PixelForm { quad_mask: true, mask_early, mask_row, ..plain })
    });
    [plain, PixelForm { force_z_order: true, ..plain }, PixelForm { mesh_limit: true, ..plain }].into_iter().chain(masked)
}

/// Every [`source_key`] that the container with the BLAKE3 `content` can have.
pub(in crate::pipeline) fn source_keys(content: [u8; 32]) -> impl Iterator<Item = [u8; 32]> {
    forms().map(move |form| source_key_of(&content, form))
}

/// The stage key of the source identity `source` (a [`source_key`], or a key
/// made of source keys alone) on this process's card.
pub fn host_key(source: &[u8; 32]) -> [u8; 32] {
    let (driver, fused_by_name, points_cut) = super::translator::driver(super::translate::host_device());
    let key = host_key_of(source, driver, fused_by_name, points_cut);
    book().insert(key, *source);
    key
}

/// [`host_key`] as builds made it that did not ask how the card samples a point;
/// `None` where it is the same.
pub(in crate::pipeline) fn before_points_cut(source: &[u8; 32]) -> Option<[u8; 32]> {
    let (driver, fused_by_name, points_cut) = super::translator::driver(super::translate::host_device());
    points_cut.then(|| host_key_of(source, driver, fused_by_name, false))
}

fn host_key_of(source: &[u8; 32], driver: Driver, fused_by_name: bool, points_cut: bool) -> [u8; 32] {
    let driver = match driver {
        Driver::Amd => 1,
        Driver::Radv => 2,
        Driver::Other => 3,
        Driver::Nvidia => 4,
        Driver::Intel => 5,
    };
    let mut h = blake3::Hasher::new();
    h.update(b"enginehook-stage-key/4");
    h.update(source);
    h.update(&[driver, u8::from(fused_by_name), left_out(source).bits()]);
    // Only where it is so: the keys of the other cards stay as they were.
    if points_cut {
        h.update(b"points-cut");
    }
    *h.finalize().as_bytes()
}

/// The stage key of `container` in `form` ([`host_key`] of its
/// [`source_key`]).
pub fn stage_key(container: &[u8], form: PixelForm) -> [u8; 32] {
    host_key(&source_key(container, form))
}

/// The source identity a [`host_key`] of this process was made from.
pub(in crate::pipeline) fn source_of(key: &[u8; 32]) -> Option<[u8; 32]> {
    book().get(key).copied()
}

/// One entry per distinct stage (tens of thousands, 64 bytes each).
fn book() -> MutexGuard<'static, HashMap<[u8; 32], [u8; 32]>> {
    static BOOK: LazyLock<Mutex<HashMap<[u8; 32], [u8; 32]>>> = LazyLock::new(|| Mutex::new(HashMap::with_capacity(1 << 15)));
    BOOK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every source key of the programs that draw a screen effect, to what this
/// process leaves out of each (nothing, while its effects are on).
static LEFT_OUT: OnceLock<HashMap<[u8; 32], Effects>> = OnceLock::new();

static ASKED: OnceLock<Effects> = OnceLock::new();

/// What the settings of this process leave out; nothing before [`leave_out`].
pub(in crate::pipeline) fn asked() -> Effects {
    ASKED.get().copied().unwrap_or(Effects::NONE)
}

/// Settles what this process leaves out: `asked` of `programs`, each the
/// BLAKE3 of a container with what can be left out of it. Before the first
/// stage key of a pipeline is made. False when it was settled before (nothing
/// changes).
pub(in crate::pipeline) fn leave_out(asked: Effects, programs: &[([u8; 32], Effects)]) -> bool {
    let of = |&(content, can): &([u8; 32], Effects)| {
        source_keys(content).map(move |source| (source, Effects::from_bits(can.bits() & asked.bits())))
    };
    let _ = ASKED.set(asked);
    LEFT_OUT.set(programs.iter().flat_map(of).collect()).is_ok()
}

/// What is left out of the program whose source key is `source`.
pub(in crate::pipeline) fn left_out(source: &[u8; 32]) -> Effects {
    LEFT_OUT.get().and_then(|table| table.get(source)).copied().unwrap_or(Effects::NONE)
}

/// The source keys of every program that draws a screen effect, once settled.
pub(in crate::pipeline) fn effect_sources() -> impl Iterator<Item = &'static [u8; 32]> {
    LEFT_OUT.get().into_iter().flat_map(HashMap::keys)
}

#[cfg(test)]
#[path = "tests/stage_key.rs"]
mod tests;
