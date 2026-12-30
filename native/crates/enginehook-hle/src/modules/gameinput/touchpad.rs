//! A finger on a pad's touchpad and the map's cursor: who holds it. The
//! finger's way comes from the pads ([`enginehook_pads::touch`]); the cursor
//! is moved by the path the mouse already uses ([`super::nudge_map_cursor`]).
//! Off the map the finger does nothing, and the touchpad's click is a button
//! as before.

/// Whether the finger holds the map's cursor after this poll: it takes it by
/// moving on the map, and gives it back when a pad's stick or cross moves
/// the map or the map closes.
pub(super) fn holds(held: bool, map: bool, moved: bool, pad_moves: bool) -> bool {
    map && !pad_moves && (held || moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_finger_holds_the_cursor_until_the_pad_or_the_maps_end_takes_it() {
        assert!(holds(false, true, true, false), "taken by moving on the map");
        assert!(holds(true, true, false, false), "kept while resting");
        assert!(!holds(true, true, false, true), "a stick takes it back");
        assert!(!holds(false, true, true, true), "and wins over the finger");
        assert!(!holds(true, false, true, false), "not off the map");
        assert!(!holds(false, true, false, false));
    }
}
