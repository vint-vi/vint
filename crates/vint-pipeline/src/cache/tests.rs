use std::fs;
use std::path::PathBuf;
use std::sync::Barrier;
use std::sync::atomic::AtomicU64;

use super::{Cache, CacheKey, Converter};

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("vint-pipeline-{name}-{}", std::process::id()));
        vint_core::ensure_outside_repo(&root).unwrap();
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Convert<F>(F);

impl<F: Fn() -> Vec<u8> + Send + Sync> Converter for Convert<F> {
    fn id(&self) -> &'static str {
        "test"
    }

    fn version(&self) -> u32 {
        0x01020304
    }

    fn convert(&self, _: &[u8]) -> anyhow::Result<Vec<u8>> {
        Ok((self.0)())
    }
}

#[test]
fn key_layout_and_raw_outputs_survive_a_reopen() {
    let dir = TestDir::new("raw");
    let cache = Cache::open(&dir.0).unwrap();
    let converter = Convert(|| vec![0, 255, 1]);
    let key = CacheKey::new(&converter, b"input");
    let hex = blake3::hash(b"test\0\x04\x03\x02\x01input").to_hex();
    assert_eq!(key.to_hex(), hex.as_str());
    let path = cache.get_or_convert(&converter, b"input").unwrap();
    assert_eq!(path, dir.0.join(&hex[..2]).join(&hex[2..]));
    assert_eq!(fs::read(&path).unwrap(), [0, 255, 1]);
    let empty = cache.get_or_convert(&Convert(Vec::new), b"").unwrap();

    let reopened = Cache::open(&dir.0).unwrap();
    let hit = Convert(|| panic!("hits must skip conversion"));
    assert_eq!(reopened.get_or_convert(&hit, b"input").unwrap(), path);
    assert_eq!(reopened.get_or_convert(&hit, b"").unwrap(), empty);
    assert!(fs::read(empty).unwrap().is_empty());
}

#[test]
fn marked_shard_is_never_written() {
    let dir = TestDir::new("marked");
    let cache = Cache::open(&dir.0).unwrap();
    let converter = Convert(Vec::new);
    let path = cache.path_for(&CacheKey::new(&converter, b""));
    let shard = path.parent().unwrap();
    fs::create_dir(shard).unwrap();
    fs::write(shard.join(vint_core::policy::ROOT_MARKER), b"").unwrap();
    assert!(cache.get_or_convert(&converter, b"").is_err());
    assert!(!path.exists());
    assert_eq!(fs::read_dir(shard).unwrap().count(), 1);
}

#[test]
fn failed_publication_preserves_the_destination_and_cleans_up() {
    let dir = TestDir::new("blocked");
    let cache = Cache::open(&dir.0).unwrap();
    let path = cache.path_for(&CacheKey::new(&Convert(Vec::new), b""));
    let converter = Convert(|| {
        fs::create_dir_all(&path).unwrap();
        Vec::new()
    });
    assert!(cache.get_or_convert(&converter, b"").is_err());
    assert!(path.is_dir());
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    let blocked = Convert(|| panic!("a directory cannot be a cache entry"));
    assert!(cache.get_or_convert(&blocked, b"").is_err());
}

#[test]
fn stale_temporary_files_are_skipped_and_left_alone() {
    let dir = TestDir::new("stale");
    let stale = dir.0.join(format!(".tmp-{}-0", std::process::id()));
    fs::write(&stale, b"old").unwrap();
    let (path, _file) = super::create_temp(&dir.0, &AtomicU64::new(0)).unwrap();
    assert_ne!(path, stale);
    assert_eq!(fs::read(stale).unwrap(), b"old");
}

#[test]
fn concurrent_misses_publish_one_complete_entry() {
    let dir = TestDir::new("concurrent");
    let cache = Cache::open(&dir.0).unwrap();
    let writers = Barrier::new(4);
    let output = vec![42; 32_769];
    let converter = Convert(|| {
        writers.wait();
        output.clone()
    });
    let path = cache.path_for(&CacheKey::new(&converter, b"shared"));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                assert_eq!(cache.get_or_convert(&converter, b"shared").unwrap(), path);
                assert_eq!(fs::read(&path).unwrap(), output);
            });
        }
    });
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn a_truncated_entry_appearing_during_conversion_is_replaced() {
    let dir = TestDir::new("truncated");
    let cache = Cache::open(&dir.0).unwrap();
    let path = cache.path_for(&CacheKey::new(&Convert(Vec::new), b""));
    let shard = path.parent().unwrap();
    let converter = Convert(|| {
        fs::create_dir_all(shard).unwrap();
        fs::write(&path, b"ab").unwrap();
        b"abc".to_vec()
    });
    assert_eq!(cache.get_or_convert(&converter, b"").unwrap(), path);
    assert_eq!(fs::read(&path).unwrap(), b"abc");
    assert_eq!(fs::read_dir(shard).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn a_locked_race_winner_must_match_the_entire_output() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::Mutex;

    let dir = TestDir::new("winner");
    let cache = Cache::open(&dir.0).unwrap();
    for &winner in &[&b"abc"[..], b"ab", b"abcd", b"xyz", b""] {
        let path = cache.path_for(&CacheKey::new(&Convert(Vec::new), winner));
        let shard = path.parent().unwrap();
        let reader = Mutex::new(None);
        let converter = Convert(|| {
            // Publish between lookup and rename, then deny replacement while reading.
            fs::create_dir_all(shard).unwrap();
            fs::write(&path, winner).unwrap();
            let file = fs::File::options()
                .read(true)
                .share_mode(1) // FILE_SHARE_READ
                .open(&path)
                .unwrap();
            *reader.lock().unwrap() = Some(file);
            b"abc".to_vec()
        });
        let result = cache.get_or_convert(&converter, winner);
        assert_eq!(result.is_ok(), winner == b"abc", "{result:?}");
        assert_eq!(fs::read(&path).unwrap(), winner);
        assert_eq!(fs::read_dir(shard).unwrap().count(), 1);
    }
}
