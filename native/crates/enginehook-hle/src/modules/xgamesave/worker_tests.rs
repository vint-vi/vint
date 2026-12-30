//! The saves on the stop path: what a stop waits for, and that nothing makes
//! it wait for ever.

use super::*;

const HERE: &str = "modules::xgamesave::worker::tests::";
/// In the folder a child starts in: it is meant to end.
const MARK: &str = "a child that stops";

fn soon(ms: u64) -> Instant {
    Instant::now() + Duration::from_millis(ms)
}

/// Hands over a save its worker cannot write yet, because this thread or
/// another one holds the saves, and stops.
fn stop_with_a_save_in_flight(held_here: bool) {
    let root = std::env::current_dir().unwrap();
    if !root.join(MARK).exists() {
        return;
    }
    enginehook_seam::panic::install();
    super::super::flush_at_stop();
    let own = held_here.then(saves_lock);
    if own.is_none() {
        let (held, ready) = channel();
        std::thread::spawn(move || {
            let _saves = saves_lock();
            held.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(800));
        });
        ready.recv().unwrap();
    }
    let update = Update {
        name: "Slot".into(),
        dir: container_dir(&root, "Slot"),
        display: Some("one".into()),
        changes: vec![("a".into(), Some(b"kept".to_vec()))],
    };
    let block = Box::leak(Box::new(AsyncBlock { queue: std::ptr::null(), context: std::ptr::null_mut(), callback: None, internal: [0; 4] }));
    assert_eq!(submit(update, block), S_OK);
    enginehook_contract::refusal::stop("test/save", enginehook_contract::refusal::Refusal::new("test-stop"))
}

#[test]
#[ignore = "the child of the test below"]
fn child_with_the_saves_held_elsewhere() {
    stop_with_a_save_in_flight(false);
}

#[test]
#[ignore = "the child of the test below"]
fn child_with_the_saves_held_by_the_stop() {
    stop_with_a_save_in_flight(true);
}

#[test]
fn a_stop_waits_for_the_save_it_would_cut() {
    // The stopping thread itself can hold what the worker needs: then the stop
    // ends at its budget, without the save.
    for (child, says, kept) in
        [("child_with_the_saves_held_elsewhere", "saves=done", true), ("child_with_the_saves_held_by_the_stop", "saves=failed", false)]
    {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(MARK), "").unwrap();
        let begun = Instant::now();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{HERE}{child}"), "--ignored", "--nocapture"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && text.contains("STRICT STOP seam=test/save refusal=test-stop"), "{text}");
        assert!(text.contains(says), "{child}: {text}");
        assert!(begun.elapsed() < Duration::from_secs(60), "{child}: {:?}", begun.elapsed());
        let found = current(&container_dir(dir.path(), "Slot")).ok().flatten();
        assert_eq!(found.is_some(), kept, "{child}");
    }
}

/// The flush on the save worker, with the list of saves locked by the caller,
/// and with a save that never ends.
#[test]
fn the_flush_comes_back_wherever_the_stop_is_raised() {
    let dir = PathBuf::from("a save that does not end");
    begin(&dir);
    let begun = Instant::now();
    assert_eq!(flush(soon(50)), Flushed::Failed);
    let on_worker = std::thread::spawn(|| {
        WORKER.set(true);
        flush(soon(60_000))
    });
    assert_eq!(on_worker.join().unwrap(), Flushed::Skipped);
    {
        let _held = pending();
        assert_eq!(flush(soon(50)), Flushed::Failed);
    }
    assert!(begun.elapsed() < Duration::from_secs(20), "{:?}", begun.elapsed());
    done(&dir);
    assert_eq!(flush(soon(20_000)), Flushed::Done);
}
