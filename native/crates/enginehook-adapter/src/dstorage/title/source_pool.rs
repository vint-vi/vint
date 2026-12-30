//! The source buffers of coded reads: ordinary heap blocks shared by every
//! queue worker ([`super::wave`]). A buffer is taken when a read is issued
//! and given back as soon as the read landed and decoded, so the memory
//! follows the reads in flight, not the largest read each ring slot ever saw.
//!
//! Buffers come in power-of-two classes. Up to [`MAX_IDLE_BYTES`] wait here
//! for the next read of their class; past it the class that holds the most
//! gives its buffers back to the OS, so a burst of one size never keeps the
//! room from the sizes in use. A read larger than the largest class gets a
//! buffer of its own, never kept.
//!
//! The bytes are not initialised: the owner reads them only after the OS
//! reported the whole read landed.

use std::sync::{Mutex, PoisonError};

/// The smallest and largest class, as powers of two: 16 KiB and 16 MiB.
const FIRST_BITS: u32 = 14;
const LAST_BITS: u32 = 24;
const CLASSES: usize = (LAST_BITS - FIRST_BITS + 1) as usize;

/// Bytes kept for reuse at most, all classes together: more than one full
/// ring of 1 MiB reads, a small part of what the rings used to hold.
pub const MAX_IDLE_BYTES: usize = 64 << 20;

/// One buffer: uninitialised room for a read.
pub struct Source {
    room: Vec<u8>,
    /// Its class; `None` for a buffer past the largest one.
    class: Option<usize>,
}

impl Source {
    /// Where the read lands: at least the bytes asked for.
    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.room.as_mut_ptr()
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.room.as_ptr()
    }

    pub fn capacity(&self) -> usize {
        self.room.capacity()
    }
}

/// The class of a read of `len` bytes, `None` past the largest.
fn class_of(len: usize) -> Option<usize> {
    let bits = len.max(1).next_power_of_two().trailing_zeros().max(FIRST_BITS);
    (bits <= LAST_BITS).then(|| (bits - FIRST_BITS) as usize)
}

fn class_bytes(class: usize) -> usize {
    1 << (FIRST_BITS as usize + class)
}

struct Idle {
    free: [Vec<Vec<u8>>; CLASSES],
    bytes: usize,
    /// Bytes of the buffers out with a read (telemetry build only).
    out: usize,
}

pub struct SourcePool(Mutex<Idle>);

/// The process's pool.
pub static SOURCES: SourcePool = SourcePool::new();

impl SourcePool {
    pub const fn new() -> Self {
        Self(Mutex::new(Idle { free: [const { Vec::new() }; CLASSES], bytes: 0, out: 0 }))
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Idle> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A buffer of at least `len` bytes.
    pub fn take(&self, len: usize) -> Source {
        let class = class_of(len);
        let room = class.map_or(len, class_bytes);
        let kept = {
            let mut idle = self.idle();
            if enginehook_telemetry::enabled() {
                idle.out += room;
            }
            let kept = class.and_then(|class| idle.free[class].pop());
            if kept.is_some() {
                idle.bytes -= room;
            }
            kept
        };
        // The OS call of a new buffer runs outside the lock.
        Source { room: kept.unwrap_or_else(|| Vec::with_capacity(room)), class }
    }

    /// Gives `source` back: kept for the next read, or freed.
    pub fn give(&self, source: Source) {
        let Source { room, class } = source;
        let mut released = Vec::new();
        {
            let mut idle = self.idle();
            if enginehook_telemetry::enabled() {
                idle.out = idle.out.saturating_sub(class.map_or(room.capacity(), class_bytes));
            }
            let Some(class) = class else {
                drop(idle);
                return;
            };
            idle.free[class].push(room);
            idle.bytes += class_bytes(class);
            while idle.bytes > MAX_IDLE_BYTES {
                let most = (0..CLASSES).max_by_key(|&c| idle.free[c].len() * class_bytes(c)).expect("there are classes");
                let Some(room) = idle.free[most].pop() else { break };
                idle.bytes -= class_bytes(most);
                released.push(room);
            }
        }
        // `released` is freed here, outside the lock.
    }

    /// Bytes waiting for reuse, and bytes out with a read (the second is
    /// counted in the telemetry build only).
    pub fn held_bytes(&self) -> (usize, usize) {
        let idle = self.idle();
        (idle.bytes, idle.out)
    }
}

#[cfg(test)]
#[path = "tests_source_pool.rs"]
mod tests;
