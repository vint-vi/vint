//! LMB-style 400 ms source hold. Only physical input reaches this module,
//! before keyboard emulation, macros, remapping and controller merging.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use vint_game::prompts::Style;

const HOLD: u64 = 400_000;
const XBOX: u64 = 1;
const PS: u64 = 2;
const KEYS: u64 = 3;

// One atomic snapshot contains the current and candidate layouts and the
// time of the transition. Repeated samples never restart the hold.
#[derive(Default)]
struct Follow(AtomicU64);

impl Follow {
    fn note(&self, source: u64, now: u64) {
        let mut old = self.0.load(Ordering::Acquire);
        while old != 0 && (old >> 2) & 3 != source {
            let next = (now << 4) | (source << 2) | Self::shown(old, now);
            match self
                .0
                .compare_exchange_weak(old, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break,
                Err(current) => old = current,
            }
        }
    }

    fn shown(state: u64, now: u64) -> u64 {
        if now.saturating_sub(state >> 4) >= HOLD {
            (state >> 2) & 3
        } else {
            state & 3
        }
    }
}

static DRIVING: AtomicBool = AtomicBool::new(false);

pub(super) fn driving(active: bool) {
    DRIVING.store(active, Ordering::Relaxed);
}

static LIVE: Follow = Follow(AtomicU64::new(0));

pub fn start(style: Option<Style>) {
    let source = match style {
        Some(Style::KeyCaps | Style::DrivingKeys) => KEYS,
        Some(Style::PlayStation) => PS,
        None => XBOX,
    };
    LIVE.0.store(source | source << 2, Ordering::Release);
}

pub(super) fn sony_layout() -> Option<bool> {
    match Follow::shown(LIVE.0.load(Ordering::Acquire), super::now()) {
        PS => Some(true),
        XBOX => Some(false),
        _ => None,
    }
}

pub fn current() -> Option<Style> {
    match Follow::shown(LIVE.0.load(Ordering::Acquire), super::now()) {
        KEYS if DRIVING.load(Ordering::Relaxed) => Some(Style::DrivingKeys),
        KEYS => Some(Style::KeyCaps),
        PS => Some(Style::PlayStation),
        _ => None,
    }
}

pub(super) fn keyboard() {
    if super::mouse::mnk_enabled() {
        LIVE.note(KEYS, super::now());
    }
}

pub(super) fn pad(sony: bool) {
    LIVE.note(if sony { PS } else { XBOX }, super::now());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_input_does_not_restart_the_hold_and_brief_noise_is_cancelled() {
        let follow = Follow(AtomicU64::new(XBOX | XBOX << 2));
        let shown = |t| Follow::shown(follow.0.load(Ordering::Relaxed), t);
        follow.note(PS, 100);
        follow.note(PS, HOLD);
        assert_eq!(shown(HOLD), XBOX);
        assert_eq!(shown(HOLD + 100), PS);
        follow.note(KEYS, HOLD + 200);
        follow.note(PS, HOLD + 400);
        assert_eq!(shown(HOLD * 3), PS);
        follow.note(KEYS, HOLD * 4);
        assert_eq!(shown(HOLD * 5), KEYS);
        follow.note(XBOX, HOLD * 6);
        assert_eq!(shown(HOLD * 7), XBOX);
    }
}
