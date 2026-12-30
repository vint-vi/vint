//! The one way this program writes a state file: a file it or the player counts
//! on at the next start (settings, saves of choices, stamps, marks, indexes).
//!
//! The text goes to a temporary file beside it, that is flushed to the disk and
//! then renamed over the old one. A crash or a power loss leaves the old file or
//! the new one, never half of one, nor a renamed file whose bytes never landed.
//! `tools/check_legacy.py` refuses a plain write or rename elsewhere; logs,
//! dumps and tables for us are no state and are listed there.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use crate::progress::DiskWork;

/// Writes `parts` in order to `tmp`, flushes it, and renames it to `path`. A
/// failure leaves `path` as it was and no `tmp`.
pub fn replace(tmp: &Path, path: &Path, parts: &[&[u8]]) -> io::Result<()> {
    let _disk = DiskWork::enter();
    let written = (|| {
        let mut file = File::create(tmp)?;
        for part in parts {
            file.write_all(part)?;
        }
        file.sync_all()
    })();
    written.and_then(|()| std::fs::rename(tmp, path)).inspect_err(|_| drop(std::fs::remove_file(tmp)))
}

/// [`replace`], back only once the rename is on the disk too: for a caller
/// that then overwrites or cuts what only the old file named. A flush of the
/// renamed file writes the file system's own records of it out as well.
pub fn replace_landed(tmp: &Path, path: &Path, parts: &[&[u8]]) -> io::Result<()> {
    replace(tmp, path, parts)?;
    let _disk = DiskWork::enter();
    OpenOptions::new().write(true).open(path)?.sync_all()
}

/// [`replace`] through a temporary file of this process's own: the launcher and
/// the game may write the same file at once. The folder has to be there.
pub fn save(path: &Path, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    let mut name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    replace(&path.with_file_name(name), path, &[bytes.as_ref()])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test's own, taken away at its end.
    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("enginehook-durable-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        fn names(&self) -> Vec<String> {
            std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_file_is_replaced_whole_and_nothing_stays_beside_it() {
        let dir = Folder::new("whole");
        let path = dir.0.join("settings.ini");
        save(&path, "a longer first text").unwrap();
        save(&path, "second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        replace(&dir.0.join("x.tmp"), &path, &[b"in ", b"parts"]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"in parts");
        assert_eq!(dir.names(), ["settings.ini"]);
    }

    #[test]
    fn a_failure_leaves_the_old_file_and_no_temporary_one() {
        let dir = Folder::new("failure");
        // A folder has the name: the rename fails after the write.
        let taken = dir.0.join("taken");
        std::fs::create_dir(&taken).unwrap();
        std::fs::write(taken.join("inside"), "kept").unwrap();
        assert!(save(&taken, "new").is_err());
        assert_eq!(std::fs::read(taken.join("inside")).unwrap(), b"kept");
        assert!(save(&dir.0.join("missing").join("file"), "new").is_err());
        assert_eq!(dir.names(), ["taken"]);
    }
}
