use super::*;
use std::sync::atomic::{AtomicPtr, Ordering};

type Drives = Vec<(u16, Vec<u16>)>;

/// The mounted drives, read on every title path translation and written a few
/// times at boot. Readers load one pointer and never lock. A writer (serialised
/// by `WRITER`) publishes a fresh copy and leaks the old one: a handful of tiny
/// vectors for the whole run, which keeps every reader's `&'static` valid.
static CURRENT: AtomicPtr<Drives> = AtomicPtr::new(std::ptr::null_mut());
static WRITER: Mutex<()> = Mutex::new(());

pub(super) fn drives() -> &'static [(u16, Vec<u16>)] {
    let p = CURRENT.load(Ordering::Acquire);
    if p.is_null() {
        &[]
    } else {
        unsafe { &*p }
    }
}

/// Edits a copy of the drive list and publishes it when `edit` says it changed.
fn update<R>(edit: impl FnOnce(&mut Drives) -> (R, bool)) -> R {
    let _writer = WRITER.lock().unwrap_or_else(|e| {
        tracing::warn!("files: the drive-list lock was poisoned by a panicking thread; continuing");
        e.into_inner()
    });
    let mut next = drives().to_vec();
    let (result, changed) = edit(&mut next);
    if changed {
        CURRENT.store(Box::into_raw(Box::new(next)), Ordering::Release);
    }
    result
}

/// Maps a host folder to a free virtual drive letter (D..Z, highest first) the
/// title can use as `X:\...`; the same folder always gets the same letter.
pub fn mount(root: &Path) -> Option<char> {
    update(|drives| {
        let before = drives.len();
        let letter = mount_in(drives, root, || unsafe { GetLogicalDrives() });
        (letter, drives.len() != before)
    })
}

/// The mount decision on a plain list, so tests can drive it without the
/// process-wide state. `host_drives` is the host's drive bitmask; letters it uses
/// are skipped so a virtual drive never hides a real one.
pub(super) fn mount_in(
    drives: &mut Vec<(u16, Vec<u16>)>,
    root: &Path,
    host_drives: impl FnOnce() -> u32,
) -> Option<char> {
    let wide = root_wide(root);
    if let Some(&(letter, _)) = drives.iter().find(|(_, r)| *r == wide) {
        return char::from_u32(letter.into());
    }
    let host = host_drives();
    if host == 0 {
        tracing::warn!(root = %root.display(), "GetLogicalDrives failed");
        return None;
    }
    let letter = (b'D'..=b'Z').rev().find(|&l| {
        host >> (l - b'A') & 1 == 0 && !drives.iter().any(|(m, _)| *m == u16::from(l))
    })?;
    tracing::info!(drive = %char::from(letter), root = %root.display(), "virtual drive");
    drives.push((letter.into(), wide));
    Some(letter.into())
}

/// Pins `root` to a fixed letter the title expects, even over a host drive.
pub fn mount_at(letter: char, root: &Path) {
    let letter = letter.to_ascii_uppercase();
    let Some(index) = u32::from(letter)
        .checked_sub(u32::from('A'))
        .filter(|i| *i < 26)
    else {
        tracing::warn!(%letter, root = %root.display(), "mount_at: not a drive letter A-Z, ignored");
        return;
    };
    let hides_host_drive = unsafe { GetLogicalDrives() } >> index & 1 != 0;
    tracing::info!(drive = %letter, root = %root.display(), hides_host_drive, "virtual drive");
    update(|drives| {
        drives.retain(|(l, _)| u32::from(*l) != u32::from(letter));
        drives.push((letter as u16, root_wide(root)));
        ((), true)
    });
}
