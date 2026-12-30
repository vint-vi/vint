//! What is prepared, for which driver, what stays and what goes, without a
//! device.

use super::*;

const ADAPTER: &str = "1002-744c-05061043-c8";
const A: &str = "aaaaaaaaaaaaaaaa0000000000000000";
const B: &str = "bbbbbbbbbbbbbbbb0000000000000000";
const TAG: u64 = 7;

fn mark(dir: &Path, key: &str) -> Mark {
    Mark::of(dir, ADAPTER, TAG, key, "left_out = 0\n")
}

/// A finished walk of `key`'s build and what it refused.
fn run(dir: &Path, key: &str) -> PathBuf {
    let mark = mark(dir, key);
    mark.finish().unwrap();
    std::fs::write(mark.path().with_extension(REFUSED), b"some").unwrap();
    mark.path().to_owned()
}

#[test]
fn a_mark_holds_for_its_build_driver_and_choice_alone() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let a = mark(dir, A);
    assert_eq!(a.state().unwrap(), State::None);
    a.finish().unwrap();
    assert!(a.finished());
    assert_eq!(mark(dir, B).state().unwrap(), State::None);
    assert_eq!(Mark::of(dir, ADAPTER, TAG + 1, A, "left_out = 0\n").state().unwrap(), State::OtherDriver);
    assert_eq!(Mark::of(dir, ADAPTER, TAG, A, "left_out = 1\n").state().unwrap(), State::OtherInputs);
    // Two builds in turn both find theirs.
    mark(dir, B).finish().unwrap();
    assert!(a.finished() && mark(dir, B).finished());
    // A walk that begins and does not end leaves nothing prepared.
    a.begin().unwrap();
    a.begin().unwrap();
    assert_eq!(a.state().unwrap(), State::None);
    // An earlier version's marker of the same name is none.
    std::fs::write(a.path(), A).unwrap();
    assert!(!a.finished());
}

#[test]
fn another_driver_is_seen_once_and_only_when_a_file_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    assert!(!other_driver(dir, ADAPTER, TAG).unwrap(), "no file proves nothing");
    note_driver(dir, ADAPTER, TAG).unwrap();
    assert!(!other_driver(dir, ADAPTER, TAG).unwrap());
    assert!(other_driver(dir, ADAPTER, TAG + 1).unwrap());
    assert!(!other_driver(dir, "1002-164e-00000000-c9", TAG + 1).unwrap(), "another adapter");
    note_driver(dir, ADAPTER, TAG + 1).unwrap();
    assert!(!other_driver(dir, ADAPTER, TAG + 1).unwrap());
    std::fs::write(dir.join(format!("{ADAPTER}.{DRIVER}")), b"damaged").unwrap();
    assert!(!other_driver(dir, ADAPTER, TAG).unwrap(), "damaged: it may be the same");
}

#[test]
fn an_earlier_versions_libraries_say_the_driver_and_are_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let library = dir.join(format!("{ADAPTER}.psolib"));
    let second = dir.join(format!("{ADAPTER}-bbbbbbbbbbbbbbbb.psolib"));
    write_sealed(&library, TAG, b"library").unwrap();
    std::fs::write(&second, b"damaged").unwrap();
    assert!(!other_driver(dir, ADAPTER, TAG).unwrap());
    assert!(other_driver(dir, ADAPTER, TAG + 1).unwrap());
    // One of this driver is enough, whatever the other is.
    write_sealed(&second, TAG + 1, b"library").unwrap();
    assert!(!other_driver(dir, ADAPTER, TAG).unwrap() && !other_driver(dir, ADAPTER, TAG + 1).unwrap());
    let mark = run(dir, A);
    remove_all(dir).unwrap();
    assert!(!mark.exists() && !mark.with_extension(REFUSED).exists());
    assert!(library.exists() && second.exists(), "never but by the player");
}

#[test]
fn the_player_removes_what_other_builds_and_versions_left() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (a, b) = (run(dir, A), run(dir, B));
    let earlier = [a.with_extension(LIBRARY), a.with_extension("held"), dir.join(format!("{ADAPTER}.psolib"))];
    for file in &earlier {
        std::fs::write(file, [1; 1000]).unwrap();
    }
    let other = dir.join("1002-164e-00000000-c9.psolib");
    std::fs::write(&other, b"library").unwrap();
    let [own, old] = sets(dir, A).unwrap();
    assert_eq!((own.len(), old.len()), (2, 5));
    let bytes: u64 = old.iter().map(|(.., bytes)| bytes).sum();
    assert!(bytes > 3000);
    assert_eq!(remove_old(dir, A).unwrap(), bytes);
    assert!(a.exists() && a.with_extension(REFUSED).exists(), "this build's stay");
    assert!(!b.exists() && !b.with_extension(REFUSED).exists() && earlier.iter().all(|file| !file.exists()));
    assert!(other.exists(), "an adapter without a mark of this build");
}

#[test]
fn before_this_build_prepared_none_is_old() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let b = run(dir, B);
    std::fs::write(own(dir, ADAPTER, A), A).unwrap();
    assert_eq!(sets(dir, A).unwrap(), [vec![], vec![]], "an earlier version's marker of the same name is no mark");
    assert_eq!(remove_old(dir, A).unwrap(), 0);
    assert!(b.exists());
}
