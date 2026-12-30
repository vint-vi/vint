//! The display area of the runtime: `XDisplayTryEnableHdrMode`, the one call
//! of it the title makes.
//!
//! The title asks at start-up, when it builds its output record, and takes its
//! HDR10 path for the whole run on the answer "enabled" with the screen's
//! luminance. The answer is the run's own decision
//! ([`enginehook_contract::hdr`]): the present lane makes its chain from the
//! same one.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use super::xgameruntime::{Guid, Interface, Methods, Object, add_ref, with_spare};

pub const PROVIDER: Guid = Guid::new(0x03f0_fe74, 0xfdd9, 0x4e5c, [0xb6, 0x30, 0xf9, 0x33, 0x9c, 0x47, 0xac, 0xc5]);
pub const IID: Guid = Guid::new(0x35f0_7670, 0x706e, 0x4bfb, [0x94, 0x76, 0x09, 0x07, 0x98, 0xc5, 0xeb, 0xf3]);

pub static OBJECT: Object = Object::new("display", &VTABLE);
pub const INTERFACES: &[Interface] = &[(PROVIDER, IID, &OBJECT)];

/// `XDisplayHdrModeResult`.
pub const ENABLED: u32 = 1;
pub const DISABLED: u32 = 2;

/// `XDisplayHdrModeInfo`: min, max and max full-frame tone-map luminance, nits.
pub type Info = [f32; 3];

type This = *const Object;

/// Slot 4 (`+0x20`): enabled with the screen's figures in an HDR run,
/// disabled (nothing written) otherwise. `info` may be null: the title's
/// second caller passes none.
extern "system" fn try_enable_hdr(_: This, preference: u32, info: *mut Info) -> u32 {
    let Some(screen) = enginehook_contract::hdr::output() else {
        tracing::info!(preference, "runtime: HDR mode asked by the title, answered disabled (SDR run)");
        return DISABLED;
    };
    let figures = [screen.min_nits, screen.max_nits, screen.max_full_nits];
    if !info.is_null() {
        // SAFETY: the title's own block of three floats (its stack, 12 bytes).
        unsafe { info.write_unaligned(figures) };
    }
    tracing::info!(
        preference,
        min_nits = figures[0],
        max_nits = figures[1],
        max_full_nits = figures[2],
        with_figures = !info.is_null(),
        "runtime: HDR mode enabled for the title"
    );
    ENABLED
}

/// Slots 0..2 are the object's own; 3 is not called by this title.
static VTABLE: Methods<8> = with_spare([
    super::xgameruntime::missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    super::xgameruntime::missing::<3> as *const (),
    try_enable_hdr as *const (),
]);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::xgameruntime::{QueryApiImpl, S_OK, method};
    use std::ffi::c_void;

    type Try = extern "system" fn(This, u32, *mut Info) -> u32;

    #[test]
    fn the_title_gets_the_runs_decision() {
        let mut object: *mut c_void = std::ptr::null_mut();
        assert_eq!(QueryApiImpl(&PROVIDER, &IID, &mut object), S_OK);
        let ask: Try = method(&OBJECT, 0x20);
        // No decision yet in this process: disabled, and the block untouched.
        let mut info: Info = [-1.0; 3];
        assert_eq!(ask(&OBJECT, 0, &mut info), DISABLED);
        assert_eq!(info, [-1.0; 3]);
        assert_eq!(ask(&OBJECT, 0, std::ptr::null_mut()), DISABLED);
        // An HDR run: enabled, with the screen's figures.
        let screen = enginehook_contract::hdr::Screen::of(0.02, 950.0, 610.0, 220.0);
        enginehook_contract::hdr::choose(screen).expect("the first decision");
        assert_eq!(ask(&OBJECT, 0, &mut info), ENABLED);
        assert_eq!(info, [0.02, 950.0, 610.0]);
        assert_eq!(ask(&OBJECT, 0, std::ptr::null_mut()), ENABLED, "the title's second caller passes no block");
    }
}
