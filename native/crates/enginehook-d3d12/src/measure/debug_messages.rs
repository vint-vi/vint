//! Diagnostics builds only: every different message of the D3D12 debug layer,
//! told in the log when it first comes and counted from then on.
//!
//! The layer calls [`heard`] for each message, on the thread and inside the
//! call that made it. Two messages are the same when their id and their text
//! are, without the addresses and creation numbers in it ([`shape`]): what is
//! left of an object is its name. The first of a kind is written at once with
//! who called; the counts follow every [`TELL_EVERY`] and in a stop.
//!
//! Nothing is left out in silence. An id keeps [`TEXTS_MOST`] texts; the
//! messages with further ones are counted together under the id, and the log
//! says so when it begins. Notes of the layer (severity info and below) are
//! not taken.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_MESSAGE_CALLBACK_FLAG_NONE, D3D12_MESSAGE_CATEGORY, D3D12_MESSAGE_ID, D3D12_MESSAGE_SEVERITY,
    D3D12_MESSAGE_SEVERITY_WARNING, ID3D12InfoQueue, ID3D12InfoQueue1,
};
use windows::core::{Interface, PCSTR};

use crate::device::severity_name;
use crate::error::{Error, Result, Step, hr};

/// The different texts one id keeps.
const TEXTS_MOST: usize = 64;
/// How often the counts that moved are written.
const TELL_EVERY: Duration = Duration::from_secs(10);

/// One different message.
struct Message {
    /// Its place in the order they first came, from 1.
    n: usize,
    severity: D3D12_MESSAGE_SEVERITY,
    count: u64,
    /// `count` when it was last written.
    told: u64,
    /// The title's draw lists it came in, for a message of a recording call
    /// (index in the title's table; none on a thread that records none).
    draw_lists: BTreeSet<u32>,
}

/// What one id has.
#[derive(Default)]
struct Id {
    texts: HashMap<String, Message>,
    /// Messages whose text came after [`TEXTS_MOST`] others, and how many of
    /// them were written.
    beyond: u64,
    beyond_told: u64,
}

/// What a message is to the log.
#[derive(Debug, PartialEq, Eq)]
enum First {
    /// The first of its kind, the `n`th.
    New(usize),
    /// The first that its id has no room for.
    Full,
    Known,
}

#[derive(Default)]
struct Book {
    ids: HashMap<i32, Id>,
    /// Different messages kept.
    kept: usize,
    told_at: Option<Instant>,
}

impl Book {
    fn note(&mut self, severity: D3D12_MESSAGE_SEVERITY, id: i32, text: &str, draw_list: u32) -> First {
        let entry = self.ids.entry(id).or_default();
        let full = entry.texts.len() == TEXTS_MOST;
        let (message, first) = match entry.texts.entry(shape(text)) {
            Entry::Occupied(held) => (held.into_mut(), First::Known),
            Entry::Vacant(_) if full => {
                entry.beyond += 1;
                return if entry.beyond == 1 { First::Full } else { First::Known };
            }
            Entry::Vacant(free) => {
                self.kept += 1;
                (free.insert(Message { n: self.kept, severity, count: 0, told: 0, draw_lists: BTreeSet::new() }), First::New(self.kept))
            }
        };
        message.count += 1;
        if draw_list != 0 {
            message.draw_lists.insert(draw_list);
        }
        first
    }

    /// The counts that moved since they were last written, when that is due.
    fn due(&mut self, now: Instant) -> Vec<String> {
        if now.duration_since(*self.told_at.get_or_insert(now)) < TELL_EVERY {
            return Vec::new();
        }
        self.told_at = Some(now);
        self.lines(false)
    }

    /// One line a message, in the order they came: the ones that moved, or
    /// `all` with their texts.
    fn lines(&mut self, all: bool) -> Vec<String> {
        let mut lines = Vec::new();
        for (id, entry) in &mut self.ids {
            for (text, message) in &mut entry.texts {
                let new = message.count - message.told;
                if new == 0 && !all {
                    continue;
                }
                message.told = message.count;
                let mut line = format!("n={} severity={} id={id} count={} new={new}", message.n, severity_name(message.severity), message.count);
                if !message.draw_lists.is_empty() {
                    let _ = write!(line, " draw_lists={:?}", message.draw_lists);
                }
                if all {
                    let _ = write!(line, " {text}");
                }
                lines.push((message.n, line));
            }
            let new = entry.beyond - entry.beyond_told;
            if entry.beyond != 0 && (new != 0 || all) {
                entry.beyond_told = entry.beyond;
                lines.push((usize::MAX, format!("id={id} count={} new={new} with texts beyond the {TEXTS_MOST} kept of this id", entry.beyond)));
            }
        }
        lines.sort();
        lines.into_iter().map(|(_, line)| line).collect()
    }
}

/// `text` without what differs between two objects of one name: a `*` for the
/// number of `#77281`, for a hexadecimal number of five digits and more (an
/// address, a size) and for one behind a `+` (an offset). Flags and formats
/// are shorter and stay.
fn shape(text: &str) -> String {
    let bytes = text.as_bytes();
    let run = |from: usize, digit: fn(&u8) -> bool| bytes[from..].iter().take_while(|byte| digit(byte)).count();
    let mut out = String::with_capacity(text.len());
    let (mut at, mut kept) = (0, 0);
    while at < bytes.len() {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let (prefix, digits, least) = match bytes[at] {
            b'#' => (1, run(at + 1, u8::is_ascii_digit), 1),
            b'0' if bytes.get(at + 1) == Some(&b'x') && !before.is_some_and(|byte| byte.is_ascii_alphanumeric()) => {
                (2, run(at + 2, u8::is_ascii_hexdigit), if before == Some(b'+') { 1 } else { 5 })
            }
            _ => (0, 0, 1),
        };
        if digits < least {
            at += 1;
            continue;
        }
        // Only ASCII was read since `kept`'s own boundary: both cuts are on one.
        out.push_str(&text[kept..at + prefix]);
        out.push('*');
        at += prefix + digits;
        kept = at;
    }
    out.push_str(&text[kept..]);
    out
}

static BOOK: LazyLock<Mutex<Book>> = LazyLock::new(Mutex::default);
/// Presents so far.
static FRAME: AtomicU64 = AtomicU64::new(0);

/// Has every message of `queue`'s device brought to [`heard`], for the life of
/// the device.
pub(crate) fn listen(queue: &ID3D12InfoQueue) -> Result<()> {
    let queue: ID3D12InfoQueue1 = queue.cast().map_err(|e| Error::Hr { step: Step::DebugMessageQueue, code: e.code() })?;
    let mut cookie = 0;
    // SAFETY: `heard` is a function of the program and reads no context.
    hr(Step::DebugMessageQueue, unsafe {
        queue.RegisterMessageCallback(Some(heard), D3D12_MESSAGE_CALLBACK_FLAG_NONE, std::ptr::null_mut(), &mut cookie)
    })
}

/// One message, inside the call that made it. The layer may hold locks here:
/// no D3D12 call, and [`BOOK`] is never held over one.
unsafe extern "system" fn heard(
    _category: D3D12_MESSAGE_CATEGORY,
    severity: D3D12_MESSAGE_SEVERITY,
    id: D3D12_MESSAGE_ID,
    text: PCSTR,
    _context: *mut core::ffi::c_void,
) {
    if severity.0 > D3D12_MESSAGE_SEVERITY_WARNING.0 {
        return;
    }
    // SAFETY: the layer hands a terminated string that lives for the call.
    let text = if text.is_null() { Default::default() } else { String::from_utf8_lossy(unsafe { text.as_bytes() }) };
    let draw_list = super::gpu_events::draw_list();
    let first = BOOK.lock().unwrap_or_else(PoisonError::into_inner).note(severity, id.0, &text, draw_list);
    let frame = FRAME.load(Ordering::Relaxed);
    match first {
        First::Known => {}
        First::New(n) => tracing::warn!("d3d12-debug new n={n} severity={} id={} frame={frame} draw_list={draw_list} {text} | by {}", severity_name(severity), id.0, callers()),
        First::Full => tracing::warn!("d3d12-debug limit id={} frame={frame}: {TEXTS_MOST} different texts are kept of this id, the messages with further ones are only counted; this is the first: {text}", id.0),
    }
}

/// Who made the call: the frames of this thread outside the runtime and its
/// layer, innermost first.
fn callers() -> String {
    let frames = enginehook_seam::stack::capture(2);
    let named = frames.iter().map(|&at| match enginehook_seam::stack::title_rva(at) {
        Some((rva, _)) => format!("title+{rva:#x}"),
        None => enginehook_seam::stack::describe(at),
    });
    who(named)
}

/// `frames` without those of the runtime and its layers. Some submissions are
/// checked later, on a thread of the runtime whose stack holds nothing of
/// ours: said in words, the names in the message are the lead then.
fn who(frames: impl Iterator<Item = String>) -> String {
    let of = |frame: &str, module: &str| frame.get(..module.len()).is_some_and(|head| head.eq_ignore_ascii_case(module));
    let ours: Vec<String> = frames.filter(|frame| !["d3d12", "dxgidebug"].iter().any(|module| of(frame, module))).collect();
    if ours.iter().all(|frame| ["ntdll", "kernel32", "kernelbase"].iter().any(|module| of(frame, module))) {
        return "a thread of the runtime".to_owned();
    }
    ours.join(" < ")
}

/// A frame was presented: writes the counts when they are due.
pub(crate) fn presented() {
    let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
    let lines = BOOK.lock().unwrap_or_else(PoisonError::into_inner).due(Instant::now());
    for line in lines {
        tracing::warn!("d3d12-debug so far frame={frame} {line}");
    }
}

/// Every different message with its count, for a stop. A stop may come while
/// another thread is in [`heard`]: it does not wait for it.
pub(crate) fn report(out: &mut String) {
    let Ok(mut book) = BOOK.try_lock() else {
        out.push_str("d3d12-debug the counts are in use by another thread\n");
        return;
    };
    for line in book.lines(true) {
        let _ = writeln!(out, "d3d12-debug in all {line}");
    }
}

#[cfg(test)]
#[path = "tests/debug_messages.rs"]
mod tests;
