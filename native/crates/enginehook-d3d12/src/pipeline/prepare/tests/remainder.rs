//! What is done with one description, without a device.

use super::*;
use crate::pipeline::prepare::compiling::Stages;
use enginehook_cache::pipeline_logs::{Driver, Writer};

const WALK: u64 = 9;

fn shape() -> Shape<'static> {
    Shape { kind: "compute", bytes: [0; 3], stages: Stages::Keys([None; 3]), form: None }
}

/// The log an earlier session left: the driver made 1, compiled 2 in play, died
/// in 3; the record 70 is the key 1.
fn asking() -> Asking {
    let dir = tempfile::tempdir().unwrap();
    let driver = Driver { card: "card".into(), version: 1, generation: "0a1b2c3d".into() };
    let (writer, _) = Writer::open(dir.path(), Some(&driver)).unwrap();
    writer.prepared(1, Answer::Made);
    writer.prepared(2, Answer::MadeInPlay);
    writer.prepared(3, Answer::Crashed);
    writer.linked(70, 1, WALK);
    drop(writer);
    Asking::of(Writer::open(dir.path(), Some(&driver)).unwrap().1.prepared, WALK)
}

/// A create the driver is never to be asked for.
fn never() -> windows::core::Result<ID3D12PipelineState> {
    panic!("the driver was asked")
}

#[test]
fn the_driver_is_asked_only_for_what_nothing_says_it_has() {
    let asking = asking();
    let nothing = |_: &DriverKey| false;
    assert_eq!(asking.ask(&DriverKey(1), shape(), nothing, None, never), Outcome::Known, "a walk made it");
    assert_eq!(asking.ask(&DriverKey(3), shape(), nothing, None, never), Outcome::Skipped(SKIP_DRIVER_DIED));
    assert_eq!(asking.ask(&DriverKey(2), shape(), |_| true, None, never), Outcome::Present, "the title made it in this session");
    // Compiled in play by an earlier session, and one nothing is known of: asked.
    // So is one a walk made, when its pipeline is to be kept.
    let keep = |_: ID3D12PipelineState| -> () { panic!("nothing was made") };
    for (key, keep) in [(2, None), (4, None), (1, Some(&keep as &dyn Fn(ID3D12PipelineState)))] {
        let asked = std::cell::Cell::new(false);
        let refuse = || {
            asked.set(true);
            Err(windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG))
        };
        assert_eq!(asking.ask(&DriverKey(key), shape(), nothing, keep, refuse), Outcome::Skipped(crate::pipeline::prepare::precreate::SKIP_DRIVER));
        assert!(asked.get());
    }
    assert_eq!(asking.counts(), Counts { driver_had: 1, held: 1, ..asking.counts() });
    assert_eq!((asking.counts().found, asking.counts().compiled, asking.counts().kept), (0, 0, 0));
}

#[test]
fn a_link_the_log_has_is_not_written_again() {
    let asking = asking();
    assert!(asking.made(70) && !asking.made(71));
    // Outside a session nothing is written; the answer is what would be.
    assert!(!asking.link(70, &DriverKey(1)));
    assert!(asking.link(70, &DriverKey(5)), "another description now");
    assert!(asking.link(71, &DriverKey(1)));
}
