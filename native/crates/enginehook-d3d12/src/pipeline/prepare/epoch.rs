//! The generation of the driver's own shader cache, kept beside the marks of
//! what is prepared in it ([`super::marks`]).
//!
//! The compiled code of every pipeline is in the driver's cache, kept per
//! AGS application name ([`crate::driver_cache`]). The generation is a part of that name, so another generation
//! is an empty driver cache and compiles every pipeline again (9 to 15
//! minutes). It changes in three cases only ([`Fresh`]): the adapter's driver is
//! another one, or nearly all the pipelines are, and so they compile
//! again anyway; or the user asked. Never because of a size, and not because
//! of a damaged file: a second copy lives outside the folder.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use enginehook_cache::{Sealed, read_sealed, write_sealed};

/// The epoch file in the pipelines' folder.
pub(in crate::pipeline) const FILE: &str = "library.epoch";
/// The sealed file's tag: this layout of its text.
const TAG: u64 = 1;

/// One read-modify-write of the file at a time.
static ONE: Mutex<()> = Mutex::new(());

/// Why a new generation is started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Fresh {
    /// The cache was last used under another driver.
    OtherDriver,
    /// `enginehook prewarm --fresh-driver-cache`.
    Asked,
    /// Nearly all that is asked for now is not in it, and nearly all that is in
    /// it is not asked for ([`super::precreate`]).
    Outlived,
}

/// The second copy: `<folder>.epoch`, beside the folder.
fn copy_of(dir: &Path) -> PathBuf {
    let mut name = dir.file_name().unwrap_or_default().to_owned();
    name.push(".epoch");
    dir.with_file_name(name)
}

/// The file's text. An earlier version kept two counts after the generation
/// and started everything afresh once the first was twice the second: at
/// zero, one run in turn with this version does not.
fn encode(generation: &str) -> String {
    format!("{generation} 0 0")
}

/// The generation of a text of this or the earlier version.
fn decode(text: &str) -> Option<String> {
    let mut parts = text.split(' ');
    let generation = parts.next().filter(|g| g.len() == 8 && g.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let counts = [parts.next()?, parts.next()?];
    (parts.next().is_none() && counts.iter().all(|n| n.parse::<u64>().is_ok())).then(|| generation.to_owned())
}

/// The text of one copy; a damaged one is named in the log and is none.
fn text(path: &Path) -> io::Result<Option<String>> {
    Ok(match read_sealed(path, TAG).map_err(|r| io::Error::other(r.name()))? {
        Sealed::Payload(bytes) => String::from_utf8(bytes).ok(),
        Sealed::Missing => None,
        Sealed::Stale | Sealed::Corrupt => {
            tracing::warn!(refusal = "library-epoch-damaged", "pipeline: a copy of the library epoch is damaged, dropped");
            None
        }
    })
}

/// The recorded generation: the folder's file, else the copy beside it.
pub(in crate::pipeline) fn read(dir: &Path) -> io::Result<Option<String>> {
    if let Some(generation) = text(&dir.join(FILE))?.as_deref().and_then(decode) {
        return Ok(Some(generation));
    }
    Ok(text(&copy_of(dir))?.as_deref().and_then(decode))
}

/// Makes both copies say `generation`; writes only what does not.
fn write(dir: &Path, generation: &str) -> io::Result<()> {
    let wanted = encode(generation);
    for path in [dir.join(FILE), copy_of(dir)] {
        if text(&path)?.as_ref() != Some(&wanted) {
            write_sealed(&path, TAG, wanted.as_bytes()).map_err(|r| io::Error::other(r.name()))?;
        }
    }
    Ok(())
}

/// A generation no earlier cache had: 8 hex digits of the moment.
fn fresh_generation(previous: Option<&str>) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let mut salt = 0u32;
    loop {
        let made = format!("{:032x}", xxhash_rust::xxh3::xxh3_128(format!("{now} {salt}").as_bytes()))[..8].to_owned();
        if Some(made.as_str()) != previous {
            return made;
        }
        salt += 1;
    }
}

/// Writes down the generation an earlier build used for `dir`, unless one is recorded. `false`: it could not be written.
pub(in crate::pipeline) fn seed(dir: &Path, generation: &str) -> bool {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    match read(dir) {
        Ok(Some(_)) => true,
        Ok(None) => write(dir, generation).is_ok(),
        Err(_) => false,
    }
}

/// The generation this process opens the device under. A folder with none
/// recorded gets a new one, and so does `fresh`. The marks are gone
/// before the new generation is written, so none ever stands over an empty
/// driver cache.
pub(in crate::pipeline) fn begin(dir: &Path, fresh: Option<Fresh>) -> io::Result<String> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let previous = read(dir)?;
    let generation = match (previous, fresh) {
        (Some(generation), None) => {
            tracing::info!(%generation, "pipeline: library epoch");
            generation
        }
        (previous, fresh) => {
            super::marks::remove_all(dir)?;
            let generation = fresh_generation(previous.as_deref());
            tracing::info!(%generation, reason = ?fresh, "pipeline: new driver cache generation, every listed pipeline compiles");
            generation
        }
    };
    write(dir, &generation)?;
    Ok(generation)
}

#[cfg(test)]
#[path = "tests/epoch.rs"]
mod tests;
