//! The child is this test program again, running only [`the_child`]: real
//! processes that abort, hang and end, with a stand-in for the driver.

use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;
use crate::launcher::session::Kind;
use crate::progress::{PIPELINES, Progress, link};

/// A test's limits: nothing here takes long but a loaded machine.
const SHORT: Limits = Limits { still: Duration::from_secs(3), leave: Duration::from_secs(20), restarts: 3 };
/// The pipelines a child is asked for.
const LISTED: std::ops::Range<u128> = 0..6;

/// What the children of one test share: their notes, what is refused, logs.
struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn start(&self, part: &str) -> std::io::Result<Session> {
        let mut command = Command::new(std::env::current_exe()?);
        command.args(["--exact", "prepare::child::tests::the_child", "--nocapture", "--", part]).arg(self.0.path());
        Session::start(&mut command, &[], Kind::Prepare, self.0.path().to_path_buf(), || {})
    }

    fn run(&self, part: &str, show: impl FnMut(&Session) -> Asked) -> (Result<End, Broken>, u32) {
        let started = Cell::new(0);
        let ended = run(
            self,
            &SHORT,
            || {
                started.set(started.get() + 1);
                self.start(part)
            },
            show,
        );
        (ended, started.get())
    }

    fn refused(&self) -> Vec<u128> {
        numbers(&self.0.path().join("refused"))
    }
}

fn numbers(file: &Path) -> Vec<u128> {
    std::fs::read_to_string(file).unwrap_or_default().lines().map(|line| line.parse().unwrap()).collect()
}

fn append(file: PathBuf, line: &str) {
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap();
    file.write_all(format!("{line}\n").as_bytes()).unwrap();
}

impl Entries for Folder {
    fn written(&self) -> u64 {
        std::fs::read_dir(self.0.path()).unwrap().flatten().map(|file| file.metadata().unwrap().len()).sum()
    }

    fn unfinished(&self, pid: u32) -> Vec<u128> {
        let ended = numbers(&self.0.path().join(format!("ended-{pid}")));
        let mut begun = numbers(&self.0.path().join(format!("begun-{pid}")));
        begun.retain(|entry| !ended.contains(entry));
        begun
    }

    fn refuse(&self, _pid: u32, entry: u128, hung: bool) {
        append(self.0.path().join("refused"), &entry.to_string());
        append(self.0.path().join("how"), if hung { "hung" } else { "crashed" });
    }
}

/// Not a test: what the child does. Nothing in a run of the tests.
#[test]
fn the_child() {
    let mut args = std::env::args().skip_while(|a| a != "--").skip(1);
    let (Some(part), Some(folder), Some(option)) = (args.next(), args.next(), args.next()) else { return };
    let folder = PathBuf::from(folder);
    let pid = std::process::id();
    link::connect(option.strip_prefix("--launcher-channel=")).unwrap();
    let progress = Progress::open();
    progress.stage(PIPELINES, 3);
    let note = |what: &str, entry: u128| append(folder.join(format!("{what}-{pid}")), &entry.to_string());
    let refused = numbers(&folder.join("refused"));
    if part == "crashes-outside" {
        std::process::abort();
    }
    if part == "new-cache" && !folder.join("met").exists() {
        std::fs::write(folder.join("met"), "").unwrap();
        append(folder.join(format!("enginehook-play-20261227-120000-{pid}.log")), &format!("Error: {}: again", crate::prewarm::NEW_DRIVER_CACHE));
        std::process::exit(1);
    }
    if part == "two-at-once" && !folder.join("met").exists() {
        std::fs::write(folder.join("met"), "").unwrap();
        note("begun", 2);
        note("begun", 3);
        std::process::abort();
    }
    for entry in LISTED.filter(|entry| !refused.contains(entry)) {
        progress.progress("a list", 0, 1, entry as u64, LISTED.end as u64);
        note("begun", entry);
        match part.as_str() {
            "crashes-in-2" | "two-at-once" if entry == 2 => std::process::abort(),
            "crashes-in-all" => std::process::abort(),
            "hangs-in-2" if entry == 2 => std::thread::sleep(Duration::from_secs(60)),
            "says-why" if entry == 2 => {
                append(folder.join(format!("enginehook-play-20261227-120000-{pid}.log")), "    1.0 #000001 [stop] STRICT STOP seam=a refusal=b");
                std::process::abort();
            }
            "works" => {
                while !progress.cancel_flag().load(std::sync::atomic::Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                std::process::exit(0);
            }
            _ => {}
        }
        note("ended", entry);
    }
    link::finish(true);
    std::process::exit(0);
}

#[test]
fn a_child_that_reaches_the_end_is_not_started_again() {
    let folder = Folder::new();
    assert_eq!(folder.run("ends", |_| Asked::Nothing), (Ok(End::Prepared), 1));
    assert!(folder.refused().is_empty());
}

#[test]
fn a_child_that_starts_a_new_driver_cache_is_followed_by_another() {
    let folder = Folder::new();
    assert_eq!(folder.run("new-cache", |_| Asked::Nothing), (Ok(End::Prepared), 2));
    assert!(folder.refused().is_empty());
}

#[test]
fn a_child_that_crashes_in_a_pipeline_goes_on_past_it() {
    let folder = Folder::new();
    assert_eq!(folder.run("crashes-in-2", |_| Asked::Nothing), (Ok(End::Prepared), 2));
    assert_eq!(folder.refused(), [2]);
}

#[test]
fn of_several_in_the_making_none_is_refused_before_one_is_alone() {
    let folder = Folder::new();
    assert_eq!(folder.run("two-at-once", |_| Asked::Nothing), (Ok(End::Prepared), 3));
    assert_eq!(folder.refused(), [2]);
}

#[test]
fn a_child_that_hangs_in_a_pipeline_is_ended_and_goes_on_past_it() {
    let folder = Folder::new();
    assert_eq!(folder.run("hangs-in-2", |_| Asked::Nothing), (Ok(End::Prepared), 2));
    assert_eq!(folder.refused(), [2]);
    assert_eq!(std::fs::read_to_string(folder.0.path().join("how")).unwrap(), "hung\n");
}

#[test]
fn the_restarts_are_bounded_and_what_was_refused_stays() {
    let folder = Folder::new();
    let (ended, started) = folder.run("crashes-in-all", |_| Asked::Nothing);
    assert_eq!((ended.unwrap_err().refusal, started), (RESTARTS, SHORT.restarts + 1));
    assert_eq!(folder.refused(), [0, 1, 2, 3]);
}

#[test]
fn a_reason_of_its_own_and_a_crash_outside_any_pipeline_are_not_repeated() {
    let folder = Folder::new();
    let (ended, started) = folder.run("says-why", |_| Asked::Nothing);
    assert_eq!((ended, started), (Err(Broken { refusal: FAILED, cause: "STRICT STOP seam=a refusal=b".into() }), 1));
    let (ended, started) = folder.run("crashes-outside", |_| Asked::Nothing);
    assert_eq!((ended.unwrap_err().refusal, started), (FAILED, 1));
    assert!(folder.refused().is_empty());
}

#[test]
fn a_skip_and_a_stop_end_the_child() {
    for asked in [Asked::Skip, Asked::Stop] {
        let folder = Folder::new();
        let ended = folder.run("works", |session| if session.at().is_some() { asked } else { Asked::Nothing });
        assert_eq!(ended, (Ok(End::Left(asked)), 1));
        assert!(folder.refused().is_empty());
    }
}
