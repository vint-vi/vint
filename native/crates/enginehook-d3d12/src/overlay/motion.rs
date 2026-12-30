//! Animate the cached F9/F10 pictures on present. Game input and saved
//! preferences follow the logical open state, never the closing picture.
use std::time::Instant;

use super::panel::show::Front;

#[derive(Default)]
pub(super) struct Motion {
    // The opening number (F10) or mode and layout stamp (F9).
    active: Option<(u32, Instant)>,
    closing: Option<Instant>,
}

impl Motion {
    pub(super) fn visible(&self) -> bool {
        self.active.is_some()
    }

    fn sample(&mut self, now: Instant, ready: Option<u32>, requested: bool) -> Option<(u32, [f32; 2])> {
        if requested {
            // A newly opened menu must never show a picture from a
            // previous opening while waiting for its first worker result.
            self.closing = None;
            if self.active.map(|(stamp, _)| stamp) != ready {
                self.active = ready.map(|stamp| (stamp, now));
            }
        }
        let (stamp, start) = self.active?;
        let exit = (!requested).then(|| now.duration_since(*self.closing.get_or_insert(now)).as_secs_f32());
        let (fade, tilt) = vint_osd::panel_motion(now.duration_since(start).as_secs_f32(), exit);
        if !requested && fade <= 0.0 {
            *self = Self::default();
            return None;
        }
        Some((stamp, [fade, tilt]))
    }

    pub(super) fn frame(
        &mut self, now: Instant, front: &Front, image: u32, requested: bool, ready: Option<usize>,
    ) -> Option<(usize, [f32; 2])> {
        let (stamp, transform) = self.sample(now, ready.map(|slot| front.tag(slot)), requested)?;
        // Always acquire the current slot for THIS back buffer, even on
        // exit. Holding an old index across presents would race the writer.
        let slot = if requested { ready } else { front.take(image) }?;
        (front.tag(slot) == stamp).then_some((slot, transform))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn motion_begins_when_pixels_arrive_and_reverses_on_close() {
        let mut m = Motion::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(m.sample(start, None, true), None);
        assert_eq!(m.sample(at(20), Some(9), true), Some((9, [0., 1.])));
        assert_eq!(m.sample(at(210), Some(9), true), Some((9, [1., 0.])));
        assert_eq!(m.sample(at(220), None, false), Some((9, [1., 0.])));
        let (_, [fade, tilt]) = m.sample(at(290), None, false).unwrap();
        assert!(fade > 0. && fade < 1. && tilt < 0.);
        assert!(m.sample(at(370), None, false).is_none());
        assert!(!m.visible());
    }

    #[test]
    fn reopening_while_closing_never_reuses_a_previous_opening() {
        let mut m = Motion::default();
        let now = Instant::now();
        m.sample(now, Some(1), true);
        m.sample(now + Duration::from_millis(91), None, false);
        assert!(m.sample(now + Duration::from_millis(92), None, true).is_none());
        assert_eq!(m.sample(now + Duration::from_millis(110), Some(2), true), Some((2, [0., 1.])));
    }
}
