//! The game's folder is never written. On the console it is a read-only
//! volume; here it holds the user's own copy of the game, so every title call
//! that would create, change, rename or delete something in it is refused with
//! "access denied" and named in the log.
//!
//! Only a call that writes asks: an open for reading pays one comparison of
//! its flags. The folders of ours that the title does write (saves, temporary
//! files) are drives of their own and stay open to it also when the user keeps
//! them inside the game's folder.

use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, SetLastError};
use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows_sys::Win32::Storage::FileSystem::GetFullPathNameW;

use super::*;

/// The C runtime's "permission denied".
pub(super) const EACCES: i32 = 13;

/// The rights an open needs to change a file: generic all and write; delete,
/// write DAC and owner; maximum allowed; write and append data, extended
/// attributes, attributes.
const CHANGES: u32 = 0x1000_0000 | 0x4000_0000 | 0x000D_0000 | 0x0200_0000 | 0x0000_0116;
const DELETE_ON_CLOSE: u32 = 0x0400_0000;
const OPEN_EXISTING: u32 = 3;
const OPEN_ALWAYS: u32 = 4;

static ROOT: OnceLock<Vec<u16>> = OnceLock::new();

/// Names the game's folder, once, before the title runs.
pub fn protect(root: &Path) {
    let root = root_wide(root);
    if ROOT.get_or_init(|| root.clone()) != &root {
        tracing::warn!("files: the game's folder is already named, the second one is not protected");
    }
}

/// [`refused`] for an open: with these arguments it could change, create or
/// delete a file. `path` is asked only then; a read of a file that is there
/// passes also when the title would have made a missing one.
pub(super) fn refused_open<P: AsRef<[u16]>>(call: &'static str, path: impl FnOnce() -> P, access: u32, disposition: u32, flags: u32) -> bool {
    if access & CHANGES != 0 || flags & DELETE_ON_CLOSE != 0 || !matches!(disposition, OPEN_EXISTING | OPEN_ALWAYS) {
        return refused(call, &[terminated(path().as_ref())]);
    }
    disposition == OPEN_ALWAYS && refused_new(call, terminated(path().as_ref()))
}

/// A path with its NUL as a pointer; null for no path.
fn terminated(path: &[u16]) -> *const u16 {
    if path.last() == Some(&0) { path.as_ptr() } else { std::ptr::null() }
}

/// Whether a C `fopen` mode writes: everything but a plain read. What follows
/// a comma names an encoding.
pub(super) fn mode_changes(mode: impl IntoIterator<Item = u16>) -> bool {
    mode.into_iter().take_while(|&c| c != u16::from(b',')).any(|c| [b'w', b'a', b'+', b'D'].map(u16::from).contains(&c))
}

/// The same for `_open` flags: write only, read and write, append, delete on
/// close, create, truncate.
pub(super) const fn low_changes(flags: i32) -> bool {
    flags & (0x1 | 0x2 | 0x8 | 0x40 | 0x100 | 0x200) != 0
}

/// The same for the stream library's open mode: out, append, truncate.
pub(super) const fn stream_changes(mode: i32) -> bool {
    mode & (0x2 | 0x8 | 0x10) != 0
}

/// The code units of a NUL-terminated string, without the NUL.
pub(super) fn units<'a>(text: *const u16) -> &'a [u16] {
    if text.is_null() {
        return &[];
    }
    // SAFETY: a NUL-terminated string of the title or of ours, live for the call.
    unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        std::slice::from_raw_parts(text, len)
    }
}

/// [`units`] with the NUL; empty for no string.
pub(super) fn with_nul<'a>(text: *const u16) -> &'a [u16] {
    if text.is_null() {
        return &[];
    }
    // SAFETY: as [`units`], which counted up to the NUL.
    unsafe { std::slice::from_raw_parts(text, units(text).len() + 1) }
}

/// Whether one of the host `paths` that `call` would change lies in the game's
/// folder. Then the last-error value and `errno` say "access denied", the log
/// names the path, and the caller answers its failure value.
pub(super) fn refused(call: &'static str, paths: &[*const u16]) -> bool {
    let Some(root) = ROOT.get() else { return false };
    let Some(&path) = paths.iter().find(|&&path| !path.is_null() && lies_in_game(root, path)) else { return false };
    failed::deny();
    failed::win32(call, Asked::Change, || failed::shown(path));
    true
}

/// [`refused`] for a file or folder the call would make: one that is there
/// already changes nothing, and the title gets the host's own answer.
pub(super) fn refused_new(call: &'static str, path: *const u16) -> bool {
    // SAFETY: a NUL-terminated path, checked for null first.
    let missing = || unsafe { windows_sys::Win32::Storage::FileSystem::GetFileAttributesW(path) } == INVALID_FILE_ATTRIBUTES;
    !path.is_null() && missing() && refused(call, &[path])
}

fn lies_in_game(root: &[u16], path: *const u16) -> bool {
    let Some(full) = full(path) else { return true };
    in_game(root, drives().iter().map(|(_, drive)| &drive[..]), &full)
}

/// `path` inside `root`, and not inside a mounted folder that itself lies in
/// `root`.
pub(super) fn in_game<'a>(root: &[u16], drives: impl IntoIterator<Item = &'a [u16]>, path: &[u16]) -> bool {
    let (root, path) = (plain(root), plain(path));
    inside(&root, &path)
        && !drives.into_iter().map(plain).any(|drive| drive.len() > root.len() && inside(&root, &drive) && inside(&drive, &path))
}

/// The absolute path, without `.` and `..`; `None` when the host gives none.
fn full(path: *const u16) -> Option<Vec<u16>> {
    // SAFETY: a NUL-terminated path; the first call only asks for the size.
    let room = unsafe { GetFullPathNameW(path, 0, std::ptr::null_mut(), std::ptr::null_mut()) };
    let mut out = vec![0u16; room as usize];
    // SAFETY: `out` has the room passed.
    let len = unsafe { GetFullPathNameW(path, room, out.as_mut_ptr(), std::ptr::null_mut()) };
    if len == 0 || len >= room {
        return None;
    }
    out.truncate(len as usize);
    Some(out)
}

/// The path without the verbatim prefix.
fn plain(path: &[u16]) -> std::borrow::Cow<'_, [u16]> {
    let Some(rest) = path.strip_prefix(&VERBATIM[..]) else { return path.into() };
    let unc: Vec<u16> = r"UNC\".encode_utf16().collect();
    match rest.strip_prefix(&unc[..]) {
        Some(share) => [&[u16::from(b'\\'); 2], share].concat().into(),
        None => rest.into(),
    }
}

/// `path` is `folder` or below it, as the file system compares names.
fn inside(folder: &[u16], path: &[u16]) -> bool {
    let folder = folder.strip_suffix(&[u16::from(b'\\')]).unwrap_or(folder);
    let Some((head, tail)) = path.split_at_checked(folder.len()) else { return false };
    let Ok(len) = i32::try_from(folder.len()) else { return false };
    // SAFETY: two live slices of `len` code units.
    let same = unsafe { CompareStringOrdinal(folder.as_ptr(), len, head.as_ptr(), len, 1) } == CSTR_EQUAL;
    same && tail.first().is_none_or(|c| SEPARATORS.contains(c))
}

/// The thread's last-error value for a refused call.
pub(super) fn set_denied() {
    // SAFETY: trivially.
    unsafe { SetLastError(ERROR_ACCESS_DENIED) }
}
