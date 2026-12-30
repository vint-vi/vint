use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_STAGING: AtomicU64 = AtomicU64::new(0);

/// Whether `path` already holds a file of `bytes`' length. The published
/// file name carries the content hash (and the prepare version), so a file
/// of that name and length is that content: no read-back of the image.
fn published(path: &Path, bytes: &[u8]) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64)
}

/// Publishes `bytes` at `path` unless a file of that name and length is
/// already there. `path`'s name must carry the content hash.
pub fn write_if_changed(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if published(path, bytes) {
        return Ok(());
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("image");
    let sequence = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
    let staging = path.with_file_name(format!(
        ".{name}.{}.{sequence}.tmp",
        std::process::id()
    ));
    // On disk before the name says so: a file of this name and length is
    // trusted for good ([`published`]), so one a power loss left empty or
    // zeroed must never get the name.
    settled(enginehook_contract::durable::replace(&staging, path, &[bytes]), path, bytes)
}

/// A failure counts for nothing where another publisher was first.
fn settled(done: std::io::Result<()>, destination: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if done.is_err() && published(destination, bytes) { Ok(()) } else { done }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_publishers_do_not_share_a_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.bin");
        let bytes = b"a prepared image".to_vec();
        let (first, second) = (path.clone(), path.clone());
        let (first_bytes, second_bytes) = (bytes.clone(), bytes.clone());
        let (one, two) = (
            std::thread::spawn(move || write_if_changed(&first, &first_bytes)),
            std::thread::spawn(move || write_if_changed(&second, &second_bytes)),
        );
        one.join().unwrap().unwrap();
        two.join().unwrap().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path() != path)
            .collect();
        assert!(leftovers.is_empty(), "staging files were removed: {leftovers:?}");
    }

    #[test]
    fn a_lost_race_counts_only_with_the_expected_file_there() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.bin");
        let lost = || Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(settled(lost(), &path, b"expected").is_err(), "no file");
        std::fs::write(&path, b"a different length").unwrap();
        assert!(settled(lost(), &path, b"expected").is_err(), "another file");
        assert_eq!(std::fs::read(&path).unwrap(), b"a different length");
        std::fs::write(&path, b"expected").unwrap();
        settled(lost(), &path, b"expected").unwrap();
    }

    #[test]
    fn a_failed_publication_removes_its_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing-parent").join("image.bin");
        assert!(write_if_changed(&path, b"bytes").is_err());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .collect();
        assert!(leftovers.is_empty(), "no staging file survives an error");
    }
}
