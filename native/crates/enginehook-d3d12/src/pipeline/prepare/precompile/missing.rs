//! Whether listed entries lack a stage, noted by the pre-create walk for the
//! next boot.
//!
//! The forms pass ([`super::forms`]) needs the whole pre-create list to know
//! which listed stages the store lacks. The walk reads that list anyway and
//! meets every such entry, so it leaves the count in the store and
//! a boot whose stamp matches reads the list only when there is one to look
//! at. A pass that ran marks the count checked: entries no container can
//! make do not start it again until their number changes. A new translator
//! has its own set, note included; its own run covers every form.
//!
//! The set's file proves each record, and a set that lost one is not finished:
//! its own run covers every form then. The walk has the note on the disk before
//! it calls the pipelines prepared.

use super::StageStore;

/// The note's name in the shader store.
pub(in crate::pipeline) const NOTE: &str = "stages-missing";

fn read(store: &StageStore) -> Option<String> {
    // An empty one takes an earlier one back.
    store.note(NOTE).and_then(|note| String::from_utf8(note).ok()).filter(|text| !text.is_empty())
}

fn checked_line(count: &str) -> String {
    format!("checked = {count}\n")
}

/// Whether listed entries lack a stage no forms pass looked for yet.
pub(in crate::pipeline) fn due(store: &StageStore) -> bool {
    store.note(NOTE).is_some_and(|note| says_due(&note))
}

/// [`due`] of the note's own bytes.
pub(in crate::pipeline) fn says_due(note: &[u8]) -> bool {
    note.starts_with(b"due = ")
}

/// Whether the last whole walk met entries without a stage, looked for since or
/// not.
pub(in crate::pipeline) fn noted(store: &StageStore) -> bool {
    read(store).is_some()
}

/// The list gained `count` entries no walk met yet (merged lists,
/// [`super::super::prewarm`]): the next forms pass looks at them.
pub(in crate::pipeline) fn request(store: &StageStore, count: usize) {
    store.set_note(NOTE, format!("due = {count}\n").as_bytes());
}

/// A forms pass ran over the list.
pub(in crate::pipeline) fn checked(store: &StageStore) {
    if let Some(count) = read(store).as_deref().and_then(|text| text.trim_end().strip_prefix("due = ")) {
        store.set_note(NOTE, checked_line(count).as_bytes());
    }
}

/// A finished walk met `count` entries whose stage the store lacks.
pub(in crate::pipeline) fn note(store: &StageStore, count: usize) {
    match read(store) {
        None if count == 0 => {}
        Some(_) if count == 0 => store.set_note(NOTE, b""),
        Some(text) if text == checked_line(&count.to_string()) => {}
        _ => request(store, count),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_stage_is_looked_for_once_until_the_count_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = &StageStore::open(dir.path(), 1).unwrap();
        assert!(!due(store), "nothing noted");
        note(store, 0);
        assert!(!due(store));
        note(store, 3);
        assert!(due(store));
        checked(store);
        assert!(!due(store), "looked for");
        note(store, 3);
        assert!(!due(store), "the same entries: not again");
        note(store, 4);
        assert!(due(store), "a new one");
        note(store, 0);
        assert!(!due(store));
        checked(store);
        assert!(!due(store), "nothing to mark");
    }
}
