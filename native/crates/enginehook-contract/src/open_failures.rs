//! The title's file requests that failed, one line per distinct path.
//!
//! Without it a missing file leaves no trace: the error goes to the title,
//! which may skip the file in silence. Only the failure path calls this, so a
//! successful request pays nothing. The caller reads the error code first and
//! puts the thread's error state back afterwards; nothing here touches the OS.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

/// The most distinct (call, path) pairs remembered.
pub const MOST: usize = 1024;

/// What the failed call asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Asked {
    /// The file itself.
    Open,
    /// Only whether it is there and what it is.
    Attributes,
    /// To create, change, rename or delete something in the game's folder,
    /// which is never written: refused by us, not by the host.
    Change,
}

/// The code the title gets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Code {
    /// The Windows last-error value.
    Win32(u32),
    /// The C runtime's `errno`.
    Errno(i32),
}

impl Code {
    /// The answer "there is no such file (or folder)".
    fn not_found(self) -> bool {
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND; ENOENT.
        matches!(self, Code::Win32(2 | 3) | Code::Errno(2))
    }
}

/// Asking whether a file is there and being told no is an ordinary answer. A
/// failed open, or a question that could not be answered, is not.
fn expected(asked: Asked, code: Code) -> bool {
    asked == Asked::Attributes && code.not_found()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Note {
    First,
    /// Seen before; this many times now.
    Repeat(u64),
    /// The first path that did not fit.
    Full,
    Unlisted,
}

struct Seen {
    most: usize,
    /// Keyed by call and lower-cased path (Windows ignores the case).
    paths: HashMap<(&'static str, String), u64>,
    full: bool,
}

impl Seen {
    fn new(most: usize) -> Self {
        Self { most, paths: HashMap::new(), full: false }
    }

    fn note(&mut self, call: &'static str, path: &str) -> Note {
        let key = (call, path.to_ascii_lowercase());
        if let Some(count) = self.paths.get_mut(&key) {
            *count += 1;
            return Note::Repeat(*count);
        }
        if self.paths.len() < self.most {
            self.paths.insert(key, 1);
            return Note::First;
        }
        if std::mem::replace(&mut self.full, true) { Note::Unlisted } else { Note::Full }
    }
}

static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(|| Mutex::new(Seen::new(MOST)));

/// Records that `call` failed on `path` with `code`.
#[cold]
pub fn failed(call: &'static str, asked: Asked, path: &str, code: Code) {
    let note = SEEN.lock().unwrap_or_else(PoisonError::into_inner).note(call, path);
    report(note, call, asked, path, code);
}

fn report(note: Note, call: &'static str, asked: Asked, path: &str, code: Code) {
    match note {
        Note::First => {}
        Note::Repeat(count) => {
            if count.is_power_of_two() {
                tracing::debug!(path = %crate::privacy::scrub(path), call, count, "title file failure repeated");
            }
            return;
        }
        Note::Full => {
            tracing::warn!(listed = MOST, "title file failures: the list is full, further paths are not listed");
            return;
        }
        Note::Unlisted => return,
    }
    let path = crate::privacy::scrub(path);
    macro_rules! line {
        ($level:ident, $text:literal) => {
            match code {
                Code::Win32(error) => tracing::$level!(path = %format_args!("\"{path}\""), error, call, $text),
                Code::Errno(errno) => tracing::$level!(path = %format_args!("\"{path}\""), errno, call, $text),
            }
        };
    }
    if asked == Asked::Change {
        line!(warn, "title write into the game's folder refused");
    } else if expected(asked, code) {
        line!(info, "title file not found");
    } else if asked == Asked::Attributes {
        line!(warn, "title file attributes not read");
    } else {
        line!(warn, "title file not opened");
    }
}

#[cfg(test)]
mod tests;
