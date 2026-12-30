//! Whether the driver still has the cache a finished preparation filled, asked at
//! a start before any device is made.
//!
//! D3D12 does not say it: `D3D12_FEATURE_SHADER_CACHE` tells what a driver can do,
//! and the driver's own cache answers no question about what it holds. The time a
//! create takes needs a device and a limit that is a guess.
//!
//! The AMD driver keeps the code in files named by our application's name
//! ([`super::super::driver_files`]), made as a process opens its device and from then on
//! written on in place. So they are older than the mark of any preparation that
//! ended with them, and two signs are sure ([`judge`]):
//! - they are all younger than the mark: they were made anew after it;
//! - none is there, and an earlier start of this Windows user saw some ([`FILE`]).
//!
//! Anything else is not known, and then nothing is prepared: one line in the log
//! says so. The files are looked at, never opened, written or deleted. Another
//! flavour has no name to look for: not known, too.

use std::io;
use std::path::Path;
use std::time::SystemTime;

use enginehook_cache::{Sealed, read_sealed, write_sealed};

/// Which Windows users' driver files were seen, by generation: in the
/// pipelines' folder, which all users of the PC share, as the driver's is not.
const FILE: &str = "driver-files.seen";
const TAG: u64 = 1;

/// What the files say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Held {
    /// Files from before the mark are there.
    There,
    /// The driver no longer has what the preparation had it compile.
    Gone(&'static str),
    /// Nothing says it surely.
    Unknown(&'static str),
}

/// The driver's files of one application name.
pub(in crate::pipeline) struct Files {
    /// When each was made.
    made: io::Result<Vec<SystemTime>>,
    /// The user and the generation, as a line of [`FILE`].
    line: String,
}

impl Files {
    /// Those in the folder `dir` whose name begins with `key`, for `generation`.
    #[cfg_attr(not(feature = "amd"), allow(dead_code))]
    fn of(dir: &Path, key: &str, generation: &str) -> Self {
        let user = xxhash_rust::xxh3::xxh3_64(dir.to_string_lossy().to_lowercase().as_bytes());
        Self { made: made(dir, key), line: format!("{generation} {user:016x}") }
    }

    /// The driver's for the application name of this process; `None`: this
    /// flavour or this PC has none.
    #[cfg(feature = "amd")]
    pub(in crate::pipeline) fn now() -> Option<Self> {
        use crate::driver_cache::{dxc_cache, game_name, name_hash};
        let generation = super::super::driver_cache_generation()?;
        Some(Self::of(&dxc_cache()?, &format!("{:08x}", name_hash(&game_name(generation))), generation))
    }

    #[cfg(not(feature = "amd"))]
    pub(in crate::pipeline) fn now() -> Option<Self> {
        None
    }

    fn seen(&self, folder: &Path) -> bool {
        lines(folder).contains(&self.line)
    }

    /// Writes down in `folder` that these files are there, or that they no longer
    /// are. A failure is logged: a later reset is then seen one start later.
    pub(in crate::pipeline) fn note(&self, folder: &Path) {
        let Ok(made) = &self.made else { return };
        let had = lines(folder);
        let of = |line: &str| line.split(' ').next().map(str::to_owned);
        // Those of an earlier generation say nothing any more.
        let mut now: Vec<String> = had.iter().filter(|line| **line != self.line && of(line) == of(&self.line)).cloned().collect();
        if !made.is_empty() {
            now.push(self.line.clone());
        }
        now.sort();
        if now != had
            && let Err(refusal) = write_sealed(&folder.join(FILE), TAG, now.join("\n").as_bytes())
        {
            tracing::warn!(refusal = refusal.name(), "pipeline: that the driver's cache files are there is not written down");
        }
    }

    /// Whether the driver has what a preparation that ended at `marked` left.
    pub(in crate::pipeline) fn held(&self, folder: &Path, marked: SystemTime) -> Held {
        match &self.made {
            Ok(made) => judge(made, marked, SystemTime::now(), self.seen(folder)),
            Err(error) => {
                tracing::info!(%error, "pipeline: the driver's cache files not looked at");
                Held::Unknown("the driver's cache folder cannot be read")
            }
        }
    }
}

fn lines(folder: &Path) -> Vec<String> {
    match read_sealed(&folder.join(FILE), TAG) {
        Ok(Sealed::Payload(bytes)) => String::from_utf8_lossy(&bytes).lines().map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// When each file of `dir` whose first part is `key` was made; none without the
/// folder.
fn made(dir: &Path, key: &str) -> io::Result<Vec<SystemTime>> {
    let listing = match std::fs::read_dir(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        listing => listing?,
    };
    let mut found = Vec::new();
    for entry in listing {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().split('.').next().is_some_and(|first| first.eq_ignore_ascii_case(key)) {
            found.push(entry.metadata()?.created()?);
        }
    }
    Ok(found)
}

/// What files `made` then say of a preparation that ended at `marked`. `seen`:
/// an earlier start of this user saw files of this name.
fn judge(made: &[SystemTime], marked: SystemTime, now: SystemTime, seen: bool) -> Held {
    match made.iter().min() {
        None if seen => Held::Gone("its files are gone"),
        None => Held::Unknown("it has no files of ours, and none were ever seen"),
        Some(first) if *first > now || marked > now => Held::Unknown("the clock was set back"),
        Some(first) if *first > marked => Held::Gone("its files were made anew after the preparation"),
        Some(_) => Held::There,
    }
}

#[cfg(test)]
#[path = "tests/driver_held.rs"]
mod tests;
