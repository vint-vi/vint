//! A child that prepares: started with its two pipes ([`wire`]), followed on
//! a thread of its own until the game starts or the child has ended. The
//! window only looks at what the thread left and never waits. A game that
//! starts unprepared follows its own child the same way
//! ([`crate::prepare`]).

use std::io::{Error, PipeReader, PipeWriter, Write, pipe};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::System::Threading::TerminateProcess;

use super::child::{self, During, Ended, Failure, Running};
use crate::progress::Snapshot;
use crate::progress::wire::{self, Lines, Message};

/// What the child was started for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The game, after its preparation.
    Play,
    /// The benchmark, which starts the game in the same way.
    Benchmark,
    /// The preparation alone.
    Prepare,
    /// Recorded pipelines and shader checks only. Leave converted stores alone.
    Pipelines,
    /// The preparation alone, with an empty driver cache first.
    Clean,
}

impl Kind {
    /// The child goes on as the game once its preparation is over.
    pub fn is_the_game(self) -> bool {
        matches!(self, Kind::Play | Kind::Benchmark)
    }
}

/// How the preparation ended.
pub(crate) enum Outcome {
    /// The game starts; it is waited for as before.
    Playing(Running),
    Prepared,
    /// The player stopped it.
    Stopped,
    Failed(Failure),
}

#[derive(Default)]
struct Shared {
    at: Option<Snapshot>,
    outcome: Option<Outcome>,
}

/// Dropping it closes the pipes, which stops a child that still prepares.
pub(crate) struct Session {
    shared: Arc<Mutex<Shared>>,
    commands: Arc<Mutex<Option<PipeWriter>>>,
    asked: Arc<AtomicBool>,
    skipped: AtomicBool,
    pid: u32,
    /// `None`: one without a child, in the tests.
    process: Option<OwnedHandle>,
}

fn locked<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    /// Starts `command`, with `title_args` for the title itself; `news` is
    /// called, on another thread, whenever there is something new to look at.
    pub fn start(command: &mut Command, title_args: &[&str], kind: Kind, logs: PathBuf, news: impl Fn() + Send + 'static) -> std::io::Result<Session> {
        let (progress, to_launcher) = pipe()?;
        let (from_launcher, commands) = pipe()?;
        let running = spawn(command, title_args, (logs, kind), &to_launcher, &from_launcher)?;
        let (pid, process) = (running.pid(), running.process()?);
        // The child has its own: with these closed, its end is seen here.
        drop((to_launcher, from_launcher));
        let session = Session { shared: Arc::default(), commands: Arc::new(Mutex::new(Some(commands))), asked: Arc::default(), skipped: AtomicBool::new(false), pid, process: Some(process) };
        let (shared, commands, asked) = (session.shared.clone(), session.commands.clone(), session.asked.clone());
        std::thread::Builder::new().name("launcher-child".into()).spawn(move || {
            let outcome = follow(running, kind, progress, &commands, &asked, |at| {
                locked(&shared).at = Some(at);
                news();
            });
            locked(&shared).outcome = Some(outcome);
            news();
        })?;
        Ok(session)
    }

    pub fn at(&self) -> Option<Snapshot> {
        locked(&self.shared).at.clone()
    }

    /// The child has not ended and its preparation is not over.
    pub fn working(&self) -> bool {
        locked(&self.shared).outcome.is_none()
    }

    pub fn take_outcome(&self) -> Option<Outcome> {
        locked(&self.shared).outcome.take()
    }

    /// Asks the child to finish the item in hand and end.
    pub fn stop(&self) {
        self.asked.store(true, Relaxed);
        self.say(wire::Command::Stop);
    }

    pub fn stopping(&self) -> bool {
        self.asked.load(Relaxed)
    }

    /// Asks the child to leave the rest of the stage.
    pub fn skip(&self) {
        self.skipped.store(true, Relaxed);
        self.say(wire::Command::Skip);
    }

    pub fn skipped(&self) -> bool {
        self.skipped.load(Relaxed)
    }

    /// One without a child, at one moment.
    #[cfg(test)]
    pub fn pretend(at: Option<Snapshot>, outcome: Option<Outcome>) -> Session {
        let shared = Arc::new(Mutex::new(Shared { at, outcome }));
        Session { shared, commands: Arc::default(), asked: Arc::default(), skipped: AtomicBool::new(false), pid: 0, process: None }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Ends the child at once: for one that no longer listens.
    pub fn end(&self) {
        if let Some(process) = &self.process {
            // SAFETY: the handle is this session's own. A child that has ended
            // by itself meanwhile refuses it, which changes nothing.
            unsafe { TerminateProcess(process.as_raw_handle().cast(), 1) };
        }
    }

    fn say(&self, command: wire::Command) {
        if let Some(to) = locked(&self.commands).as_mut() {
            // A child that is gone does not hear it: its end is on the way.
            let _ = to.write_all(command.line().as_bytes());
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The thread that follows the child holds them too.
        drop(locked(&self.commands).take());
    }
}

/// Starts the child with its ends of the pipes. They can be inherited only
/// here: every process started meanwhile would get them too.
fn spawn(command: &mut Command, title_args: &[&str], (logs, kind): (PathBuf, Kind), progress: &PipeWriter, commands: &PipeReader) -> std::io::Result<Running> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = locked(&ONE);
    let handles = [progress.as_raw_handle(), commands.as_raw_handle()];
    let inherited = |on: bool| {
        handles.iter().try_for_each(|handle| {
            // SAFETY: a live handle of this process.
            let ok = unsafe { SetHandleInformation(handle.cast(), HANDLE_FLAG_INHERIT, if on { HANDLE_FLAG_INHERIT } else { 0 }) };
            if ok == 0 { Err(Error::last_os_error()) } else { Ok(()) }
        })
    };
    end_of_line(command, wire::option(handles[0] as usize, handles[1] as usize), title_args);
    let running = inherited(true).and_then(|()| child::start(command, logs, kind));
    inherited(false)?;
    running
}

/// The channel's option, then the title's own arguments: everything after
/// `--` is the title's.
fn end_of_line(command: &mut Command, channel: String, title_args: &[&str]) {
    command.arg(channel);
    if !title_args.is_empty() {
        command.arg("--").args(title_args);
    }
}

/// Reads the child until its preparation is over and says how it ended.
fn follow(running: Running, kind: Kind, progress: PipeReader, commands: &Mutex<Option<PipeWriter>>, asked: &AtomicBool, mut at: impl FnMut(Snapshot)) -> Outcome {
    let mut lines = Lines::of(progress);
    let (mut greeted, mut worked) = (false, false);
    // `Some(true)`: it said that it is over; `Some(false)`: it is gone.
    let over = loop {
        let message = lines.next().and_then(|line| line.as_deref().map(Message::decode).transpose());
        match message {
            Ok(Some(Message::Hello)) => greeted = true,
            Ok(Some(Message::At(now))) if greeted => {
                worked = true;
                at(now);
            }
            Ok(Some(Message::Done)) if greeted => break Ok(true),
            Ok(Some(_)) => break Err("launcher-channel-version: the program did not say its version".to_owned()),
            Ok(None) => break Ok(false),
            Err(error) => break Err(format!("{error:#}")),
        }
    };
    drop(lines);
    // The end of this pipe: a game that starts no longer listens, a child
    // that was not understood stops.
    drop(locked(commands).take());
    if over == Ok(true) && kind.is_the_game() {
        return Outcome::Playing(running);
    }
    let during = if !kind.is_the_game() || worked { During::Preparation } else { During::Start };
    let failure = match (running.wait(), over) {
        (ended, Err(line)) => {
            let failure = if let Ended::Failed(failure) = ended { failure } else { Failure::without_log() };
            Failure { line: Some(line), ..failure }
        }
        (Ended::Failed(failure), _) => failure,
        (Ended::Normal, Ok(true)) => return Outcome::Prepared,
        (Ended::Normal, Ok(false)) if asked.load(Relaxed) => return Outcome::Stopped,
        (Ended::Normal, Ok(false)) => Failure { line: Some("It ended before the preparation did, without an error.".to_owned()), ..Failure::without_log() },
    };
    Outcome::Failed(Failure { during, ..failure })
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
