use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::*;

/// Every registered flush runs once, in order, and the report names each.
#[test]
fn a_run_calls_every_registered_flush() {
    let stores = StoreFlushes::new();
    let calls = Arc::new(AtomicU32::new(0));
    for name in ["assets", "shaders"] {
        let calls = calls.clone();
        assert!(stores.add(
            name,
            Box::new(move |_| {
                calls.fetch_add(1, Ordering::Relaxed);
                Flushed::Done
            })
        ));
    }
    assert!(stores.add("own-writer", Box::new(|_| Flushed::Skipped)));
    let report = stores.run(Duration::from_secs(5));
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert_eq!(report.to_string(), "assets=done shaders=done own-writer=skipped-on-writer");
    // Not once per process: the clean end and a later stop both flush.
    stores.run(Duration::from_secs(5));
    assert_eq!(calls.load(Ordering::Relaxed), 4);
}

/// The budget is one deadline for all flushes: each receives it, and a flush
/// whose turn comes after it is not called at all.
#[test]
fn the_budget_bounds_the_whole_run() {
    let stores = StoreFlushes::new();
    let late = Arc::new(AtomicU32::new(0));
    assert!(stores.add(
        "slow",
        Box::new(|deadline| {
            // A well-behaved flush waits no longer than its deadline.
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            Flushed::Failed
        })
    ));
    let seen = late.clone();
    assert!(stores.add(
        "late",
        Box::new(move |_| {
            seen.fetch_add(1, Ordering::Relaxed);
            Flushed::Done
        })
    ));
    let started = Instant::now();
    let report = stores.run(Duration::from_millis(50));
    assert!(started.elapsed() < Duration::from_secs(2), "the run returned near its budget");
    assert_eq!(report.stores, vec![("slow", Flushed::Failed), ("late", Flushed::Failed)]);
    assert_eq!(late.load(Ordering::Relaxed), 0);
}

/// A flush that panics is named as failed and the others still run.
#[test]
fn a_panicking_flush_fails_alone() {
    let stores = StoreFlushes::new();
    assert!(stores.add("bad", Box::new(|_| panic!("flush went wrong"))));
    assert!(stores.add("good", Box::new(|_| Flushed::Done)));
    let report = stores.run(Duration::from_secs(5));
    assert_eq!(report.stores, vec![("bad", Flushed::Failed), ("good", Flushed::Done)]);
}

/// A second stop while one thread is flushing waits for it and does not
/// flush again; past its own budget it reports `busy`.
#[test]
fn a_second_run_waits_for_the_first() {
    let stores = Arc::new(StoreFlushes::new());
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = std::sync::Mutex::new(released);
    let calls = Arc::new(AtomicU32::new(0));
    let seen = calls.clone();
    let entered_tx = std::sync::Mutex::new(entered_tx);
    assert!(stores.add(
        "held",
        Box::new(move |_| {
            if seen.fetch_add(1, Ordering::Relaxed) == 0 {
                let _ = entered_tx.lock().unwrap().send(());
                let _ = released.lock().unwrap().recv();
            }
            Flushed::Done
        })
    ));
    let first = {
        let stores = stores.clone();
        std::thread::spawn(move || stores.run(Duration::from_secs(30)))
    };
    entered.recv().unwrap();
    let second = stores.run(Duration::from_millis(30));
    assert!(second.busy && second.stores.is_empty());
    assert_eq!(second.to_string(), "busy");
    release.send(()).unwrap();
    assert_eq!(first.join().unwrap().stores, vec![("held", Flushed::Done)]);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn a_full_table_refuses_the_registration() {
    let stores = StoreFlushes::new();
    for _ in 0..STORE_FLUSH_MOST {
        assert!(stores.add("one", Box::new(|_| Flushed::Done)));
    }
    assert!(!stores.add("extra", Box::new(|_| Flushed::Done)));
}

/// The start facts keep their order, and a name given again has one value.
#[test]
fn the_start_facts_are_one_line() {
    add_start_fact("flavour", "standard");
    add_start_fact("lanes", "unknown");
    add_start_fact("lanes", "32..64");
    assert_eq!(start_facts(), "flavour=standard lanes=32..64");
}
