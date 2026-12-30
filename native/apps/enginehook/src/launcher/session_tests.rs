//! The child is this test program again, running only [`the_child`]: the
//! real pipes, the real end of a process.

use std::io::Read;
use std::process::Stdio;
use std::time::{Duration, Instant};

use super::*;
use crate::progress::{PIPELINES, Progress, TEXTURES, link};

const LONG: Duration = Duration::from_secs(30);

fn session(part: &str, kind: Kind) -> (tempfile::TempDir, Session) {
    let logs = tempfile::tempdir().unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "launcher::session::tests::the_child", "--nocapture", "--", part]);
    let session = Session::start(&mut command, &[], kind, logs.path().to_path_buf(), || {}).unwrap();
    (logs, session)
}

fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let begun = Instant::now();
    loop {
        if let Some(seen) = look() {
            return seen;
        }
        assert!(begun.elapsed() < LONG, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn outcome(session: &Session) -> Outcome {
    until("the end", || session.take_outcome())
}

/// The child's part and channel: what [`session`] put after `--`, then the
/// option [`Session::start`] added.
fn given() -> Option<(String, String)> {
    let mut args = std::env::args().skip_while(|a| a != "--").skip(1);
    let (part, option) = (args.next()?, args.next()?);
    Some((part, option.strip_prefix("--launcher-channel=")?.to_owned()))
}

/// Not a test: what the child does. Nothing in a run of the tests.
#[test]
fn the_child() {
    let Some((part, channel)) = given() else { return };
    if part == "other-version" {
        use std::os::windows::io::FromRawHandle;
        let (progress, commands) = wire::handles(&channel).unwrap();
        // SAFETY: this process's own handles, given by the launcher.
        let (mut to, mut from) = unsafe { (std::fs::File::from_raw_handle(progress as _), std::fs::File::from_raw_handle(commands as _)) };
        to.write_all(b"enginehook-progress 99\n").unwrap();
        // The launcher closes its end: a clean stop, not a kill.
        from.read_to_end(&mut Vec::new()).unwrap();
        std::process::exit(0);
    }
    assert!(link::connect(Some(&channel)).unwrap());
    let progress = Progress::open();
    let work = |stage, step, leave: &AtomicBool| {
        progress.stage(stage, step);
        let begun = Instant::now();
        for done in 0.. {
            progress.progress("an item", 0, 1, done, 1_000_000);
            std::thread::sleep(Duration::from_millis(5));
            if leave.load(Relaxed) {
                return;
            }
            if begun.elapsed() > LONG {
                std::process::exit(9);
            }
        }
    };
    match part.as_str() {
        "works" => {
            work(TEXTURES, 1, progress.cancel_flag());
            std::process::exit(0);
        }
        "skips" => {
            work(PIPELINES, 3, progress.skip_flag());
            link::finish(true);
            std::process::exit(0);
        }
        "plays" => {
            link::finish(false);
            std::thread::sleep(Duration::from_millis(500));
            // The launcher's end is closed by now: no stop for a game.
            std::process::exit(if progress.cancel_flag().load(Relaxed) { 6 } else { 5 });
        }
        "fails" => {
            progress.stage(TEXTURES, 1);
            std::thread::sleep(Duration::from_millis(600));
            std::process::exit(3);
        }
        // Ends at once, and leaves a process that lives on for a while.
        "leaves-a-child" => {
            let mut other = Command::new("ping.exe");
            other.args(["-n", "15", "127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            std::process::exit(0);
        }
        part => panic!("{part}"),
    }
}

#[test]
fn a_stop_ends_the_child_cleanly() {
    let (_logs, session) = session("works", Kind::Play);
    let at = until("progress", || session.at().filter(|at| at.done > 0));
    assert_eq!((at.stage, at.name.as_str(), at.total), (TEXTURES, "an item", 1_000_000));
    session.stop();
    assert!(session.stopping() && matches!(outcome(&session), Outcome::Stopped));
}

/// Its pipes close as they do when the launcher itself is gone.
#[test]
fn a_launcher_that_dies_stops_the_child_cleanly() {
    let (_logs, session) = session("works", Kind::Prepare);
    until("progress", || session.at());
    let shared = session.shared.clone();
    drop(session);
    // The code is the clean end's: another would say so.
    let Outcome::Failed(failure) = until("the end", || locked(&shared).outcome.take()) else { panic!("not an end") };
    assert_eq!(failure.code, "");
}

#[test]
fn a_skip_leaves_the_stage_and_the_preparation_ends_well() {
    let (_logs, session) = session("skips", Kind::Prepare);
    until("progress", || session.at().filter(|at| at.stage.skip));
    session.skip();
    assert!(matches!(outcome(&session), Outcome::Prepared));
}

#[test]
fn a_game_that_starts_goes_on_without_the_launcher() {
    let (_logs, session) = session("plays", Kind::Play);
    let Outcome::Playing(running) = outcome(&session) else { panic!("it does not play") };
    drop(session);
    let Ended::Failed(failure) = running.wait() else { panic!("its code is 5") };
    assert_eq!((failure.during, failure.code.as_str()), (During::Game, "5"));
}

#[test]
fn a_failure_gives_its_code_and_what_it_was_doing() {
    let (_logs, session) = session("fails", Kind::Play);
    let Outcome::Failed(failure) = outcome(&session) else { panic!("it failed") };
    assert_eq!((failure.during, failure.code.as_str()), (During::Preparation, "3"));
}

#[test]
fn a_program_of_another_version_is_named_and_not_killed() {
    let (_logs, session) = session("other-version", Kind::Play);
    let Outcome::Failed(failure) = outcome(&session) else { panic!("it was understood") };
    assert!(failure.line.unwrap().starts_with("launcher-channel-version"));
    assert_eq!(failure.code, "");
}

/// The pipes reach the child alone: a process it leaves behind must not keep
/// the launcher waiting.
#[test]
fn the_pipes_reach_no_further_process() {
    let begun = Instant::now();
    let (_logs, session) = session("leaves-a-child", Kind::Play);
    assert!(matches!(outcome(&session), Outcome::Failed(f) if f.line.as_deref().is_some_and(|l| l.contains("before the preparation did"))));
    assert!(begun.elapsed() < Duration::from_secs(10));
}

/// The line the launcher starts the game with, as `play` reads it.
#[test]
fn the_titles_arguments_come_after_the_channel() {
    let line = |title: &[&str]| {
        let mut command = child::command(std::path::Path::new("enginehook.exe"), Kind::Play, std::path::Path::new("game.exe"), &[]);
        end_of_line(&mut command, wire::option(188, 204), title);
        command.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>()
    };
    let channel = wire::option(188, 204);
    assert_eq!(line(&[]), ["play", &channel], "nothing for the title");
    let skip = enginehook_hle::modules::xgame::SKIP_INTRO;
    assert_eq!(line(&[skip]), ["play", &channel, "--", "-skipToIIS"]);
}
