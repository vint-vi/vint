//! The black that the title plays over a camera of its own when it starts. In
//! first person it is right at the switch; when the phone comes out later the
//! picture goes black for nothing, the eye being there already.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use enginehook_contract::refusal::stop;

use super::{NOT_INSTALLED, SEAM, now_ms};

/// The layer of the picture effects that the view's switch plays on.
const SWITCH_LAYER: u32 = 0x11;
/// In the title's camera manager: its settings, and in them the effect that
/// the switch of the view plays (u32, a name's hash).
const SETTINGS: usize = 0x270;
const SWITCH_EFFECT: usize = 0x190;
/// The switch itself is over after this.
const SETTLED_MS: u64 = 1000;

/// The title's function that plays an effect, and its variable of the camera
/// manager; set by `install`.
pub(super) static PLAY: AtomicUsize = AtomicUsize::new(0);
pub(super) static MANAGER: AtomicUsize = AtomicUsize::new(0);

/// Since when the view is first person by our key, in milliseconds from 1;
/// 0: it is not.
static SINCE: AtomicU64 = AtomicU64::new(0);

/// After every update of a view we follow.
pub(super) fn follow(ours: bool, now: u64) {
    if !ours {
        SINCE.store(0, Ordering::Release);
    } else if SINCE.load(Ordering::Relaxed) == 0 {
        SINCE.store(now, Ordering::Release);
    }
}

/// Whether the effect is the switch's black in a view that did not switch.
pub(super) fn needless(since: u64, now: u64, layer: u32, effect: u32, switch: u32) -> bool {
    since != 0 && now.saturating_sub(since) >= SETTLED_MS && layer == SWITCH_LAYER && effect == switch && effect != 0
}

/// The effect that the title's switch of the view plays; 0 before there is one.
fn switch_effect(manager: usize) -> u32 {
    // SAFETY: the title's variable, and the two objects it leads to, which it
    // makes before its first camera and keeps; its cameras read them here too.
    unsafe {
        let manager = (manager as *const usize).read();
        if manager == 0 {
            return 0;
        }
        let settings = ((manager + SETTINGS) as *const usize).read();
        if settings == 0 { 0 } else { ((settings + SWITCH_EFFECT) as *const u32).read() }
    }
}

/// In place of the call that plays the effect of a camera that starts. Left
/// out, the title's next call, which sets how strong it is, finds none.
pub(super) extern "system" fn camera_effect(effect: u32, layer: u32, mode: u32, weight: f32, last: u8) {
    let (play, manager) = (PLAY.load(Ordering::Acquire), MANAGER.load(Ordering::Acquire));
    if play == 0 || manager == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    let since = SINCE.load(Ordering::Acquire);
    if since != 0 && needless(since, now_ms(), layer, effect, switch_effect(manager)) {
        return;
    }
    // SAFETY: the function this call named, with the call's own arguments.
    let play = unsafe { std::mem::transmute::<usize, extern "system" fn(u32, u32, u32, f32, u8)>(play) };
    play(effect, layer, mode, weight, last);
}
