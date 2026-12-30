use xxhash_rust::xxh3::xxh3_64;

use super::*;


pub(super) struct Provider {
    pub(super) root: PathBuf,
}
pub(super) struct Container {
    pub(super) name: String,
    pub(super) dir: PathBuf,
}
#[derive(Clone)]
pub(super) struct Update {
    pub(super) name: String,
    pub(super) dir: PathBuf,
    pub(super) display: Option<String>,
    pub(super) changes: Vec<(String, Option<Vec<u8>>)>,
}

pub(super) fn get<'a, T>(handle: *const T) -> Option<&'a T> {
    unsafe { handle.as_ref() }
}
pub(super) fn give<T>(value: T) -> *mut T {
    Box::into_raw(Box::new(value))
}
pub(super) fn take<T>(handle: *mut T) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle) });
    }
}

impl Provider {
    pub(super) fn open(saves: &Path, config: Option<&str>) -> Result<Provider, HRESULT> {
        let config = config.filter(|c| !c.is_empty()).unwrap_or("default");
        let root = saves
            .join(format!("{:016X}", xuser::XUID))
            .join(file_name(config));
        std::fs::create_dir_all(&root).map_err(|_| NO_ACCESS)?;
        let _saves = saves_lock();
        containers(&root);
        photos_changed(&root);
        Ok(Provider { root })
    }

    pub(super) fn remaining(&self) -> u64 {
        worker::settle(&self.root);
        let _saves = saves_lock();
        remaining(&self.root)
    }

    pub(super) fn container(&self, name: &str) -> Container {
        Container {
            name: name.to_owned(),
            dir: container_dir(&self.root, name),
        }
    }
}

pub(super) fn remaining(root: &Path) -> u64 {
    QUOTA
        .saturating_sub(used_bytes(root))
        .min(storage::disk_free(root))
}

pub(super) fn no_room(written: u64, replaced: u64, used: u64, free: u64) -> Option<HRESULT> {
    if written > QUOTA.saturating_sub(used) + replaced {
        Some(QUOTA_EXCEEDED)
    } else if written > free {
        Some(OUT_OF_LOCAL_STORAGE)
    } else {
        None
    }
}

pub(super) fn io_error(dir: &Path, e: &std::io::Error) -> HRESULT {
    tracing::warn!(dir = %dir.display(), %e, "game save");
    if e.kind() == std::io::ErrorKind::StorageFull {
        OUT_OF_LOCAL_STORAGE
    } else {
        NO_ACCESS
    }
}

impl Update {
    /// Blocking submit: ordered after any pending async submit of the container.
    pub(super) fn submit(&self) -> HRESULT {
        worker::settle(&self.dir);
        self.commit()
    }

    /// The commit itself; runs on the save worker for async submits.
    pub(super) fn commit(&self) -> HRESULT {
        let _saves = saves_lock();
        let current = match to_replace(&self.dir) {
            Ok(v) => v,
            Err(e) => return io_error(&self.dir, &e),
        };
        if current.as_ref().is_some_and(|v| v.name != self.name) {
            return NO_ACCESS;
        }
        let mut blobs: Vec<(&str, Source<'_>)> = current
            .iter()
            .flat_map(|v| {
                let kept = v.blobs.iter().enumerate();
                kept.map(|(i, n)| (n.as_str(), Source::Kept(v.blob(i), v.hashes[i])))
            })
            .collect();
        for (name, data) in &self.changes {
            blobs.retain(|(n, _)| n != name);
            if let Some(data) = data {
                blobs.push((name, Source::Data(data)));
            }
        }
        blobs.sort_by(|a, b| a.0.cmp(b.0));
        let written: usize = blobs
            .iter()
            .map(|(_, s)| match s {
                Source::Data(d) => d.len(),
                Source::Kept(..) => 0,
            })
            .sum();
        if written > MAX_UPDATE {
            return UPDATE_TOO_BIG;
        }
        let replaced: u64 = current.as_ref().map_or(0, |v| {
            let sizes = v.sizes();
            let changed = sizes.iter().filter(|(n, _)| self.changes.iter().any(|(c, _)| c == n));
            changed.map(|(_, size)| size).sum()
        });
        let root = self.dir.parent().unwrap_or(&self.dir);
        let free = storage::disk_free(root);
        if let Some(hr) = no_room(written as u64, replaced, used_bytes(root), free) {
            return hr;
        }
        let display = self.display.as_deref();
        let display = display.or(current.as_ref().map(|v| v.display.as_str()));
        let number = current.as_ref().map_or(1, |v| v.highest + 1);
        if let Err(e) = while_held(|| commit(&self.dir, number, &self.name, display.unwrap_or(""), &blobs)) {
            return io_error(&self.dir, &e);
        }
        if let Some(old) = &current {
            let _ = std::fs::remove_dir_all(&old.dir);
            step();
        }
        photos_changed(root);
        S_OK
    }
}

pub(super) fn delete(root: &Path, name: &str) -> HRESULT {
    let dir = container_dir(root, name);
    worker::settle(&dir);
    let _saves = saves_lock();
    match current_named(&dir, name) {
        Ok(Some(_)) => {}
        Ok(None) => return S_OK,
        Err(e) => return io_error(&dir, &e),
    }
    let gone = dir.with_extension("gone");
    let _ = std::fs::remove_dir_all(&gone);
    step();
    if let Err(e) = while_held(|| std::fs::rename(&dir, &gone)) {
        return io_error(&dir, &e);
    }
    step();
    let _ = std::fs::remove_dir_all(&gone);
    S_OK
}

pub(super) fn read(c: &Container, names: Option<Vec<String>>) -> Result<Vec<(String, Vec<u8>)>, HRESULT> {
    worker::settle(&c.dir);
    let _saves = saves_lock();
    let version = current_named(&c.dir, &c.name)
        .map_err(|e| io_error(&c.dir, &e))?
        .ok_or(BLOB_NOT_FOUND)?;
    let names = names.unwrap_or_else(|| version.blobs.clone());
    names
        .into_iter()
        .map(|name| {
            let i = version.blobs.iter().position(|b| *b == name).ok_or(BLOB_NOT_FOUND)?;
            let data = while_held(|| std::fs::read(version.blob(i))).map_err(|e| io_error(&c.dir, &e))?;
            if version.hashes[i] != NO_HASH && version.hashes[i] != xxh3_64(&data) {
                // The title has its own checks and may still read it: it is told
                // here, not taken away.
                tracing::error!(dir = %version.dir.display(), blob = %name, "game save: these are not the bytes that were written");
            }
            Ok((name, data))
        })
        .collect()
}
