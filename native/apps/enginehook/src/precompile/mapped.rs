//! A whole file mapped read-only: the precompile reads `shaders.rpf` and the
//! title image in place instead of copying gigabytes into the heap. The view
//! lives as long as the value; the bytes are never written.

use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile,
};

pub(super) struct Mapped {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

// SAFETY: the view is read-only and unmapped only on drop; shared reads of
// it from several threads are sound.
unsafe impl Send for Mapped {}
unsafe impl Sync for Mapped {}

impl Mapped {
    /// Maps `path` read-only. An empty file is an empty slice (a file
    /// mapping of zero bytes is refused by the system).
    pub(super) fn open(path: &Path) -> std::io::Result<Mapped> {
        let file = std::fs::File::open(path)?;
        let len = usize::try_from(file.metadata()?.len())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "file larger than the address space"))?;
        if len == 0 {
            return Ok(Mapped { view: MEMORY_MAPPED_VIEW_ADDRESS { Value: std::ptr::null_mut() }, len: 0 });
        }
        // SAFETY: `file` is an open handle for the call; a null name and
        // zero sizes map the whole file read-only.
        let mapping: HANDLE =
            unsafe { CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null()) };
        if mapping.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `mapping` is the mapping just created; the view keeps the
        // section alive after both handles close.
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0) };
        let error = std::io::Error::last_os_error();
        // SAFETY: the mapping handle is ours and no longer needed.
        unsafe { CloseHandle(mapping) };
        if view.Value.is_null() {
            return Err(error);
        }
        Ok(Mapped { view, len })
    }
}

impl std::ops::Deref for Mapped {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        if self.len == 0 {
            return &[];
        }
        // SAFETY: the view maps `len` readable bytes until drop.
        unsafe { std::slice::from_raw_parts(self.view.Value.cast::<u8>(), self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        if !self.view.Value.is_null() {
            // SAFETY: the view was mapped by `open` and is unmapped once.
            unsafe { UnmapViewOfFile(self.view) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_the_bytes_and_an_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.bin");
        std::fs::write(&path, b"container bytes").unwrap();
        assert_eq!(&*Mapped::open(&path).unwrap(), b"container bytes");
        let empty = dir.path().join("empty.bin");
        std::fs::write(&empty, b"").unwrap();
        assert!(Mapped::open(&empty).unwrap().is_empty());
        assert!(Mapped::open(&dir.path().join("missing")).is_err());
    }
}
