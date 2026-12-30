use super::*;

#[test]
fn a_path_is_first_once_for_each_call() {
    let mut seen = Seen::new(8);
    assert_eq!(seen.note("CreateFileW", r"D:\a.rpf"), Note::First);
    assert_eq!(seen.note("CreateFileW", r"D:\a.rpf"), Note::Repeat(2));
    assert_eq!(seen.note("CreateFileW", r"d:\A.RPF"), Note::Repeat(3));
    assert_eq!(seen.note("fopen", r"D:\a.rpf"), Note::First);
}

#[test]
fn past_the_limit_one_note_says_so_and_known_paths_still_count() {
    let mut seen = Seen::new(2);
    assert_eq!(seen.note("fopen", "a"), Note::First);
    assert_eq!(seen.note("fopen", "b"), Note::First);
    assert_eq!(seen.note("fopen", "c"), Note::Full);
    assert_eq!(seen.note("fopen", "d"), Note::Unlisted);
    assert_eq!(seen.note("fopen", "c"), Note::Unlisted);
    assert_eq!(seen.note("fopen", "a"), Note::Repeat(2));
    assert_eq!(seen.paths.len(), 2);
}

#[test]
fn only_a_not_found_answer_to_an_attribute_query_is_expected() {
    for code in [Code::Win32(2), Code::Win32(3), Code::Errno(2)] {
        assert!(expected(Asked::Attributes, code), "{code:?}");
        assert!(!expected(Asked::Open, code), "{code:?}");
    }
    for code in [Code::Win32(5), Code::Win32(32), Code::Errno(13)] {
        assert!(!expected(Asked::Attributes, code), "{code:?}");
    }
}
