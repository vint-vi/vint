//! Seam `content/mod-data-files`: a plain data file that an enabled mod
//! carries is the one the title reads.
//!
//! The title layers its own sources: a mount prefix can hold several devices
//! and the last mounted is asked first whether it has a file. So nothing of
//! the title's readers changes. Its one `mount(prefix, device, flag)` has two
//! callers; both calls come here, the title's mount runs, and when the prefix
//! is one that mods carry files for, a folder device of the title's own class
//! is put last on it for each mod, in the player's order.
//!
//! "Has the file" of those devices is ours ([`has_file`]): it answers from the
//! list of the mod's files made before the title started, so a lookup asks the
//! disk nothing. The open, the reads and the close stay the title's, through
//! its local-disk device.
//!
//! With no plan ([`plan`]) nothing is installed.

mod install;
#[cfg(test)]
mod tests;

use std::alloc::{Layout, alloc_zeroed};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::ops::Range;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_telemetry::{count, timed};

pub use install::{audit, install};

/// Seam of the mods' data files.
pub const SEAM: &str = "content/mod-data-files";

// `mods/lookups`: every "has the file" asked of a device of ours, with its
// time. `mods/lookups-served`: those answered with a mod's file.
enginehook_telemetry::counters! {
    pub LOOKUPS = "mods/lookups";
    pub SERVED = "mods/lookups-served";
}

const BAD_PLAN: Refusal = Refusal::new("mod-data-plan");
const PLAN_TWICE: Refusal = Refusal::new("mod-data-plan-twice");
const NOT_INSTALLED: Refusal = Refusal::new("mod-data-hook-without-install");
const MOUNT_REFUSED: Refusal = Refusal::new("mod-data-mount-refused");
const OS_REFUSED: Refusal = Refusal::new("mod-data-os-refused");
const OTHER_CLASS: Refusal = Refusal::new("mod-data-folder-device-other-class");
const OTHER_FOLDER: Refusal = Refusal::new("mod-data-folder-not-kept");
const NOT_OURS: Refusal = Refusal::new("mod-data-lookup-of-another-device");

/// The longest prefix the title's mount takes.
pub const MAX_PREFIX: usize = 253;
/// The title's folder device makes each path in 256 bytes.
pub const MAX_PATH: usize = 255;
/// "Not mine": the answer of a device that does not have the file.
const NOT_FOUND: i32 = -1;
/// Files named one by one in the log as they are first served, for each mod
/// and mount; the rest is counted in the run's last lines.
const NAMED: u32 = 24;
/// Names listed in the run's last lines for each mod and mount.
const LISTED: usize = 24;
/// One line of lookups at most in this many milliseconds.
const WINDOW_MS: u64 = 10_000;

/// One file of a mod: its name under the mount, lower case with `/`, and the
/// file attributes the title is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub key: String,
    pub attributes: u32,
}

/// One mod's folder for one mount: `folder` is the path the title opens it
/// by (a drive of ours, forward slashes, no last slash).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub owner: String,
    pub folder: String,
    pub files: Vec<File>,
}

/// One mount prefix of the title (`common:/`) and the mods on it, first to
/// last in the player's order: the last is asked first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub prefix: String,
    pub folders: Vec<Folder>,
}

static PLAN: OnceLock<Vec<Mount>> = OnceLock::new();

/// Whether `key` is a name [`key_of`] can give.
fn plain_key(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with('/')
        && !key.ends_with('/')
        && !key.contains("//")
        && key.bytes().all(|b| b != 0 && b != b'\\' && !b.is_ascii_uppercase())
}

/// Checks a plan: every prefix, folder and name in the form the hooks expect.
pub fn check(mounts: &[Mount]) -> Result<(), Refusal> {
    for mount in mounts {
        let p = mount.prefix.as_bytes();
        let prefix_ok = p.len() >= 3 && p.len() <= MAX_PREFIX && p.ends_with(b":/") && p.iter().all(|b| b.is_ascii_graphic() && !b.is_ascii_uppercase() && *b != b'\\');
        if !prefix_ok || mount.folders.is_empty() {
            return Err(BAD_PLAN);
        }
        for folder in &mount.folders {
            let f = &folder.folder;
            let folder_ok = !f.is_empty() && !f.ends_with('/') && !f.contains("//") && f.contains(':') && f.bytes().all(|b| b != 0 && b != b'\\');
            if !folder_ok || folder.files.is_empty() {
                return Err(BAD_PLAN);
            }
            for file in &folder.files {
                if !plain_key(&file.key) || f.len() + 1 + file.key.len() > MAX_PATH || file.attributes == u32::MAX {
                    return Err(BAD_PLAN);
                }
            }
        }
    }
    Ok(())
}

/// The mods' data files of this start, given once before [`install`]. An
/// empty plan is no plan.
pub fn plan(mounts: Vec<Mount>) -> Result<(), Refusal> {
    check(&mounts)?;
    if mounts.is_empty() {
        return Ok(());
    }
    PLAN.set(mounts).map_err(|_| PLAN_TWICE)
}

fn folded(byte: u8) -> u8 {
    if byte == b'\\' { b'/' } else { byte.to_ascii_lowercase() }
}

/// Whether the title's `asked` prefix is `prefix` (lower case, `/`).
fn same_prefix(asked: &[u8], prefix: &[u8]) -> bool {
    asked.len() == prefix.len() && asked.iter().zip(prefix).all(|(a, p)| folded(*a) == *p)
}

/// The name under the mount of the title's `path`: without the prefix, lower
/// case, `/` only and never two in a row. `None` for a path that is not under
/// `prefix` or does not fit.
fn key_of<'b>(path: &[u8], prefix: &[u8], buffer: &'b mut [u8; MAX_PATH + 1]) -> Option<&'b [u8]> {
    let rest = path.get(prefix.len()..).filter(|rest| !rest.is_empty())?;
    if !same_prefix(&path[..prefix.len()], prefix) {
        return None;
    }
    let mut len = 0;
    for &byte in rest {
        let byte = folded(byte);
        if byte == b'/' && (len == 0 || buffer[len - 1] == b'/') {
            continue;
        }
        if len == MAX_PATH {
            return None;
        }
        buffer[len] = byte;
        len += 1;
    }
    Some(&buffer[..len])
}

struct Entry {
    attributes: u32,
    asked: AtomicU32,
}

/// One folder device of ours.
struct Device {
    mount: usize,
    owner: String,
    folder: CString,
    files: HashMap<Box<[u8]>, Entry>,
    /// The title's object, once made; 0 before.
    object: AtomicUsize,
    served: AtomicU32,
    missed: AtomicU64,
}

struct Placed {
    prefix: String,
    devices: Range<usize>,
    times: AtomicU32,
}

type MountFn = extern "system" fn(*const c_char, usize, u8) -> u32;
type Construct = extern "system" fn(*mut u8) -> *mut u8;
type Init = extern "system" fn(*mut u8, *const c_char, u8, usize) -> usize;
type MountAs = extern "system" fn(*mut u8, *const c_char) -> u32;
type Unmount = extern "system" fn(usize) -> i64;

/// The title's own functions and facts, from the verified rows.
#[derive(Clone, Copy)]
pub(super) struct Title {
    pub(super) mount: usize,
    pub(super) construct: usize,
    pub(super) init: usize,
    pub(super) mount_as: usize,
    pub(super) unmount: usize,
    /// The folder device's table of functions in the image.
    pub(super) vtable: usize,
    pub(super) local_device: usize,
    pub(super) object_size: usize,
}

struct Installed {
    title: Title,
    /// Two words in front, then the folder device's entries with "has the
    /// file" ours.
    vtable: Box<[usize]>,
    mounts: Vec<Placed>,
    devices: Vec<Device>,
    placing: Mutex<()>,
    since: Instant,
    lookups: AtomicU64,
    nanos: AtomicU64,
    window_lookups: AtomicU64,
    window_nanos: AtomicU64,
    window_from: AtomicU64,
}

static INSTALLED: OnceLock<Installed> = OnceLock::new();

/// The devices of a plan, mount by mount.
fn devices_of(mounts: &[Mount]) -> (Vec<Placed>, Vec<Device>) {
    let mut placed = Vec::with_capacity(mounts.len());
    let mut devices = Vec::new();
    for (index, mount) in mounts.iter().enumerate() {
        let first = devices.len();
        for folder in &mount.folders {
            devices.push(Device {
                mount: index,
                owner: folder.owner.clone(),
                // Checked by `check`: no NUL.
                folder: CString::new(folder.folder.as_str()).unwrap_or_default(),
                files: folder.files.iter().map(|f| (f.key.as_bytes().into(), Entry { attributes: f.attributes, asked: AtomicU32::new(0) })).collect(),
                object: AtomicUsize::new(0),
                served: AtomicU32::new(0),
                missed: AtomicU64::new(0),
            });
        }
        placed.push(Placed { prefix: mount.prefix.clone(), devices: first..devices.len(), times: AtomicU32::new(0) });
    }
    (placed, devices)
}

/// Sets the state both hooks read; `vtable` is the copy with our entry.
pub(super) fn set_installed(title: Title, vtable: Box<[usize]>, mounts: &[Mount]) -> Result<(), Refusal> {
    let (mounts, devices) = devices_of(mounts);
    let installed = Installed {
        title,
        vtable,
        mounts,
        devices,
        placing: Mutex::new(()),
        since: Instant::now(),
        lookups: AtomicU64::new(0),
        nanos: AtomicU64::new(0),
        window_lookups: AtomicU64::new(0),
        window_nanos: AtomicU64::new(0),
        window_from: AtomicU64::new(0),
    };
    INSTALLED.set(installed).map_err(|_| PLAN_TWICE)
}

impl Installed {
    fn ours(&self, device: usize) -> bool {
        device != 0 && self.devices.iter().any(|d| d.object.load(Relaxed) == device)
    }

    /// Makes the title's folder device for `index`: our memory, the title's
    /// constructor and `init`, then our table of functions and our index
    /// behind the object.
    ///
    /// # Safety
    /// The title is running (its devices exist) and the rows were verified.
    unsafe fn make(&self, index: usize) -> usize {
        let device = &self.devices[index];
        let size = self.title.object_size;
        let Ok(layout) = Layout::from_size_align(size + 8, 16) else { stop(SEAM, OS_REFUSED) };
        // SAFETY: a non-zero size.
        let block = unsafe { alloc_zeroed(layout) };
        if block.is_null() {
            stop(SEAM, OS_REFUSED);
        }
        // SAFETY: the title's functions of the verified image, with the
        // signatures read in it; `block` holds an object of the class.
        unsafe {
            std::mem::transmute::<usize, Construct>(self.title.construct)(block);
            if block.cast::<usize>().read() != self.title.vtable {
                stop(SEAM, OTHER_CLASS);
            }
            std::mem::transmute::<usize, Init>(self.title.init)(block, device.folder.as_ptr(), 1, self.title.local_device);
            let kept = CStr::from_ptr(block.add(16).cast());
            if kept != device.folder.as_c_str() {
                tracing::error!(asked = ?device.folder, kept = ?kept, "mods: the title changed the folder of a mod's device");
                stop(SEAM, OTHER_FOLDER);
            }
            block.cast::<usize>().write(self.vtable.as_ptr().add(2) as usize);
            block.add(size).cast::<usize>().write(index);
        }
        block as usize
    }

    /// Puts the devices of mount `at` last on the title's `prefix`.
    ///
    /// # Safety
    /// Called from the title's thread right after its own mount of `prefix`
    /// succeeded; `prefix` is the title's string for that call.
    unsafe fn place(&self, at: usize, prefix: *const c_char) {
        let _one = self.placing.lock().unwrap_or_else(PoisonError::into_inner);
        let mount = &self.mounts[at];
        for index in mount.devices.clone() {
            let device = &self.devices[index];
            let mut object = device.object.load(Relaxed);
            if object == 0 {
                // SAFETY: by this function's contract.
                object = unsafe { self.make(index) };
                // Before "mount as": its call of the title's mount comes
                // through `mounted`, which must know the device.
                device.object.store(object, Relaxed);
            } else {
                // SAFETY: the title's function; a device that is in no list
                // is left as it is.
                unsafe { std::mem::transmute::<usize, Unmount>(self.title.unmount)(object) };
            }
            // SAFETY: the title's "mount as" on a device of its class.
            let answer = unsafe { std::mem::transmute::<usize, MountAs>(self.title.mount_as)(object as *mut u8, prefix) };
            if answer as u8 == 0 {
                tracing::error!(prefix = %mount.prefix, owner = %device.owner, "mods: the title refused the mount of a mod's folder");
                stop(SEAM, MOUNT_REFUSED);
            }
        }
        if mount.times.fetch_add(1, Relaxed) == 0 {
            let files: usize = mount.devices.clone().map(|i| self.devices[i].files.len()).sum();
            tracing::info!(prefix = %mount.prefix, mods = mount.devices.len(), files, "mods: mounted");
        }
    }

    /// One line of lookups for each window in which there were some.
    fn window(&self, nanos: u64) {
        self.lookups.fetch_add(1, Relaxed);
        self.nanos.fetch_add(nanos, Relaxed);
        self.window_lookups.fetch_add(1, Relaxed);
        self.window_nanos.fetch_add(nanos, Relaxed);
        let now = self.since.elapsed().as_millis() as u64;
        let from = self.window_from.load(Relaxed);
        if now - from.min(now) < WINDOW_MS || self.window_from.compare_exchange(from, now, Relaxed, Relaxed).is_err() {
            return;
        }
        let lookups = self.window_lookups.swap(0, Relaxed);
        let micros = self.window_nanos.swap(0, Relaxed) / 1000;
        tracing::info!(lookups, micros, seconds = (now - from) / 1000, at_second = now / 1000, "mods: lookups");
    }
}

/// In place of both calls of the title's mount.
pub(super) extern "system" fn mounted(prefix: *const c_char, device: usize, flag: u8) -> u32 {
    let Some(installed) = INSTALLED.get() else { stop(SEAM, NOT_INSTALLED) };
    // SAFETY: the title's mount of the verified image, with its own arguments.
    let answer = unsafe { std::mem::transmute::<usize, MountFn>(installed.title.mount)(prefix, device, flag) };
    if answer as u8 == 0 || prefix.is_null() || installed.ours(device) {
        return answer;
    }
    // SAFETY: the title's C string, live for this call.
    let asked = unsafe { CStr::from_ptr(prefix) }.to_bytes();
    if let Some(at) = installed.mounts.iter().position(|m| same_prefix(asked, m.prefix.as_bytes())) {
        // SAFETY: the title's mount of this prefix just succeeded.
        unsafe { installed.place(at, prefix) };
    }
    answer
}

/// "Has the file" of a device of ours: the attributes of the mod's file, or
/// "not mine". Asks the disk nothing.
pub(super) extern "system" fn has_file(device: *const u8, path: *const c_char) -> i32 {
    let Some(installed) = INSTALLED.get() else { stop(SEAM, NOT_INSTALLED) };
    timed!(LOOKUPS);
    let start = Instant::now();
    // SAFETY: only devices `make` made carry this table of functions; our
    // index is behind the title's object.
    let index = unsafe { device.add(installed.title.object_size).cast::<usize>().read() };
    let Some(ours) = installed.devices.get(index).filter(|d| d.object.load(Relaxed) == device as usize) else { stop(SEAM, NOT_OURS) };
    let mut buffer = [0u8; MAX_PATH + 1];
    let found = if path.is_null() {
        None
    } else {
        // SAFETY: the title's C string, live for this call.
        let path = unsafe { CStr::from_ptr(path) }.to_bytes();
        key_of(path, installed.mounts[ours.mount].prefix.as_bytes(), &mut buffer).and_then(|key| ours.files.get_key_value(key))
    };
    let answer = match found {
        Some((key, entry)) => {
            count!(SERVED);
            if entry.asked.fetch_add(1, Relaxed) == 0 && ours.served.fetch_add(1, Relaxed) < NAMED {
                tracing::info!(owner = %ours.owner, file = %format_args!("{}{}", installed.mounts[ours.mount].prefix, String::from_utf8_lossy(key)), "mods: served");
            }
            entry.attributes as i32
        }
        None => {
            ours.missed.fetch_add(1, Relaxed);
            NOT_FOUND
        }
    };
    installed.window(start.elapsed().as_nanos() as u64);
    answer
}

/// The first `LISTED` names of `names`, sorted, and how many more there are.
fn listed(mut names: Vec<String>) -> String {
    names.sort();
    let more = names.len().saturating_sub(LISTED);
    names.truncate(LISTED);
    let mut text = names.join(" ");
    if more > 0 {
        text.push_str(&format!(" (+{more} more)"));
    }
    text
}

/// The run's last lines: for each mod and mount, which files the title asked
/// for and which it never did, and all lookups with their time. Called at the
/// title's end; nothing without mods.
pub fn log_run() {
    let Some(installed) = INSTALLED.get() else { return };
    for mount in &installed.mounts {
        if mount.times.load(Relaxed) == 0 {
            tracing::warn!(prefix = %mount.prefix, "mods: the title never mounted this name, the files under it were not used");
        }
        for device in &installed.devices[mount.devices.clone()] {
            let name = |key: &[u8]| String::from_utf8_lossy(key).into_owned();
            let (asked, never): (Vec<_>, Vec<_>) = device.files.iter().partition(|(_, e)| e.asked.load(Relaxed) != 0);
            let times: u64 = asked.iter().map(|(_, e)| u64::from(e.asked.load(Relaxed))).sum();
            tracing::info!(
                owner = %device.owner,
                prefix = %mount.prefix,
                files = device.files.len(),
                asked = asked.len(),
                never_asked = never.len(),
                served_lookups = times,
                other_lookups = device.missed.load(Relaxed),
                "mods: run"
            );
            if !asked.is_empty() {
                tracing::info!(owner = %device.owner, prefix = %mount.prefix, files = %listed(asked.iter().map(|(k, _)| name(k)).collect()), "mods: asked for");
            }
            if !never.is_empty() {
                tracing::warn!(owner = %device.owner, prefix = %mount.prefix, files = %listed(never.iter().map(|(k, _)| name(k)).collect()), "mods: never asked for");
            }
        }
    }
    let lookups = installed.lookups.load(Relaxed);
    let micros = installed.nanos.load(Relaxed) / 1000;
    tracing::info!(lookups, micros, seconds = installed.since.elapsed().as_secs(), "mods: lookups in the whole run");
}
