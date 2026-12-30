//! Lock contention measurement: [`TimedMutex`], a `std::sync::Mutex` that, in
//! a measuring build, counts its acquisitions, the acquisitions that found it
//! held (a `try_lock` failed first) and the time spent waiting for it, and
//! [`TimedRwLock`], the same over a `std::sync::RwLock` (a read and a write
//! acquisition count alike; a read waits only behind a writer).
//!
//! Without the `enabled` feature [`LockStats`] is zero-sized and
//! [`TimedMutex::lock`] is the plain `Mutex::lock`: no atomic, no timestamp.
//!
//! How long a lock is held is measured only where the holder asks for it
//! ([`LockStats::hold`]): the longest such hold is kept per lock kind.
//!
//! Each lock names a `static` [`LockStats`]; a stats object joins the global
//! list (lock-free push) at its first acquisition, so a lock never taken costs
//! nothing and the reporter ([`snapshot`]) reads only locks that ran. Locks
//! sharing one stats object (per-object locks of one kind) sum into one row.
//! An acquisition is counted in a block of the calling thread (a plain load
//! and store: no locked instruction and no line shared between threads, which
//! the product does not have either); the reader sums the blocks. Waits are
//! rare and add to shared atomics.
//!
//! Each lock also keeps who took it last alone (one plain store at the
//! acquisition, in the lock's own line). A thread that finds the lock held
//! reads it, and a wait of [`LONG_WAIT_NS`] or longer is kept with the lock,
//! the holder, the wait and how long the holder ran meanwhile
//! ([`LongWait`], [`long_waits`]).
//!
//! ```
//! use enginehook_telemetry::lock::{LockStats, TimedMutex};
//! static STATS: LockStats = LockStats::new("example/state");
//! static STATE: TimedMutex<u32> = TimedMutex::new(&STATS, 0);
//! *STATE.lock().unwrap() += 1;
//! ```

use std::sync::{LockResult, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockResult};

#[cfg(feature = "enabled")]
pub use long::{LONG_NS as LONG_WAIT_NS, LongWait, Scheduled, long_waits};
#[cfg(feature = "enabled")]
pub use on::{LockRow, snapshot};

/// The named counters of one lock kind. Zero-sized when telemetry is off.
#[cfg_attr(feature = "enabled", repr(align(64)))]
pub struct LockStats {
    #[cfg(feature = "enabled")]
    inner: on::Inner,
}

impl LockStats {
    /// A lock kind called `name` (`<crate area>/<lock>`).
    #[cfg(feature = "enabled")]
    pub const fn new(name: &'static str) -> Self {
        Self { inner: on::Inner::new(name) }
    }

    /// A lock kind called `name`; nothing is kept when telemetry is off.
    #[cfg(not(feature = "enabled"))]
    pub const fn new(_name: &'static str) -> Self {
        Self {}
    }

    /// Times one hold of a lock of this kind, from this call to the drop of
    /// the answer: call it right after the lock is taken and let it drop
    /// before the guard (declare it after the guard). Nothing when telemetry
    /// is off.
    #[inline]
    pub fn hold(&'static self) -> Hold {
        Hold {
            #[cfg(feature = "enabled")]
            stats: &self.inner,
            #[cfg(feature = "enabled")]
            since: (std::time::Instant::now(), crate::stamp()),
        }
    }
}

/// One measured hold ([`LockStats::hold`]). Zero-sized when telemetry is off.
#[must_use = "the hold is measured until this drops"]
pub struct Hold {
    #[cfg(feature = "enabled")]
    stats: &'static on::Inner,
    #[cfg(feature = "enabled")]
    since: (std::time::Instant, u64),
}

impl Drop for Hold {
    #[inline]
    fn drop(&mut self) {
        #[cfg(feature = "enabled")]
        self.stats.held(self.since.0.elapsed(), self.since.1);
    }
}

/// A `Mutex<T>` measured against a [`LockStats`] in a measuring build; the
/// plain mutex otherwise. Same `lock`/`try_lock`/`get_mut`/`into_inner` as
/// `std::sync::Mutex`, poisoning included.
pub struct TimedMutex<T: ?Sized> {
    #[cfg(feature = "enabled")]
    stats: &'static LockStats,
    /// Who took it last alone, and how many times it was taken alone.
    #[cfg(feature = "enabled")]
    holder: on::Holder,
    inner: Mutex<T>,
}

impl<T> TimedMutex<T> {
    /// A mutex holding `value`, measured against `stats`.
    #[cfg(feature = "enabled")]
    pub const fn new(stats: &'static LockStats, value: T) -> Self {
        Self { stats, holder: on::Holder::new(), inner: Mutex::new(value) }
    }

    /// A mutex holding `value`; `stats` is not kept when telemetry is off.
    #[cfg(not(feature = "enabled"))]
    pub const fn new(_stats: &'static LockStats, value: T) -> Self {
        Self { inner: Mutex::new(value) }
    }

    /// The value, consuming the mutex.
    pub fn into_inner(self) -> LockResult<T> {
        self.inner.into_inner()
    }
}

impl<T: ?Sized> TimedMutex<T> {
    /// `Mutex::lock`, counted (and its wait timed when it was held).
    #[inline]
    pub fn lock(&self) -> LockResult<MutexGuard<'_, T>> {
        #[cfg(feature = "enabled")]
        {
            on::acquire(&self.stats.inner, on::Taken::Alone(at(&self.inner)), &self.holder, || self.inner.try_lock(), || self.inner.lock())
        }
        #[cfg(not(feature = "enabled"))]
        {
            self.inner.lock()
        }
    }

    /// `Mutex::try_lock`; not counted (it never waits). A measuring build
    /// notes the holder.
    #[inline]
    pub fn try_lock(&self) -> TryLockResult<MutexGuard<'_, T>> {
        let tried = self.inner.try_lock();
        #[cfg(feature = "enabled")]
        on::tried(&self.holder, on::Taken::Alone(at(&self.inner)), &tried);
        tried
    }

    /// `Mutex::get_mut`: exclusive access, no lock taken, nothing counted.
    #[inline]
    pub fn get_mut(&mut self) -> LockResult<&mut T> {
        self.inner.get_mut()
    }
}

impl<T: Default> TimedMutex<T> {
    /// A mutex holding `T::default()`, measured against `stats`.
    pub fn with_default(stats: &'static LockStats) -> Self {
        Self::new(stats, T::default())
    }
}

impl<T: ?Sized + std::fmt::Debug> std::fmt::Debug for TimedMutex<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.inner.fmt(f)
    }
}

/// A `RwLock<T>` measured against a [`LockStats`] in a measuring build; the
/// plain lock otherwise. Same `read`/`write`/`try_read`/`try_write`/
/// `get_mut`/`into_inner` as `std::sync::RwLock`, poisoning included. Locks
/// sharing one stats object (the shards of one table) sum into one row.
pub struct TimedRwLock<T: ?Sized> {
    #[cfg(feature = "enabled")]
    stats: &'static LockStats,
    /// Who took it last alone, and how many times it was taken alone.
    #[cfg(feature = "enabled")]
    holder: on::Holder,
    inner: RwLock<T>,
}

impl<T> TimedRwLock<T> {
    /// A lock holding `value`, measured against `stats`.
    #[cfg(feature = "enabled")]
    pub const fn new(stats: &'static LockStats, value: T) -> Self {
        Self { stats, holder: on::Holder::new(), inner: RwLock::new(value) }
    }

    /// A lock holding `value`; `stats` is not kept when telemetry is off.
    #[cfg(not(feature = "enabled"))]
    pub const fn new(_stats: &'static LockStats, value: T) -> Self {
        Self { inner: RwLock::new(value) }
    }

    /// The value, consuming the lock.
    pub fn into_inner(self) -> LockResult<T> {
        self.inner.into_inner()
    }
}

impl<T: ?Sized> TimedRwLock<T> {
    /// `RwLock::read`, counted (and its wait timed when a writer held it).
    #[inline]
    pub fn read(&self) -> LockResult<RwLockReadGuard<'_, T>> {
        #[cfg(feature = "enabled")]
        {
            on::acquire(&self.stats.inner, on::Taken::Shared(at(&self.inner)), &self.holder, || self.inner.try_read(), || self.inner.read())
        }
        #[cfg(not(feature = "enabled"))]
        {
            self.inner.read()
        }
    }

    /// `RwLock::write`, counted (and its wait timed when it was held).
    #[inline]
    pub fn write(&self) -> LockResult<RwLockWriteGuard<'_, T>> {
        #[cfg(feature = "enabled")]
        {
            on::acquire(&self.stats.inner, on::Taken::Alone(at(&self.inner)), &self.holder, || self.inner.try_write(), || self.inner.write())
        }
        #[cfg(not(feature = "enabled"))]
        {
            self.inner.write()
        }
    }

    /// `RwLock::try_read`; not counted (it never waits). A measuring build
    /// notes that readers hold it.
    #[inline]
    pub fn try_read(&self) -> TryLockResult<RwLockReadGuard<'_, T>> {
        let tried = self.inner.try_read();
        #[cfg(feature = "enabled")]
        on::tried(&self.holder, on::Taken::Shared(at(&self.inner)), &tried);
        tried
    }

    /// `RwLock::try_write`; not counted (it never waits). A measuring build
    /// notes the holder.
    #[inline]
    pub fn try_write(&self) -> TryLockResult<RwLockWriteGuard<'_, T>> {
        let tried = self.inner.try_write();
        #[cfg(feature = "enabled")]
        on::tried(&self.holder, on::Taken::Alone(at(&self.inner)), &tried);
        tried
    }

    /// `RwLock::get_mut`: exclusive access, no lock taken, nothing counted.
    #[inline]
    pub fn get_mut(&mut self) -> LockResult<&mut T> {
        self.inner.get_mut()
    }
}

impl<T: ?Sized + std::fmt::Debug> std::fmt::Debug for TimedRwLock<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.inner.fmt(f)
    }
}

/// The address a lock is known by in the hitch report.
#[cfg(feature = "enabled")]
#[inline(always)]
fn at<T: ?Sized>(lock: &T) -> usize {
    std::ptr::from_ref(lock).cast::<()>() as usize
}

mod native;
pub use native::{NativeCondvar, NativeGuard, NativeMutex};

#[cfg(feature = "enabled")]
mod counts;
#[cfg(feature = "enabled")]
mod long;
#[cfg(feature = "enabled")]
mod on;

#[cfg(test)]
mod tests;
