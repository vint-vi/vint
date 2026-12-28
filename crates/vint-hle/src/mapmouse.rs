//! Queue DualSense gestures for the title's map camera thread. The HID reader
//! never dereferences title pointers. A validated camera frame grants a short
//! window for input, revoked on unbind, focus loss or a stale update.
use crate::modules::gameinput::{MapDragStep, monotonic_us};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static UNTIL: AtomicU64 = AtomicU64::new(0);
static PENDING: Mutex<Motion> = Mutex::new(Motion::empty());

#[derive(Default)]
pub(crate) struct Motion {
    device: Option<u64>,
    pub drag: Option<MapDragStep>,
    pub pinch: f32,
}

impl Motion {
    const fn empty() -> Self {
        Self {
            device: None,
            drag: None,
            pinch: 0.0,
        }
    }

    fn push(&mut self, id: u64, delta: [f32; 2], to: [f32; 2], pinch: f32) {
        if self.device.is_some_and(|held| held != id) {
            return;
        }
        self.device = Some(id);
        if delta != [0.0, 0.0] {
            // Accumulate deltas, not absolute travel between separate touches.
            let mut from = [to[0] - delta[0], to[1] - delta[1]];
            if let Some(last) = self.drag {
                from[0] -= last.cur_norm[0] - last.prev_norm[0];
                from[1] -= last.cur_norm[1] - last.prev_norm[1];
            }
            self.drag = Some(MapDragStep {
                prev_norm: from,
                cur_norm: to,
                dx_px: ((to[0] - from[0]) * 1280.0).round() as i32,
                dy_px: ((to[1] - from[1]) * 720.0).round() as i32,
            });
        }
        self.pinch = (self.pinch + pinch).clamp(-1.0, 1.0);
    }
}

pub fn is_map_active() -> bool {
    let until = UNTIL.load(Ordering::Acquire);
    until != 0 && monotonic_us() < until && !crate::settings::menu_open()
}

pub(crate) fn clear() {
    if UNTIL.swap(0, Ordering::AcqRel) != 0 {
        *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Motion::empty();
    }
}

pub(crate) fn submit(id: u64, delta: [f32; 2], to: [f32; 2], pinch: f32) {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if is_map_active() {
        pending.push(id, delta, to, pinch);
    }
}

pub(crate) fn disconnect(id: u64) {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if pending.device == Some(id) {
        *pending = Motion::empty();
    }
}

pub(crate) fn frame(stale_us: u64) -> Motion {
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let now = monotonic_us();
    let old = UNTIL.swap(now.saturating_add(stale_us), Ordering::AcqRel);
    let motion = std::mem::take(&mut *pending);
    if now < old { motion } else { Motion::empty() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_or_inactive_pads_cannot_leave_motion_for_the_next_map() {
        clear();
        submit(1, [0.0; 2], [0.5; 2], 0.5);
        assert_eq!(frame(1_000_000).pinch, 0.0);
        submit(1, [0.0; 2], [0.5; 2], 0.5);
        disconnect(2);
        assert_eq!(frame(1_000_000).pinch, 0.5);
        submit(1, [0.0; 2], [0.5; 2], 0.5);
        disconnect(1);
        assert_eq!(frame(1_000_000).pinch, 0.0);
        submit(1, [0.0; 2], [0.5; 2], 0.5);
        clear();
        assert_eq!(frame(0).pinch, 0.0);
        clear();
    }

    #[test]
    fn coalesces_one_controllers_motion_and_limits_zoom() {
        let mut m = Motion::empty();
        m.push(1, [0.125, 0.0], [0.5, 0.5], 0.2);
        m.push(2, [0.75, 0.0], [0.75, 0.0], -0.3);
        m.push(1, [0.125, -0.25], [0.625, 0.25], 0.3);
        let drag = m.drag.unwrap();
        assert_eq!(drag.prev_norm, [0.375, 0.5]);
        assert_eq!((drag.dx_px, drag.dy_px), (320, -180));
        assert_eq!(m.pinch, 0.5);
        m.push(1, [0.0; 2], [0.0; 2], 0.9);
        assert_eq!(m.pinch, 1.0);
    }
}
