//! A stick moved by a key, a step in each frame of the title.
//!
//! The title reads some sticks by how far they turned since its last frame: a
//! key could only jump from one place to another and stand still there. So the
//! stick is moved here, where the title's frames are counted, by the same
//! angle each time.

use std::sync::{Mutex, PoisonError};

use super::{ControlId, control_on};

#[derive(Clone, Copy)]
struct Steered {
    /// The controls the stick moves, across and down.
    controls: [u32; 2],
    from: [f32; 2],
    degrees_a_frame: f32,
    /// Degrees turned since it began.
    turned: f32,
}

static STEERED: Mutex<Steered> =
    Mutex::new(Steered { controls: [0; 2], from: [0.0; 2], degrees_a_frame: 0.0, turned: 0.0 });

/// From now on, every frame: the stick of `controls`, across and down, is at
/// `from`, turned by so many degrees more each time. `from` in the middle
/// leaves it to the pad, and the turning begins anew.
pub fn steer(controls: [u32; 2], from: [f32; 2], degrees_a_frame: f32) {
    let mut steered = STEERED.lock().unwrap_or_else(PoisonError::into_inner);
    let turned = if from == [0.0; 2] { 0.0 } else { steered.turned };
    *steered = Steered { controls, from, degrees_a_frame, turned };
}

impl Steered {
    /// Where the stick is in this frame. Turning goes from down to the left.
    fn step(&mut self) -> [f32; 2] {
        let (sin, cos) = self.turned.to_radians().sin_cos();
        self.turned = (self.turned + self.degrees_a_frame) % 360.0;
        let [across, down] = self.from;
        [across * cos - down * sin, across * sin + down * cos]
    }
}

/// # Safety
/// As [`super::on::read`].
pub(super) unsafe fn step(manager: usize, id: impl Fn(u32) -> ControlId, set: impl Fn(ControlId, f32)) {
    let mut steered = STEERED.lock().unwrap_or_else(PoisonError::into_inner);
    if steered.from == [0.0; 2] {
        return;
    }
    let ids = steered.controls.map(id);
    // SAFETY: the caller's.
    if ids.iter().all(|&id| unsafe { control_on(manager, id) }) {
        for (id, value) in ids.into_iter().zip(steered.step()) {
            set(id, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::super::{CONTROL_COUNT, CONTROL_FLAGS, CONTROL_SIZE, CONTROLS};
    use super::*;

    const REEL: f32 = 12.4;

    fn turning(degrees_a_frame: f32) -> Steered {
        Steered { controls: [1, 2], from: [0.0, 1.0], degrees_a_frame, turned: 0.0 }
    }

    /// How the fishing task reads two frames of the stick: the degrees turned,
    /// those that reel in above 0. Its heading is `atan2(-across, down)`.
    fn turned_between([x0, y0]: [f32; 2], [x1, y1]: [f32; 2]) -> f32 {
        let heading = |x: f32, y: f32| (-x).atan2(y).to_degrees();
        (heading(x1, y1) - heading(x0, y0) + 540.0).rem_euclid(360.0) - 180.0
    }

    #[test]
    fn every_frame_turns_by_an_angle_the_title_takes() {
        for way in [1.0, -1.0] {
            let mut stick = turning(REEL * way);
            let mut before = stick.step();
            assert_eq!(before, [0.0, 1.0], "from straight down");
            for frame in 0..10_000 {
                let now = stick.step();
                let degrees = turned_between(before, now) * way;
                assert!((degrees - 12.4).abs() < 0.1, "frame {frame}: {degrees}");
                assert!((now[0].hypot(now[1]) - 1.0).abs() < 1e-3, "at the edge");
                // Not towards the middle: the task leaves such a move out.
                let (dx, dy) = (now[0] - before[0], now[1] - before[1]);
                assert!((dx * -before[0] + dy * -before[1]) / dx.hypot(dy) < 0.8);
                before = now;
            }
        }
    }

    #[test]
    fn turning_goes_down_left_up_right() {
        let mut stick = turning(90.0);
        let [down, left, up, right] = [(); 4].map(|()| stick.step());
        assert!(down[1] > 0.9 && left[0] < -0.9 && up[1] < -0.9 && right[0] > 0.9);
    }

    #[test]
    fn only_a_stick_the_title_reads_is_moved_and_it_begins_anew() {
        let mut controls = vec![0_usize; 3 * CONTROL_SIZE / 8];
        let state = |i: usize| (i * CONTROL_SIZE + CONTROL_FLAGS) / 8;
        let mut manager = vec![0_u32; 0x60 / 4];
        manager[CONTROL_COUNT / 4] = 3;
        let manager = manager.as_mut_ptr() as usize;
        let list = controls.as_mut_ptr();
        let id = |name: u32| ControlId { index: name as u16, generation: 1, zero: 0 };
        let frame = |on: [usize; 2]| {
            let set = RefCell::new(Vec::new());
            // SAFETY: `manager` and `controls` have the engine's shape.
            unsafe {
                list.add(state(1)).write(on[0]);
                list.add(state(2)).write(on[1]);
                ((manager + CONTROLS) as *mut usize).write_unaligned(list as usize);
                step(manager, id, |id, value| set.borrow_mut().push((id.index, value)));
            }
            set.into_inner()
        };
        assert!(frame([2, 2]).is_empty(), "nothing asked for");
        let turn = || steer([1, 2], [0.0, 1.0], REEL);
        turn();
        assert!(frame([0, 0]).is_empty() && frame([2, 0]).is_empty());
        assert_eq!(frame([2, 2]), [(1, 0.0), (2, 1.0)]);
        turn();
        assert!(frame([2, 2])[0].1 < -0.2, "turns on, however often it is asked for");
        steer([1, 2], [0.0, 0.8], 0.0);
        assert_eq!(frame([2, 2])[1].1.signum(), 1.0);
        steer([0; 2], [0.0; 2], 0.0);
        assert!(frame([2, 2]).is_empty(), "a pad has its stick");
        for level in [0.8, -0.8] {
            steer([1, 2], [0.0, level], 0.0);
            assert_eq!(frame([2, 2])[1], (2, level), "held still");
            assert_eq!(frame([2, 2])[1], (2, level));
        }
        steer([0; 2], [0.0; 2], 0.0);
        turn();
        assert_eq!(frame([2, 2]), [(1, 0.0), (2, 1.0)], "from down again");
    }
}
