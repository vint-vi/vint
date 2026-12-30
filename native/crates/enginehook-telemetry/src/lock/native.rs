//! [`NativeMutex`]: a mutex that is the system's own exclusive lock (on
//! Windows the slim reader/writer lock), for the locks that threads of
//! different priorities share.
//!
//! The standard `Mutex` of our toolchain is a word waited for with
//! `WaitOnAddress`: the system knows no owner of it, so a low thread that
//! holds it and has lost the processor stays there while a high thread waits.
//! The system's lock has an owner it knows: on Windows 11 it raises the
//! holder to its highest waiter's priority until the lock is given back
//! (measured: a high thread behind a starved low holder waits 0.1 ms, against
//! the whole 380 ms of the starvation behind the standard mutex). Lending,
//! giving back, several waiters, a holder of two locks: all the system's.
//!
//! Same calls as the standard mutex where they are used: `lock`, `try_lock`,
//! `get_mut`, `into_inner`, the answers in the standard result types so that
//! a site reads the same. There is no poison: a panic inside a section
//! unwinds through the guard, which gives the lock back, and the next thread
//! goes on, which is what every site of these locks did with the standard
//! mutex's poison (it took the value out of it). [`NativeCondvar`] is the
//! condition variable for it. Measured like [`TimedMutex`](super::TimedMutex)
//! in a measuring build. One form in every build.
//!
//! Where the target is not Windows the lock is the standard mutex.

use std::cell::UnsafeCell;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::sync::{LockResult, TryLockError, TryLockResult};
use std::time::Duration;

#[cfg(not(windows))]
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use super::LockStats;
#[cfg(feature = "enabled")]
use super::on;

#[cfg(windows)]
mod sys {
    use core::ffi::c_void;

    /// An `SRWLOCK` or a `CONDITION_VARIABLE`: one pointer, null when new.
    pub type Word = *mut c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn AcquireSRWLockExclusive(lock: *mut Word);
        pub fn ReleaseSRWLockExclusive(lock: *mut Word);
        pub fn TryAcquireSRWLockExclusive(lock: *mut Word) -> u8;
        pub fn SleepConditionVariableSRW(condition: *mut Word, lock: *mut Word, ms: u32, flags: u32) -> i32;
        pub fn WakeAllConditionVariable(condition: *mut Word);
    }
}

/// A mutex over the system's own lock. See the module.
pub struct NativeMutex<T: ?Sized> {
    #[cfg(feature = "enabled")]
    stats: &'static LockStats,
    /// Who took it last, and how many times it was taken.
    #[cfg(feature = "enabled")]
    holder: on::Holder,
    #[cfg(windows)]
    word: UnsafeCell<sys::Word>,
    #[cfg(not(windows))]
    standard: Mutex<()>,
    value: UnsafeCell<T>,
}

// SAFETY: the value is reached only through a guard, which one thread holds
// at a time (the system's lock, or the standard mutex); the lock word is the
// system's to share.
unsafe impl<T: ?Sized + Send> Send for NativeMutex<T> {}
// SAFETY: as above.
unsafe impl<T: ?Sized + Send> Sync for NativeMutex<T> {}

/// The lock held; gives it back when dropped, on the thread that took it.
#[must_use = "the lock is given back when this drops"]
pub struct NativeGuard<'a, T: ?Sized> {
    lock: &'a NativeMutex<T>,
    /// Held where the lock is the standard mutex.
    #[cfg(not(windows))]
    standard: Option<MutexGuard<'a, ()>>,
    /// The system's lock is given back by the thread that took it.
    thread: PhantomData<*mut ()>,
}

// SAFETY: a shared guard only hands out `&T`.
unsafe impl<T: ?Sized + Sync> Sync for NativeGuard<'_, T> {}

impl<T> NativeMutex<T> {
    /// A mutex holding `value`, measured against `stats` in a measuring build.
    pub const fn new(_stats: &'static LockStats, value: T) -> Self {
        Self {
            #[cfg(feature = "enabled")]
            stats: _stats,
            #[cfg(feature = "enabled")]
            holder: on::Holder::new(),
            #[cfg(windows)]
            word: UnsafeCell::new(std::ptr::null_mut()),
            #[cfg(not(windows))]
            standard: Mutex::new(()),
            value: UnsafeCell::new(value),
        }
    }

    /// The value, consuming the mutex. Never an error.
    pub fn into_inner(self) -> LockResult<T> {
        Ok(self.value.into_inner())
    }
}

impl<T: ?Sized> NativeMutex<T> {
    #[cfg(not(windows))]
    fn take_standard(&self) -> NativeGuard<'_, T> {
        let held = self.standard.lock().unwrap_or_else(PoisonError::into_inner);
        NativeGuard { lock: self, standard: Some(held), thread: PhantomData }
    }

    #[cfg(not(windows))]
    fn try_standard(&self) -> Option<NativeGuard<'_, T>> {
        let held = match self.standard.try_lock() {
            Ok(held) => held,
            Err(TryLockError::Poisoned(poison)) => poison.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        Some(NativeGuard { lock: self, standard: Some(held), thread: PhantomData })
    }

    #[inline]
    fn take(&self) -> NativeGuard<'_, T> {
        #[cfg(windows)]
        {
            // SAFETY: the lock's own word, live as long as `self`.
            unsafe { sys::AcquireSRWLockExclusive(self.word.get()) };
            NativeGuard { lock: self, thread: PhantomData }
        }
        #[cfg(not(windows))]
        {
            self.take_standard()
        }
    }

    #[inline]
    fn try_take(&self) -> Option<NativeGuard<'_, T>> {
        #[cfg(windows)]
        {
            // SAFETY: as in `take`.
            (unsafe { sys::TryAcquireSRWLockExclusive(self.word.get()) } != 0).then(|| NativeGuard { lock: self, thread: PhantomData })
        }
        #[cfg(not(windows))]
        {
            self.try_standard()
        }
    }

    /// Takes the lock, waiting for it. Never an error (no poison).
    #[inline]
    pub fn lock(&self) -> LockResult<NativeGuard<'_, T>> {
        #[cfg(feature = "enabled")]
        {
            let taken = on::Taken::Alone(super::at(&self.value));
            on::acquire(&self.stats.inner, taken, &self.holder, || self.try_take().ok_or(TryLockError::WouldBlock), || Ok(self.take()))
        }
        #[cfg(not(feature = "enabled"))]
        {
            Ok(self.take())
        }
    }

    /// Takes the lock if it is free; never waits, never poisoned.
    #[inline]
    pub fn try_lock(&self) -> TryLockResult<NativeGuard<'_, T>> {
        let tried = self.try_take().ok_or(TryLockError::WouldBlock);
        #[cfg(feature = "enabled")]
        on::tried(&self.holder, on::Taken::Alone(super::at(&self.value)), &tried);
        tried
    }

    /// Exclusive access, no lock taken. Never an error.
    #[inline]
    pub fn get_mut(&mut self) -> LockResult<&mut T> {
        Ok(self.value.get_mut())
    }
}

impl<T: ?Sized> Deref for NativeGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: the lock is held for as long as the guard lives.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T: ?Sized> DerefMut for NativeGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: the lock is held, and the guard is borrowed alone.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T: ?Sized> Drop for NativeGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        // Elsewhere the standard mutex's guard gives its own lock back.
        #[cfg(windows)]
        // SAFETY: this thread took the lock (`take`, `try_take`) and holds it.
        unsafe {
            sys::ReleaseSRWLockExclusive(self.lock.word.get());
        }
    }
}

impl<T: ?Sized + std::fmt::Debug> std::fmt::Debug for NativeMutex<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.try_take() {
            Some(held) => f.debug_struct("NativeMutex").field("value", &&*held).finish(),
            None => f.write_str("NativeMutex { <locked> }"),
        }
    }
}

/// The condition variable of a [`NativeMutex`]: the system's own, so that a
/// wait gives back and takes again the system's lock.
pub struct NativeCondvar {
    #[cfg(windows)]
    word: UnsafeCell<sys::Word>,
    #[cfg(not(windows))]
    standard: Condvar,
}

// SAFETY: the word is the system's to share between threads.
unsafe impl Send for NativeCondvar {}
// SAFETY: as above.
unsafe impl Sync for NativeCondvar {}

impl Default for NativeCondvar {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeCondvar {
    pub const fn new() -> Self {
        Self {
            #[cfg(windows)]
            word: UnsafeCell::new(std::ptr::null_mut()),
            #[cfg(not(windows))]
            standard: Condvar::new(),
        }
    }

    /// Wakes every thread that waits.
    pub fn notify_all(&self) {
        #[cfg(windows)]
        // SAFETY: the condition's own word, live as long as `self`.
        unsafe {
            sys::WakeAllConditionVariable(self.word.get());
        }
        #[cfg(not(windows))]
        self.standard.notify_all();
    }

    /// Gives `guard`'s lock back, waits for a wake or for `timeout`, and takes
    /// the lock again; answers the guard and whether the time ran out. Like
    /// the standard one, it may come back with neither: test the condition.
    pub fn wait_timeout<'a, T: ?Sized>(&self, guard: NativeGuard<'a, T>, timeout: Duration) -> (NativeGuard<'a, T>, bool) {
        #[cfg(feature = "enabled")]
        let holder = &guard.lock.holder;
        let waited = self.wait_inner(guard, timeout);
        // Others took the lock meanwhile and wrote their own.
        #[cfg(feature = "enabled")]
        on::retaken(holder);
        waited
    }

    #[cfg(windows)]
    fn wait_inner<'a, T: ?Sized>(&self, guard: NativeGuard<'a, T>, timeout: Duration) -> (NativeGuard<'a, T>, bool) {
        // Rounded up: never shorter than asked.
        let ms = u32::try_from(timeout.as_nanos().div_ceil(1_000_000)).unwrap_or(u32::MAX - 1).min(u32::MAX - 1);
        // SAFETY: the two words are live, and this thread holds the lock.
        let woken = unsafe { sys::SleepConditionVariableSRW(self.word.get(), guard.lock.word.get(), ms, 0) } != 0;
        (guard, !woken)
    }

    #[cfg(not(windows))]
    fn wait_inner<'a, T: ?Sized>(&self, mut guard: NativeGuard<'a, T>, timeout: Duration) -> (NativeGuard<'a, T>, bool) {
        let Some(held) = guard.standard.take() else { unreachable!("a guard holds the standard mutex's") };
        let (held, result) = self.standard.wait_timeout(held, timeout).unwrap_or_else(PoisonError::into_inner);
        guard.standard = Some(held);
        (guard, result.timed_out())
    }
}

#[cfg(test)]
mod tests;
