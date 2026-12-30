use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Instant;

use super::super::PIECES;
use super::*;

/// (stops, skips) after `words` and the end of the pipe.
fn heard(words: &str, finished: bool) -> (u32, u32) {
    let (stops, skips) = (Cell::new(0), Cell::new(0));
    listen(words.as_bytes(), &AtomicBool::new(finished), || stops.set(stops.get() + 1), || skips.set(skips.get() + 1));
    (stops.get(), skips.get())
}

#[test]
fn stop_skip_and_the_launchers_end_are_heard() {
    assert_eq!(heard("skip\nstop\n", true), (1, 1));
    assert_eq!(heard("", false), (1, 0), "a launcher that died stops the preparation");
    assert_eq!(heard("", true), (0, 0), "one that left after the preparation does not stop the game");
    assert_eq!(heard("pause\nskip\n", true), (1, 0), "a word of another version stops it, and no further word counts");
}

fn at(done: u64) -> Option<Snapshot> {
    Some(Snapshot { stage: PIECES, step: 0, name: "a.rpf".into(), index: 0, count: 1, done, total: 9, seconds: 0 })
}

#[test]
fn the_last_state_and_the_end_are_written_and_a_still_one_only_once() {
    let mut out = Vec::new();
    let (finish, finished) = channel();
    finish.send(()).unwrap();
    report(&mut out, || at(4), &finished);
    let text = String::from_utf8(out).unwrap();
    let lines: Vec<_> = text.lines().map(|l| Message::decode(l).unwrap()).collect();
    assert_eq!(lines, [Message::Hello, Message::At(at(4).unwrap()), Message::Done]);
}

/// Nobody reads the pipe: only the writing thread waits, and it goes on, with
/// the newest state, once the pipe is read.
#[test]
fn a_launcher_that_does_not_read_holds_only_the_writing_thread() {
    let (reader, writer) = std::io::pipe().unwrap();
    // Full but for a few bytes: the first line waits.
    let mut stuffing = writer.try_clone().unwrap();
    let stuffed = Arc::new(AtomicU64::new(0));
    let count = stuffed.clone();
    let filler = std::thread::spawn(move || {
        for _ in 0..200 {
            stuffing.write_all(&[b'x'; 1024]).unwrap();
            count.fetch_add(1024, Relaxed);
        }
    });
    std::thread::sleep(Duration::from_millis(100));
    assert!(stuffed.load(Relaxed) < 200 * 1024, "the pipe is full");
    let (finish, finished) = channel();
    let (wrote, written) = channel();
    std::thread::spawn(move || {
        report(writer, || at(8), &finished);
        wrote.send(()).unwrap();
    });
    let begun = Instant::now();
    finish.send(()).unwrap();
    assert!(begun.elapsed() < Duration::from_millis(100), "saying it is over never waits");
    assert!(written.recv_timeout(Duration::from_millis(300)).is_err(), "the writer does");
    let mut all = Vec::new();
    let mut reader = reader;
    reader.read_to_end(&mut all).unwrap();
    filler.join().unwrap();
    written.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(String::from_utf8(all).unwrap().replace('x', "").ends_with("done\n"));
}

#[test]
fn a_handle_that_is_no_pipe_is_refused() {
    use std::os::windows::io::AsRawHandle;
    let file = tempfile::tempfile().unwrap();
    for wrong in [file.as_raw_handle() as usize, 0xFFF0] {
        assert!(adopt(wrong).unwrap_err().to_string().starts_with("launcher-channel-handle"));
    }
}
