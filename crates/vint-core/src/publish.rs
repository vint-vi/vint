//! Whole files put in place at once, for caches several processes share.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Result;

/// Writes `bytes` to a file of its own beside `path`, then renames it to
/// `path`, so a reader or another writer never meets half a file. Creates the
/// folder, after checking that it is outside the source tree.
pub fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("no folder in {}", path.display()))?;
    crate::ensure_outside_repo(dir)?;
    fs::create_dir_all(dir)?;
    let (tmp, mut file) = create_temp(dir, &COUNTER)?;
    let written = file.write_all(bytes);
    drop(file);
    let complete = written.is_ok();
    if let Err(error) = written.and_then(|()| fs::rename(&tmp, path)) {
        let cleanup = fs::remove_file(&tmp);
        // On Windows a reader may already hold another writer's result open
        // without sharing delete access. Only accept a complete, identical file.
        if !complete || !holds(path, bytes).unwrap_or(false) {
            return Err(error.into());
        }
        cleanup?;
    }
    Ok(())
}

fn create_temp(dir: &Path, counter: &AtomicU64) -> io::Result<(PathBuf, File)> {
    // A previous process with the same PID may have died before the rename.
    // Leave other writers' files alone, and bound retries on a broken filesystem.
    let mut retries = 32;
    loop {
        let n = counter.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".tmp-{}-{n}", std::process::id()));
        match File::options().write(true).create_new(true).open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists && retries > 0 => retries -= 1,
            Err(error) => return Err(error),
        }
    }
}

/// Whether `path` is a regular file of exactly `bytes`, read a piece at a time.
pub fn holds(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() != bytes.len() as u64 {
        return Ok(false);
    }
    let mut file = File::open(path)?;
    let mut buf = vec![0; bytes.len().clamp(1, 1 << 16)];
    for chunk in bytes.chunks(buf.len()) {
        let part = &mut buf[..chunk.len()];
        file.read_exact(part)?;
        if part != chunk {
            return Ok(false);
        }
    }
    Ok(file.read(&mut buf)? == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_temporary_files_are_skipped_and_left_alone() {
        let dir = std::env::temp_dir().join(format!("vint-core-publish-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let stale = dir.join(format!(".tmp-{}-0", std::process::id()));
        fs::write(&stale, b"old").unwrap();
        let (path, file) = create_temp(&dir, &AtomicU64::new(0)).unwrap();
        assert_ne!(path, stale);
        assert_eq!(fs::read(stale).unwrap(), b"old");
        drop(file);
        fs::remove_dir_all(dir).unwrap();
    }
}
