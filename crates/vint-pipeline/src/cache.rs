use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::Converter;

#[cfg(test)]
mod tests;

/// Identifies one conversion result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey(blake3::Hash);

impl CacheKey {
    pub fn new(converter: &dyn Converter, input: &[u8]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(converter.id().as_bytes());
        h.update(&[0]);
        h.update(&converter.version().to_le_bytes());
        h.update(input);
        CacheKey(h.finalize())
    }

    pub fn to_hex(&self) -> String {
        self.0.to_hex().to_string()
    }
}

/// Content-addressed store under the user's cache directory.
#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    /// Opens (creating) a cache at `root`. Refuses locations inside the repo.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        vint_core::ensure_outside_repo(&root)?;
        fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
        Ok(Cache { root })
    }

    pub fn path_for(&self, key: &CacheKey) -> PathBuf {
        let hex = key.0.to_hex();
        let mut path = PathBuf::with_capacity(self.root.as_os_str().len() + hex.len() + 2);
        path.push(&self.root);
        path.push(&hex[..2]);
        path.push(&hex[2..]);
        path
    }

    /// Returns the cached output for `input`, converting it first if needed.
    ///
    /// Entries contain the converter's exact bytes, which may be empty. Readers
    /// that detect a malformed entry can remove it and retry the lookup.
    pub fn get_or_convert(&self, converter: &dyn Converter, input: &[u8]) -> Result<PathBuf> {
        let looking = vint_tracy::zone!("cache: look up");
        let key = CacheKey::new(converter, input);
        let path = self.path_for(&key);
        let metadata = path.metadata();
        drop(looking);
        match metadata {
            Ok(meta) => {
                anyhow::ensure!(meta.is_file(), "not a cache file: {}", path.display());
                tracing::trace!(converter = converter.id(), key = %key.0, "cache: hit");
                return Ok(path);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("checking {}", path.display()));
            }
        }
        let output = converter
            .convert(input)
            .with_context(|| format!("converter {} v{}", converter.id(), converter.version()))?;
        let _zone = vint_tracy::zone!("cache: write");
        // This checks the shard too: it can be a junction into a checkout even
        // when the cache root is safe.
        vint_core::publish::publish(&path, &output)
            .with_context(|| format!("caching {}", path.display()))?;
        Ok(path)
    }
}
