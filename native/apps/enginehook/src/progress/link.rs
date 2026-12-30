//! The side of the process the launcher started: its progress goes to the
//! launcher, and the launcher's word comes back. Two threads of its own, so
//! that neither the conversion nor the start of the game ever waits for a
//! launcher that reads slowly.

use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};

use super::Snapshot;
use super::wire::{self, Command, Lines, Message};

/// At most this often a line is written, and only when something moved.
const EVERY: Duration = Duration::from_millis(250);
/// How long a process that is about to end waits for its last line to go out.
const LAST_LINE: Duration = Duration::from_secs(5);

struct Link {
    finish: Mutex<Sender<()>>,
    written: Mutex<Receiver<()>>,
}

static LINK: OnceLock<Link> = OnceLock::new();
/// The preparation is over: the end of the launcher's pipe means nothing.
static FINISHED: AtomicBool = AtomicBool::new(false);

/// Takes up the launcher's pipes, named by the value of its option; `false`:
/// this process was not started by the launcher. Call it before anything that may start another process: until
/// then the handles can be inherited.
pub(crate) fn connect(handles: Option<&str>) -> Result<bool> {
    let Some(handles) = handles else { return Ok(false) };
    let (progress, commands) = wire::handles(handles)?;
    let (progress, commands) = (adopt(progress)?, adopt(commands)?);
    let (finish, finished) = channel();
    let (wrote, written) = channel();
    let thread = |name: &str| std::thread::Builder::new().name(name.into());
    thread("launcher-progress").spawn(move || {
        report(progress, super::snapshot, &finished);
        let _ = wrote.send(());
    })?;
    thread("launcher-commands").spawn(move || listen(commands, &FINISHED, super::ask_stop, super::ask_skip))?;
    ensure!(LINK.set(Link { finish: Mutex::new(finish), written: Mutex::new(written) }).is_ok(), "launcher-channel-twice");
    Ok(true)
}

/// Whether the launcher shows this process's progress.
pub(crate) fn connected() -> bool {
    LINK.get().is_some()
}

/// The preparation is over; nothing without a launcher. A process that ends
/// now (`ends`) first lets the last line out, for a bounded time.
pub(crate) fn finish(ends: bool) {
    let Some(link) = LINK.get() else { return };
    FINISHED.store(true, Relaxed);
    // The thread may be gone with the launcher.
    let _ = link.finish.lock().unwrap_or_else(PoisonError::into_inner).send(());
    if ends {
        let _ = link.written.lock().unwrap_or_else(PoisonError::into_inner).recv_timeout(LAST_LINE);
    }
}

/// One of the launcher's handles, for this process alone from now on.
fn adopt(handle: usize) -> Result<File> {
    let handle = handle as HANDLE;
    // SAFETY: both calls only look at the handle's number and refuse a wrong
    // one; a pipe's handle given in the channel belongs to this process.
    unsafe {
        ensure!(GetFileType(handle) == FILE_TYPE_PIPE, "launcher-channel-handle: not a pipe");
        ensure!(SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) != 0, "launcher-channel-handle: {}", std::io::Error::last_os_error());
        Ok(File::from_raw_handle(handle.cast()))
    }
}

/// Writes what moved, until the preparation is over or the launcher is gone
/// (then [`listen`] hears it too).
fn report(mut to: impl Write, now: impl Fn() -> Option<Snapshot>, finished: &Receiver<()>) {
    let mut write = |message: &Message| to.write_all(message.encode().as_bytes());
    let mut last = None;
    let mut open = write(&Message::Hello);
    while open.is_ok() {
        let over = finished.recv_timeout(EVERY) != Err(RecvTimeoutError::Timeout);
        let at = now();
        if at != last
            && let Some(at) = &at
        {
            open = write(&Message::At(at.clone()));
        }
        last = at;
        if over {
            let _ = write(&Message::Done);
            return;
        }
    }
}

/// Does what the launcher asks. Its end, or a word that is not understood,
/// stops the preparation: nobody could see or stop it any more.
fn listen(from: impl Read, finished: &AtomicBool, stop: impl Fn(), skip: impl Fn()) {
    let mut lines = Lines::of(from);
    loop {
        let command = lines.next().and_then(|line| line.as_deref().map(Command::decode).transpose());
        match command.context("the launcher's words") {
            Ok(Some(Command::Skip)) => skip(),
            Ok(Some(Command::Stop)) => stop(),
            Ok(None) => {
                if !finished.load(Relaxed) {
                    tracing::info!("preparation: the launcher closed, stopping");
                    stop();
                }
                return;
            }
            Err(error) => {
                enginehook_contract::sink::urgent(&format!("Error: {error:#}\n"));
                stop();
                return;
            }
        }
    }
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
