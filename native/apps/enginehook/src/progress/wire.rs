//! What the launcher and the preparation it started say to each other.
//!
//! Two private pipes, inherited by the child alone. The child writes lines:
//! `enginehook-progress <version>` first, then `at` lines, at last `done`. The
//! launcher writes `stop` or `skip`; the end of its pipe, closed or lost with
//! the launcher itself, means `stop`. The child finds its two handles in a
//! hidden option of its command ([`option`]), which the title's own relaunch
//! leaves out.
//!
//! Both ends are normally the same file. It can be replaced while the launcher
//! is open, so each end names its version, and what is not understood is an
//! error by name, never skipped.

use std::io::{BufRead, BufReader, Read};

use anyhow::{Context, Result, bail, ensure};

use super::{CHECK, COMPACT, STEPS, Snapshot, Stage};

pub(crate) const VERSION: u32 = 2;
const HELLO: &str = "enginehook-progress";
/// The most bytes of a line, and letters of a name.
const LINE: u64 = 4096;
const NAME: usize = 300;

fn same_version(version: &str) -> Result<()> {
    ensure!(
        version == VERSION.to_string(),
        "launcher-channel-version: the program was replaced while the launcher was open. Close the launcher and start it again"
    );
    Ok(())
}

/// The option for the child: `<version>:<progress handle>:<commands handle>`.
pub(crate) fn option(progress: usize, commands: usize) -> String {
    format!("--{}={VERSION}:{progress}:{commands}", enginehook_hle::modules::xgame::LAUNCHER_CHANNEL)
}

/// The handles the [`option`]'s value names: progress, commands.
pub(crate) fn handles(channel: &str) -> Result<(usize, usize)> {
    let mut parts = channel.split(':');
    same_version(parts.next().unwrap_or_default())?;
    let mut handle = || parts.next().and_then(|h| h.parse().ok()).filter(|h| *h != 0).context("launcher-channel-handle: not a handle");
    let both = (handle()?, handle()?);
    ensure!(parts.next().is_none(), "launcher-channel-handle: more than two");
    Ok(both)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Message {
    Hello,
    At(Snapshot),
    /// The preparation is over: the game starts, or the process ends.
    Done,
}

impl Message {
    /// The line, with its end.
    pub(crate) fn encode(&self) -> String {
        match self {
            Message::Hello => format!("{HELLO} {VERSION}\n"),
            Message::Done => "done\n".to_owned(),
            Message::At(s) => {
                let name: String = s.name.chars().take(NAME).map(|c| if c.is_control() { ' ' } else { c }).collect();
                let skip = u32::from(s.stage.skip);
                format!("at\t{}\t{}\t{skip}\t{}\t{}\t{}\t{}\t{}\t{name}\n", s.stage.id, s.step, s.index, s.count, s.done, s.total, s.seconds)
            }
        }
    }

    pub(crate) fn decode(line: &str) -> Result<Message> {
        if line == "done" {
            return Ok(Message::Done);
        }
        if let Some(version) = line.strip_prefix(HELLO) {
            same_version(version.trim_start())?;
            return Ok(Message::Hello);
        }
        at(line).map(Message::At).context("launcher-channel-message: not understood")
    }
}

fn at(line: &str) -> Option<Snapshot> {
    let mut parts = line.splitn(10, '\t');
    (parts.next()? == "at").then_some(())?;
    let id = parts.next()?;
    let stage = STEPS.into_iter().chain([COMPACT, CHECK, super::FLIGHT, super::REPORT]).find(|s| s.id == id)?;
    let step = parts.next()?.parse().ok().filter(|s| *s < STEPS.len())?;
    let skip = match parts.next()? {
        "0" => false,
        // Only a stage that may be skipped, in the runs that allow it.
        "1" if stage.skip => true,
        _ => return None,
    };
    let mut number = || parts.next()?.parse::<u64>().ok();
    let [index, count, done, total, seconds] = [number()?, number()?, number()?, number()?, number()?];
    let name = parts.next()?.to_owned();
    let stage = Stage { skip, ..stage };
    Some(Snapshot { stage, step, name, index: usize::try_from(index).ok()?, count: usize::try_from(count).ok()?, done, total, seconds })
}

/// What the launcher asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Stop,
    Skip,
}

impl Command {
    pub(crate) const fn line(self) -> &'static str {
        match self {
            Command::Stop => "stop\n",
            Command::Skip => "skip\n",
        }
    }

    pub(crate) fn decode(line: &str) -> Result<Command> {
        match line {
            "stop" => Ok(Command::Stop),
            "skip" => Ok(Command::Skip),
            _ => bail!("launcher-channel-command: not understood"),
        }
    }
}

/// The lines of one end.
pub(crate) struct Lines<R>(BufReader<R>);

impl<R: Read> Lines<R> {
    pub(crate) fn of(from: R) -> Self {
        Lines(BufReader::new(from))
    }

    /// The next whole line, without its end. `None`: the other end is gone,
    /// perhaps in the middle of a line.
    pub(crate) fn next(&mut self) -> Result<Option<String>> {
        let mut line = Vec::new();
        // A pipe whose writer is gone reads as its end.
        let read = (&mut self.0).take(LINE).read_until(b'\n', &mut line);
        if read.is_err() || line.pop() != Some(b'\n') {
            ensure!((line.len() as u64) < LINE - 1, "launcher-channel-message: a line without an end");
            return Ok(None);
        }
        String::from_utf8(line).map(Some).context("launcher-channel-message: not text")
    }
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
