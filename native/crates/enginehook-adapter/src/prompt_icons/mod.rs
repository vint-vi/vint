//! Seam `policy/prompt-icons`: which picture a button prompt shows.
//!
//! Three decisions, one answer:
//! - which control the text names is read just before by the engine: the class
//!   has the number of a button only, and whose keys press it depends on the
//!   control.
//!
//! Each hook asks the program for another name first; what the name means is
//! decided in `enginehook_game::prompts`. Every other name passes as it is.

mod install;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::ffi::{CStr, c_char};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_keys::bindings::Meant;

pub use install::{audit, install, install_table};

/// Seam of the class lookup.
pub const SEAM: &str = "policy/prompt-icons";

const UNRESOLVED: Refusal = Refusal::new("prompt-icons-hook-without-install");
const LONG_NAME: Refusal = Refusal::new("prompt-icons-name-too-long");

/// The class to look up in place of the one of this name, for a control of the
/// kind said; `None`: that one.
pub type Answer = fn(&[u8], Meant) -> Option<&'static [u8]>;

static ANSWER: OnceLock<Answer> = OnceLock::new();

/// Who names the classes. Without it, or with a second one, nothing changes.
pub fn answer_with(answer: Answer) -> bool {
    ANSWER.set(answer).is_ok()
}

/// The function as it was, set by `install`.
static LOOKUP: AtomicUsize = AtomicUsize::new(0);
/// The function the text's call named, set by `install`.
static CREATE: AtomicUsize = AtomicUsize::new(0);
/// The function that reads a text's mark, set by `install`.
static READ: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The control of the mark this thread read last. The title makes the
    /// pictures of a mark right after it, in the same function, one for each
    /// button.
    static MARKED: Cell<Meant> = const { Cell::new(Meant::Now) };
}

/// A value of the interface runtime: its kind is in the low five bits, an
/// object's address 16 bytes in.
#[repr(C)]
struct Value {
    kind: u32,
    more: [u32; 3],
    object: usize,
}

const KIND: u32 = 0x1F;
const CLASS: u32 = 0xC;

type Lookup = unsafe extern "system" fn(usize, usize, *mut Value, *const u8, u32);

/// A name no class has gives a null class and raises nothing: a movie that has
/// the title's icons but none of ours gets the class it asked for.
unsafe extern "system" fn class_lookup(vm: usize, domain: usize, out: *mut Value, name: *const u8, len: u32) {
    let lookup = LOOKUP.load(Ordering::Acquire);
    if lookup == 0 {
        stop(SEAM, UNRESOLVED);
    }
    // SAFETY: `install` stored the function as it was, of this signature.
    let lookup: Lookup = unsafe { std::mem::transmute(lookup) };
    if let Some(answer) = ANSWER.get()
        && !name.is_null()
        // SAFETY: the name of the caller, `len` bytes alive for the call.
        && let Some(other) = answer(unsafe { std::slice::from_raw_parts(name, len as usize) }, Meant::Now)
    {
        // SAFETY: the title's own arguments, with a name that is never freed;
        // `out` holds a value, which the call replaces.
        let found = unsafe {
            lookup(vm, domain, out, other.as_ptr(), other.len() as u32);
            (*out).kind & KIND == CLASS && (*out).object != 0
        };
        if found {
            return;
        }
    }
    // SAFETY: the title's own call.
    unsafe { lookup(vm, domain, out, name, len) }
}

type Read = unsafe extern "system" fn(usize, *const c_char, usize) -> u32;

/// The most bytes of a mark that say which control it names.
const MARK_BYTES: usize = 32;

/// In place of the call of an engine function before the pictures of a mark
/// are made: (reader, the mark, its answer), the low byte says whether it is
/// one.
unsafe extern "system" fn text_mark(reader: usize, mark: *const c_char, out: usize) -> u32 {
    let read = READ.load(Ordering::Acquire);
    if read == 0 {
        stop(SEAM, UNRESOLVED);
    }
    let mut control = [0u8; MARK_BYTES];
    if !mark.is_null() {
        for (at, byte) in control.iter_mut().enumerate() {
            // SAFETY: the caller's mark ends in a zero byte, where this stops.
            match unsafe { mark.add(at).read() } {
                0 => break,
                other => *byte = other as u8,
            }
        }
    }
    MARKED.set(Meant::of(control.strip_prefix(b"~").unwrap_or(&control)));
    // SAFETY: `install` stored the function the call named, of this signature;
    // the title's own arguments.
    unsafe { std::mem::transmute::<usize, Read>(read)(reader, mark, out) }
}

/// The title copies a class name into 128 bytes, its end included.
const NAME_BYTES: usize = 128;

type Create = unsafe extern "system" fn(usize, usize, *const c_char, usize, i32, i32, usize) -> u32;

/// In place of the call of an engine function that makes the picture of a
/// button in a line of text: (parent, out object, class name, instance name,
/// flags, argument count, arguments), the low byte of the answer says whether
/// it was made. When the live icon cannot be made the title's class is, as in
/// [`class_lookup`].
unsafe extern "system" fn text_picture(parent: usize, out: usize, name: *const c_char, instance: usize, flags: i32, count: i32, arguments: usize) -> u32 {
    let create = CREATE.load(Ordering::Acquire);
    if create == 0 {
        stop(SEAM, UNRESOLVED);
    }
    // SAFETY: `install` stored the function the call named, of this signature.
    let create: Create = unsafe { std::mem::transmute(create) };
    if let Some(answer) = ANSWER.get()
        && !name.is_null()
        // SAFETY: the caller's name, which ends in a zero byte.
        && let Some(other) = answer(unsafe { CStr::from_ptr(name) }.to_bytes(), MARKED.get())
    {
        MARKED.set(MARKED.get().next_picture());
        let mut text = [0u8; NAME_BYTES];
        match text.get_mut(..other.len()) {
            Some(start) if other.len() < NAME_BYTES => start.copy_from_slice(other),
            _ => stop(SEAM, LONG_NAME),
        }
        // SAFETY: the title's own arguments, with a name it copies.
        let made = unsafe { create(parent, out, text.as_ptr().cast(), instance, flags, count, arguments) };
        let done = made & 0xFF != 0;
        report(done, name, other);
        if done {
            return made;
        }
    }
    // SAFETY: the title's own call.
    unsafe { create(parent, out, name, instance, flags, count, arguments) }
}

/// One line for the first text picture that was exchanged, one for the first
/// that could not be.
fn report(done: bool, name: *const c_char, other: &[u8]) {
    static SAID: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
    if SAID[usize::from(done)].load(Ordering::Relaxed) || SAID[usize::from(done)].swap(true, Ordering::Relaxed) {
        return;
    }
    // SAFETY: as in the caller.
    let title = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    let ours = String::from_utf8_lossy(other);
    if done {
        tracing::info!(%title, %ours, "prompts: a button picture in a line of text is a live icon");
    } else {
        tracing::warn!(%title, %ours, "prompts: a button picture in a line of text stays the title's: no live icon was made");
    }
}
