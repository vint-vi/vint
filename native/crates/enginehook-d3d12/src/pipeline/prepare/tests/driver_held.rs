use std::time::Duration;

use super::*;

const KEY: &str = "0a1b2c3d";

#[test]
fn only_a_sure_sign_says_that_the_cache_is_gone() {
    let at = |hour: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(hour * 3600);
    let (marked, now) = (at(10), at(20));
    assert_eq!(judge(&[at(9), at(9)], marked, now, true), Held::There);
    assert_eq!(judge(&[at(12), at(9)], marked, now, true), Held::There, "a file more is no reset");
    assert!(matches!(judge(&[at(12), at(11)], marked, now, false), Held::Gone(_)));
    assert!(matches!(judge(&[], marked, now, true), Held::Gone(_)));
    assert!(matches!(judge(&[], marked, now, false), Held::Unknown(_)), "a driver that keeps them elsewhere");
    assert!(matches!(judge(&[at(21)], marked, now, true), Held::Unknown(_)));
    assert!(matches!(judge(&[at(12)], at(21), now, true), Held::Unknown(_)));
}

/// A reset as the driver's settings do it: the whole folder goes.
#[test]
fn a_reset_is_seen_once_by_who_had_files() {
    let (driver, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let dir = driver.path().join("cache");
    let files = |generation: &str| Files::of(&dir, KEY, generation);
    let marked = SystemTime::now();
    let gone = |generation: &str| matches!(files(generation).held(folder.path(), marked), Held::Gone(_));
    files("one").note(folder.path());
    assert!(!gone("one"), "never seen");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("ffffffff.a.0.parc"), b"another program's").unwrap();
    files("one").note(folder.path());
    assert!(!gone("one"), "still none of ours");
    std::fs::write(dir.join("0A1B2C3D.a.0.parc"), b"ours").unwrap();
    files("one").note(folder.path());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(gone("one") && gone("one"), "looking changes nothing");
    assert!(!gone("two"), "seen under another name");
    files("one").note(folder.path());
    assert!(!gone("one"), "a driver that makes no files any more does not prepare at every start");
}
