//! Who unpacks the stored content on this PC: DirectStorage chooses by card
//! and driver and tells only when asked (`IDStorageQueue2::GetCompressionSupport`).
//! One log line at the start; nothing depends on it.

use std::sync::atomic::{AtomicU32, Ordering};

use super::ffi::{self, IDStorageQueue2};

/// `DSTORAGE_COMPRESSION_SUPPORT` (`dstorage.h`).
const GPU_OPTIMIZED: u32 = 0x01;
const GPU_FALLBACK: u32 = 0x02;
const CPU_FALLBACK: u32 = 0x04;
const COMPUTE_QUEUE: u32 = 0x08;
const COPY_QUEUE: u32 = 0x10;

/// The flags by their names in the header, for its test.
#[cfg(test)]
pub(super) const FLAGS: [(&str, u32); 5] = [
    ("DSTORAGE_COMPRESSION_SUPPORT_GPU_OPTIMIZED", GPU_OPTIMIZED),
    ("DSTORAGE_COMPRESSION_SUPPORT_GPU_FALLBACK", GPU_FALLBACK),
    ("DSTORAGE_COMPRESSION_SUPPORT_CPU_FALLBACK", CPU_FALLBACK),
    ("DSTORAGE_COMPRESSION_SUPPORT_USES_COMPUTE_QUEUE", COMPUTE_QUEUE),
    ("DSTORAGE_COMPRESSION_SUPPORT_USES_COPY_QUEUE", COPY_QUEUE),
];

/// What unpacks, from the flags (pure).
pub(super) fn unpacker(flags: u32) -> &'static str {
    match flags & (GPU_OPTIMIZED | GPU_FALLBACK | CPU_FALLBACK) {
        GPU_OPTIMIZED => "driver",
        GPU_FALLBACK => "built-in shader",
        CPU_FALLBACK => "cpu",
        0 => "nothing",
        _ => "several",
    }
}

/// The D3D12 queue it works on, from the flags (pure).
pub(super) fn queue(flags: u32) -> &'static str {
    match flags & (COMPUTE_QUEUE | COPY_QUEUE) {
        COMPUTE_QUEUE => "compute",
        COPY_QUEUE => "copy",
        0 => "none",
        _ => "compute and copy",
    }
}

/// The flags of GDeflate on `storage`.
pub(super) fn gdeflate(storage: &IDStorageQueue2) -> u32 {
    // SAFETY: a plain query on a live queue.
    unsafe { storage.GetCompressionSupport(ffi::FORMAT_GDEFLATE as u8) }
}

/// The version of the DirectStorage runtime in `dll_dir`, for the start line.
pub fn runtime_version(dll_dir: &std::path::Path) -> String {
    crate::upscale::ffx::file_version(&dll_dir.join("dstoragecore.dll")).unwrap_or_else(|| "unknown".to_owned())
}

/// The flags read at the start, for the loss report.
static AT_START: AtomicU32 = AtomicU32::new(0);

/// Who unpacks and on which D3D12 queue, as read at the start.
pub(super) fn at_start() -> (&'static str, &'static str) {
    let flags = AT_START.load(Ordering::Relaxed);
    if flags == u32::MAX { ("Direct workers", "copy") } else { (unpacker(flags), queue(flags)) }
}

/// VINT, 2026-12-31. Custom queues decompress on our pool, independently
/// of what the driver's GDeflate query would say.
pub(super) fn log_direct(staging: u32) {
    AT_START.store(u32::MAX, Ordering::Relaxed);
    tracing::info!(staging_mib = staging >> 20, "DirectStorage: custom geometry and texture queues on Direct workers");
}

/// Logs who unpacks and the staging size.
pub(super) fn log(storage: &IDStorageQueue2, staging: u32) {
    let staging_mib = staging >> 20;
    let flags = gdeflate(storage);
    AT_START.store(flags, Ordering::Relaxed);
    if flags & CPU_FALLBACK != 0 {
        tracing::warn!(flags, staging_mib, "DirectStorage unpacks on the CPU: no GPU decompression on this card or driver");
    } else {
        tracing::info!(unpacks = unpacker(flags), queue = queue(flags), staging_mib, "DirectStorage");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flags_name_the_unpacker_and_its_queue() {
        assert_eq!((unpacker(0x09), queue(0x09)), ("driver", "compute"));
        assert_eq!((unpacker(0x0A), queue(0x0A)), ("built-in shader", "compute"));
        assert_eq!((unpacker(0x14), queue(0x14)), ("cpu", "copy"));
        assert_eq!((unpacker(0), queue(0)), ("nothing", "none"));
        assert_eq!((unpacker(3), queue(0x18)), ("several", "compute and copy"));
    }
}
