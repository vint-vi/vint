//! What a press of the key asks of the title's view. The title does the rest:
//! it may refuse to enter, saves the distance and puts it back.

/// The title's first person, among the values of the view's state.
pub(super) const FIRST_PERSON: u32 = 2;

/// Who brought the first person view on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct View {
    /// The last update was asked to enter: this one tells whether it did.
    asked: bool,
    /// The view is first person because the key asked for it.
    pub(super) ours: bool,
}

/// What one update of the view is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Told {
    /// The answer to "was the toggle pressed".
    pub toggle: bool,
    /// Whether the title entered, in the update after the key asked.
    pub entered: Option<bool>,
}

impl View {
    /// Nothing to follow: without a press the title's answer stands.
    pub(super) const REST: View = View { asked: false, ours: false };

    /// One update. `on`: the setting; `title`: its own answer; `state`: the
    /// view's before the update; `pressed`: the key went down.
    pub(super) fn step(&mut self, on: bool, title: bool, state: u32, pressed: bool) -> Told {
        let first = state == FIRST_PERSON;
        let entered = std::mem::take(&mut self.asked).then_some(first);
        self.ours = first && (self.ours || entered.is_some());
        // Switched off while in it: out again, for as long as the title takes no press.
        let asks = if on { pressed } else { self.ours };
        self.asked = asks && !title && !first;
        Told { toggle: title || asks, entered }
    }
}
