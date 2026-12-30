//! How wide the first person view sees. The cameras' update makes the frame's
//! camera on its own stack and hands it on once; right before, its angle is
//! widened. Everything after reads that one, and the title's cameras never see
//! it, so nothing adds up from frame to frame.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::stop;
use enginehook_settings::hub;

use super::{NOT_INSTALLED, SEAM};

/// The class of the title's first person camera, as the camera itself says.
const FIRST_PERSON_CAMERA: u32 = 0xA2E9_2989;
/// The height of the picture in the title's camera frame, degrees (f32).
const ANGLE: usize = 0x50;

/// The height on foot with no aim held; 84 degrees across at 16:9.
const ON_FOOT: f32 = 54.0;
/// The angles between which a zoom gets less and less of the change: at the
/// lower one and below, a scope's, none.
const SCOPE: f32 = 20.0;
const AIMED: f32 = 40.0;
const TOO_WIDE: f32 = 130.0;

/// The image's addresses, set by `install` before the call comes here.
pub(super) struct Engine {
    pub(super) commit: AtomicUsize,
    pub(super) class: AtomicUsize,
    pub(super) cameras: AtomicUsize,
    pub(super) directors: AtomicUsize,
}

pub(super) static ENGINE: Engine = Engine {
    commit: AtomicUsize::new(0),
    class: AtomicUsize::new(0),
    cameras: AtomicUsize::new(0),
    directors: AtomicUsize::new(0),
};

/// `angle` for a view that sees `across` degrees of a 16:9 picture on foot.
/// The title's own zoom, run and vehicle views keep their proportion.
pub(super) fn widened(angle: f32, across: f32) -> f32 {
    if !(SCOPE..TOO_WIDE).contains(&angle) {
        return angle;
    }
    let half = |degrees: f32| (degrees.to_radians() / 2.0).tan();
    let whole = half(across) * 9.0 / 16.0 / half(ON_FOOT);
    let share = 1.0 + (whole - 1.0) * ((angle - SCOPE) / (AIMED - SCOPE)).min(1.0);
    (2.0 * (half(angle) * share).atan()).to_degrees().min(TOO_WIDE)
}

/// Whether the frame is the first person camera's and nothing is mixed in: a
/// cutscene, a scripted camera or the way from one to the other is not.
pub(super) fn ours(class: u32, cameras: u32, directors: u32) -> bool {
    class == FIRST_PERSON_CAMERA && cameras == 1 && directors == 1
}

/// In place of the call of `camManager::CommitRenderedFrame(frame)`.
pub(super) extern "system" fn camera_hand_over(frame: usize) -> usize {
    let engine = [&ENGINE.commit, &ENGINE.class, &ENGINE.cameras, &ENGINE.directors].map(|a| a.load(Ordering::Acquire));
    if engine.contains(&0) {
        stop(SEAM, NOT_INSTALLED);
    }
    let [commit, class, cameras, directors] = engine;
    let across = hub::first_person_fov();
    // SAFETY: the variables of this image, which this same update wrote on
    // this thread before the call.
    let [class, cameras, directors] = [class, cameras, directors].map(|at| unsafe { (at as *const u32).read() });
    if across != 0 && ours(class, cameras, directors) {
        // SAFETY: the frame is the caller's own, on its stack.
        let angle = unsafe { &mut *((frame + ANGLE) as *mut f32) };
        *angle = widened(*angle, f32::from(across));
    }
    // SAFETY: the function this call named, with its one argument.
    let commit = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> usize>(commit) };
    commit(frame)
}
