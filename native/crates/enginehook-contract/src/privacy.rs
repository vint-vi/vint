//! The one filter every text the process writes goes through.
//!
//! People attach logs to public bug reports, so personal data is taken out
//! before the text leaves the process, always: there is no switch. The log
//! writer, the synchronous stop writer, the crash record, the text reports and
//! the [`println!`]/[`eprintln!`] of this crate (which replace the standard
//! ones in the product crates) all call [`scrub`].
//!
//! What is replaced, and by which token, is the table in `docs/debugging.md`
//! ("Tokens"); [`TOKENS`] is the same list. A path keeps its part below the
//! named root, always with `/`, so two users' logs of one error compare line
//! by line.
//!
//! The values to look for are learned at start ([`learn`]) and again when a
//! folder becomes known. Readers take no lock: the current [`Filter`] is one
//! atomic pointer, so the crash path may use it at any point. No filtering
//! happens on the frame path: the log's own thread does it.

mod filter;
mod units;
mod words;

use std::borrow::Cow;
use std::io::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, Ordering};

pub use filter::Filter;

/// EngineHook's own folder (settings, logs, default caches and saves).
pub const DATA: &str = "<data>";
/// The cache folder, wherever it is.
pub const CACHE: &str = "<cache>";
/// The saves folder, wherever it is.
pub const SAVES: &str = "<saves>";
/// The game's folder.
pub const GAME: &str = "<game>";
/// The program's folder, when it is not the game's.
pub const EXE: &str = "<exe>";
/// The Windows folder.
pub const WINDOWS: &str = "<windows>";
/// A user profile folder, or the user's name.
pub const USER: &str = "<user>";
/// Any other folder.
pub const PATH: &str = "<path>";
/// The computer's name or domain.
pub const PC: &str = "<pc>";
/// The name of another computer.
pub const HOST: &str = "<host>";
/// An IP address.
pub const IP: &str = "<ip>";
/// A MAC address.
pub const MAC: &str = "<mac>";
/// An e-mail address.
pub const MAIL: &str = "<mail>";
/// An account or console id.
pub const ID: &str = "<id>";
/// The system's name of an attached device (it holds serial numbers).
pub const DEVICE: &str = "<device>";
/// A command-line value.
pub const ARG: &str = "<arg>";

/// Every token, in the order of the table in `docs/debugging.md`.
pub const TOKENS: [&str; 16] =
    [DATA, CACHE, SAVES, GAME, EXE, WINDOWS, USER, PATH, PC, HOST, IP, MAC, MAIL, ID, DEVICE, ARG];

/// The personal values of this machine.
#[derive(Clone, Debug, Default)]
pub struct Known {
    /// Folders and the token each is written as. The longest match wins; of
    /// two equal folders, the first added.
    pub roots: Vec<(String, &'static str)>,
    /// The user's names (account, profile folder).
    pub users: Vec<String>,
    /// The computer's names.
    pub computers: Vec<String>,
}

impl Known {
    /// A user profile folder; its last part is the user's name.
    pub fn profile(&mut self, folder: &str) {
        if let Some(name) = folder.rsplit(['\\', '/']).find(|part| !part.is_empty()) {
            self.user(name);
        }
        self.root(folder, USER);
    }

    pub fn root(&mut self, folder: &str, token: &'static str) {
        if !folder.trim().is_empty() && !self.roots.iter().any(|(known, _)| known == folder) {
            self.roots.push((folder.to_owned(), token));
        }
    }

    pub fn user(&mut self, name: &str) {
        add(&mut self.users, name);
    }

    pub fn computer(&mut self, name: &str) {
        add(&mut self.computers, name);
    }
}

fn add(list: &mut Vec<String>, name: &str) {
    let name = name.trim();
    if !name.is_empty() && !list.iter().any(|known| known == name) {
        list.push(name.to_owned());
    }
}

/// The filter in use. Replaced whole by [`learn`]; an old one is never freed
/// (a reader may hold it), and `learn` runs a handful of times per process.
static FILTER: AtomicPtr<Filter> = AtomicPtr::new(std::ptr::null_mut());
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

/// Adds values to look for. Called at start and when a folder becomes known;
/// text written from then on is filtered with them.
pub fn learn(add: impl FnOnce(&mut Known)) {
    let mut guard = KNOWN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let known = guard.get_or_insert_with(Known::default);
    add(known);
    FILTER.store(Box::into_raw(Box::new(Filter::new(known))), Ordering::Release);
}

fn current() -> &'static Filter {
    let mut filter = FILTER.load(Ordering::Acquire);
    if filter.is_null() {
        // Text before the host's start call (a tool, a test): no name is
        // known yet, the rules that go by shape already hold.
        learn(|_| {});
        filter = FILTER.load(Ordering::Acquire);
    }
    // SAFETY: `learn` stored it from `Box::into_raw`, and it is never freed.
    unsafe { &*filter }
}

/// `text` without personal data.
pub fn scrub(text: &str) -> Cow<'_, str> {
    match current().scrub(text.as_bytes()) {
        Cow::Borrowed(_) => Cow::Borrowed(text),
        Cow::Owned(bytes) => Cow::Owned(match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(bad) => String::from_utf8_lossy(bad.as_bytes()).into_owned(),
        }),
    }
}

/// [`scrub`] for text that may not be UTF-8 (a UTF-16 or ANSI text inside a
/// log line).
pub fn scrub_bytes(text: &[u8]) -> Cow<'_, [u8]> {
    current().scrub(text)
}

/// Writes a text file, filtered.
pub fn write_file(path: impl AsRef<std::path::Path>, text: impl AsRef<str>) -> std::io::Result<()> {
    std::fs::write(path, scrub(text.as_ref()).as_bytes())
}

/// As [`write_file`], but refuse a name already taken by a file or link.
pub fn write_new_file(path: impl AsRef<std::path::Path>, text: impl AsRef<str>) -> std::io::Result<()> {
    std::fs::File::create_new(path)?.write_all(scrub(text.as_ref()).as_bytes())
}

/// A host name for a log line. A public name stays (it says which service was
/// asked); this computer's is [`PC`], one of the home or office network
/// [`HOST`], a numeric one [`IP`].
pub fn host(name: &str) -> String {
    const LOCAL: [&str; 9] = ["local", "lan", "home", "internal", "localdomain", "intranet", "corp", "box", "arpa"];
    let bare = name.trim_matches(['[', ']', '.']);
    if bare.parse::<std::net::IpAddr>().is_ok() || bare.eq_ignore_ascii_case("localhost") {
        return scrub(bare).into_owned();
    }
    let guard = KNOWN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let own = guard.as_ref().is_some_and(|known| known.computers.iter().any(|pc| pc.eq_ignore_ascii_case(bare)));
    drop(guard);
    match bare.rsplit_once('.') {
        _ if own => PC.to_owned(),
        Some((_, top)) if !LOCAL.iter().any(|local| top.eq_ignore_ascii_case(local)) => scrub(bare).into_owned(),
        _ => HOST.to_owned(),
    }
}

/// The command-line `args` for a log line: a switch keeps its name, every
/// value is [`ARG`].
pub fn arguments<S: AsRef<str>>(args: &[S]) -> String {
    let shown: Vec<String> = args
        .iter()
        .map(|arg| {
            let arg = arg.as_ref();
            let name = arg.split(['=', ':', ' ']).next().unwrap_or_default();
            let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
            if name.len() < 2 || !name.starts_with('-') || !name.chars().all(plain) {
                ARG.to_owned()
            } else if name.len() < arg.len() {
                format!("{name}={ARG}")
            } else {
                name.to_owned()
            }
        })
        .collect();
    shown.join(" ")
}

/// A text sink that filters whole lines: a line that arrives in pieces is held
/// until its end (or [`Lines::HOLD_MOST`] bytes), so a value split across two
/// writes is still found.
pub struct Lines<W: Write> {
    inner: W,
    held: Vec<u8>,
}

impl<W: Write> Lines<W> {
    /// The most bytes held without a line end.
    pub const HOLD_MOST: usize = 256 << 10;

    pub fn new(inner: W) -> Self {
        Self { inner, held: Vec::new() }
    }

    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// Writes the held piece of a line as it is, filtered.
    pub fn end_line(&mut self) -> std::io::Result<()> {
        if self.held.is_empty() {
            return Ok(());
        }
        let held = std::mem::take(&mut self.held);
        self.inner.write_all(&scrub_bytes(&held))
    }
}

impl<W: Write> Write for Lines<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let whole = buf.iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1);
        if whole > 0 {
            if self.held.is_empty() {
                self.inner.write_all(&scrub_bytes(&buf[..whole]))?;
            } else {
                self.held.extend_from_slice(&buf[..whole]);
                self.end_line()?;
            }
        }
        self.held.extend_from_slice(&buf[whole..]);
        if self.held.len() > Self::HOLD_MOST {
            self.end_line()?;
        }
        Ok(buf.len())
    }

    /// Flushes the whole lines. A piece of a line stays held.
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Write> Drop for Lines<W> {
    fn drop(&mut self) {
        let _ = self.end_line();
        let _ = self.inner.flush();
    }
}

/// The body of [`print!`](crate::print): use the macro.
#[doc(hidden)]
pub fn out(text: std::fmt::Arguments<'_>, end: &str) {
    std::print!("{}{end}", scrub(&text.to_string()));
}

/// The body of [`eprint!`](crate::eprint): use the macro.
#[doc(hidden)]
pub fn err(text: std::fmt::Arguments<'_>, end: &str) {
    std::eprint!("{}{end}", scrub(&text.to_string()));
}

/// `std::print!`, filtered. The product crates import this and the three
/// below over the standard ones at their root (`#[macro_use(...)]`).
#[macro_export]
macro_rules! print {
    ($($text:tt)*) => { $crate::privacy::out(::std::format_args!($($text)*), "") };
}

/// `std::println!`, filtered.
#[macro_export]
macro_rules! println {
    () => { $crate::privacy::out(::std::format_args!(""), "\n") };
    ($($text:tt)*) => { $crate::privacy::out(::std::format_args!($($text)*), "\n") };
}

/// `std::eprint!`, filtered.
#[macro_export]
macro_rules! eprint {
    ($($text:tt)*) => { $crate::privacy::err(::std::format_args!($($text)*), "") };
}

/// `std::eprintln!`, filtered.
#[macro_export]
macro_rules! eprintln {
    () => { $crate::privacy::err(::std::format_args!(""), "\n") };
    ($($text:tt)*) => { $crate::privacy::err(::std::format_args!($($text)*), "\n") };
}

#[cfg(test)]
mod tests;
