//! The archive index read against the stall watchdog's rule: slow reads that
//! end are progress, a read that never ends is a stall.

use std::cell::Cell;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc;

use enginehook_contract::progress::{Progress as Counts, Stall, Watch};

use super::*;

const LIMIT_MS: u64 = 20_000;

fn counts(conversions: u64) -> Counts {
    let mut counts = Counts::default();
    counts.counts[Signal::Convert as usize] = conversions;
    counts
}

#[test]
fn a_slow_index_read_that_advances_is_not_a_stall() {
    let mut watch = Watch::new(LIMIT_MS, 32, 0, counts(0));
    let ended = Cell::new(0);
    let mut read = counted(|_, buf| { buf.fill(1); Ok(()) }, || ended.set(ended.get() + 1));
    // Each read takes 15 s; the index takes five minutes.
    for n in 1..=20 {
        let mut buf = [0; 4];
        read(n * 64, &mut buf).unwrap();
        assert_eq!(buf, [1; 4]);
        assert_eq!(watch.step(n * 15_000, counts(ended.get())), None, "read {n}");
    }
}

#[test]
fn a_blocked_index_read_is_a_stall() {
    let ended = AtomicU64::new(0);
    let (release, blocked) = mpsc::channel::<()>();
    let (entered, inside) = mpsc::channel();
    std::thread::scope(|scope| {
        let ended = &ended;
        scope.spawn(move || {
            let mut read = counted(
                |at, _| {
                    if at != 0 {
                        entered.send(()).unwrap();
                        blocked.recv().unwrap();
                    }
                    Ok(())
                },
                || {
                    ended.fetch_add(1, Ordering::Relaxed);
                },
            );
            read(0, &mut []).unwrap();
            read(64, &mut []).unwrap();
        });
        inside.recv().unwrap();
        let mut watch = Watch::new(LIMIT_MS, 32, 0, counts(0));
        let now = || counts(ended.load(Ordering::Relaxed));
        assert_eq!(watch.step(1_000, now()), None, "the first read ended");
        assert_eq!(watch.step(20_999, now()), None);
        assert_eq!(watch.step(21_000, now()), Some(Stall::PresentStalled));
        release.send(()).unwrap();
    });
    assert_eq!(ended.load(Ordering::Relaxed), 2);
}

#[test]
fn a_piece_that_does_not_unpack_names_its_file() {
    let told = damaged(INFLATE_FAILED, r"pack\story\story.rpf").unwrap();
    assert!(told.starts_with(DAMAGED) && told.contains(r"pack\story\story.rpf."), "{told}");
    assert!(damaged(INFLATE_SIZE, "a.rpf").is_some());
    assert_eq!(damaged(ARCHIVE_IO, "a.rpf"), None, "the disk, not the file");
    assert_eq!(damaged(CANCELLED, "a.rpf"), None);
}

#[test]
fn a_failed_read_is_not_progress() {
    let ended = Cell::new(0);
    let mut read = counted(|_, _| Err(walk::READ), || ended.set(ended.get() + 1));
    assert!(read(0, &mut []).is_err());
    assert_eq!(ended.get(), 0);
}
