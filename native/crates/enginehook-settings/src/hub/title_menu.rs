//! The title's own Graphics tab as a third place to change a setting (seam
//! `policy/title-graphics-tab`), beside F10 and the launcher: the same stored
//! value, the same request, the same file.

use super::{Hub, save, with};
use crate::knobs::KNOBS;
use crate::model::Applies;
use crate::profiles;

impl Hub {
    fn tab_value(&self, index: usize) -> Option<u32> {
        let knob = &KNOBS[index];
        if let Some(choice) = self.settings.title[index] {
            return knob.kind.bits(choice);
        }
        if knob.applies == Applies::NextLaunch {
            return profiles::shipped(index).or(knob.own);
        }
        // Not asked in this run: the title holds its own value.
        let own = || self.own.map(|own| own[index]);
        self.asked[index].then(|| profiles::shipped(index).or_else(own)).flatten()
    }

    fn set_from_tab(&mut self, index: usize, choice: Option<u8>) {
        if self.settings.title[index] == choice {
            return;
        }
        self.settings.title[index] = choice;
        self.queue_title_levels();
        save(self);
        self.publish_flags();
    }
}

/// Whether the tab lets the user change setting `index`.
pub fn open(index: usize) -> bool {
    KNOBS[index].state.adjustable() && with(|hub| hub.unavailable[index].is_none()).unwrap_or(false)
}

/// The raw value the tab shows for setting `index`; `None`: the one the title
/// holds.
pub fn value(index: usize) -> Option<u32> {
    with(|hub| hub.tab_value(index)).flatten()
}

/// The user chose `choice` in the tab, or gave the setting back to the title
/// (`None`). Nothing happens to a setting that is not [`open`].
pub fn set(index: usize, choice: Option<u8>) {
    if open(index) {
        with(|hub| hub.set_from_tab(index, choice));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub;
    use crate::knobs::{KNOB_COUNT, by_key};
    use crate::model::Settings;
    use crate::tests::HUB_TESTS;

    #[test]
    fn a_change_in_the_tab_is_the_stored_one_and_goes_to_the_title() {
        let _one = HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        hub::reset_for_test(Settings::default());
        let trees = by_key("trees").unwrap();
        assert_eq!(value(trees), None, "the title's");
        set(trees, Some(3));
        assert_eq!((hub::settings().title[trees], value(trees)), (Some(3), Some(3)));
        hub::note_title_own([2; KNOB_COUNT]);
        let request = hub::take_title_request().unwrap();
        let stores: Vec<_> = request.stores.iter().map(|s| (s.offset, s.value)).collect();
        assert_eq!(stores, [(KNOBS[trees].offset, 3)]);
        // Given back: what the title ships is asked and shown, before what was
        // read from it.
        let shipped = crate::profiles::shipped(trees).unwrap();
        set(trees, None);
        assert_eq!((hub::settings().title[trees], value(trees)), (None, Some(shipped)));
        assert_eq!(hub::take_title_request().unwrap().stores[0].value, shipped);
    }

    #[test]
    fn a_locked_setting_and_one_the_card_cannot_do_stay() {
        let _one = HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        hub::reset_for_test(Settings::default());
        for index in (0..KNOB_COUNT).filter(|&i| !KNOBS[i].state.adjustable()) {
            set(index, Some(0));
            assert!(!open(index));
        }
        let trees = by_key("trees").unwrap();
        hub::title_unavailable(trees, "why", "name");
        set(trees, Some(1));
        assert_eq!(hub::settings().title, Settings::default().title);
        assert!(!hub::title_request_waiting());
    }

    #[test]
    fn a_setting_of_the_next_start_shows_the_choice_and_asks_nothing_now() {
        let _one = HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        hub::reset_for_test(Settings::default());
        let at = by_key("rt_sun").unwrap();
        set(at, Some(2));
        assert_eq!(value(at), Some(2));
        assert!(!hub::title_request_waiting());
    }
}
