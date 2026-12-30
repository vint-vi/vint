use super::*;
use enginehook_cache::pipeline_logs::Driver;

/// The build these walks are of.
const WALK: u64 = 9;

fn log(dir: &std::path::Path) -> (Writer, Prepared) {
    let driver = Driver { card: "card".into(), version: 1, generation: "0a1b2c3d".into() };
    let (writer, opened) = Writer::open(dir, Some(&driver)).unwrap();
    (writer, opened.prepared)
}

/// A walk that knows the keys 1 to 100.
fn walk() -> Known {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = log(dir.path());
    (1..=100).for_each(|key| writer.prepared(key, Answer::Made));
    drop(writer);
    Known::of(log(dir.path()).1, WALK)
}

#[test]
fn what_the_driver_has_is_left_out_after_the_tries() {
    let known = walk();
    assert_eq!(known.ask(&DriverKey(101)), Ask::New);
    for n in 0..TRIES {
        assert_eq!(known.ask(&DriverKey(1)), Ask::Try);
        // Some are slow: a busy disk, not an empty cache.
        known.tried(if n % 4 == 0 { SLOW } else { Duration::from_millis(1) });
    }
    assert!(!known.cold());
    assert_eq!((known.ask(&DriverKey(1)), known.ask(&DriverKey(101))), (Ask::Leave, Ask::New));
}

#[test]
fn an_emptied_driver_cache_is_asked_for_everything() {
    let known = walk();
    (0..TRIES).for_each(|_| known.tried(SLOW * 5));
    assert!(known.cold());
    assert_eq!(known.ask(&DriverKey(1)), Ask::New);
}

#[test]
fn what_the_driver_died_in_is_never_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = log(dir.path());
    writer.prepared(1, Answer::Crashed);
    writer.prepared(2, Answer::TimedOut);
    drop(writer);
    let known = Known::of(log(dir.path()).1, WALK);
    (0..TRIES).for_each(|_| known.tried(SLOW));
    assert!(known.cold());
    assert_eq!((known.ask(&DriverKey(1)), known.ask(&DriverKey(2))), (Ask::Avoid, Ask::Avoid), "an emptied cache changes nothing");
}

#[test]
fn a_walk_is_known_only_once_it_ended() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, prepared) = log(dir.path());
    let known = Known::of(prepared, WALK);
    known.answered(&DriverKey(1), Answer::Made);
    known.answered(&DriverKey(2), Answer::Refused("E_INVALIDARG".into()));
    drop(writer);
    let (writer, prepared) = log(dir.path());
    assert_eq!(Known::of(prepared, WALK).ask(&DriverKey(1)), Ask::New);
    writer.prepared(3, Answer::MadeInPlay);
    known.keep(&writer);
    drop(writer);
    let next = Known::of(log(dir.path()).1, WALK);
    assert_eq!((next.ask(&DriverKey(1)), next.ask(&DriverKey(2))), (Ask::Try, Ask::New), "a refusal is asked again");
    assert_eq!(next.ask(&DriverKey(3)), Ask::New, "compiled in play");
}

#[test]
fn a_record_is_made_only_by_a_walk_that_ended_and_rebuilt_it() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, prepared) = log(dir.path());
    let known = Known::of(prepared, WALK);
    assert!(known.unlinked(), "an earlier version's log, or a new one");
    // The record 70 is made, 71 has the description of 70, 72 was refused.
    known.answered(&DriverKey(1), Answer::Made);
    known.linked(70, &DriverKey(1));
    known.linked(71, &DriverKey(1));
    known.answered(&DriverKey(2), Answer::Refused("E_INVALIDARG".into()));
    known.linked(72, &DriverKey(2));
    // Stopped here, the walk has said nothing.
    drop(writer);
    let (writer, stopped) = log(dir.path());
    assert!(!stopped.walked(WALK) && !stopped.made(70, WALK), "a walk that did not end");
    known.keep(&writer);
    drop(writer);
    let (writer, after) = log(dir.path());
    assert_eq!([70, 71, 72, 73].map(|record| after.made(record, WALK)), [true, true, false, false], "73 was listed after the walk");
    // The next walk leaves the made ones and writes no link twice.
    let next = Known::of(after, WALK);
    assert!(!next.unlinked());
    next.linked(70, &DriverKey(1));
    next.linked(73, &DriverKey(1));
    next.keep(&writer);
    drop(writer);
    let last = log(dir.path()).1;
    assert!(last.made(73, WALK), "the same description as 70: the driver has it");
    assert!(!last.made(70, WALK + 1), "another build");
}
