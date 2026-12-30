//! NVIDIA flavour: the first bind of a host pipeline is one thread's alone.
//!
//! The title records its lists on several threads, so two of them can bind a
//! new pipeline at the same moment. D3D12 allows it; other projects (Clancy,
//! Leonida, ViVIen) saw NVIDIA's driver fault there, two threads at one
//! instruction of `nvwgf2umx.dll` on one driver object. Not seen here, and not
//! shown to be the cause: a precaution.
//!
//! A bind of a pipeline no bind has returned from yet runs under a lock chosen
//! by the host pipeline's address. Every later one costs one load and a
//! compare. Every other flavour binds without this file (`first_bind.rs`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

/// The most host pipelines one title object binds: the plain one, its masked
/// variant, and the limited form of both.
const FORMS: usize = 4;

/// The host pipelines of one title object a bind has returned from, by
/// address, filled from the front. The object holds them all, so no address
/// comes back as another pipeline while it lives.
#[derive(Default)]
pub(crate) struct FirstBinds([AtomicUsize; FORMS]);

/// Two title objects can share a host pipeline: the lock is the pipeline's.
static LOCKS: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];

fn lock_of(host: usize) -> &'static Mutex<()> {
    // The low bits of an address are its alignment.
    &LOCKS[((host as u64 >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58) as usize]
}

impl FirstBinds {
    /// Runs `bind`, which binds the pipeline at address `host`.
    #[inline]
    pub(crate) fn run(&self, host: usize, bind: impl FnOnce()) {
        // Acquire: what the first bind did comes before this one.
        if self.0.iter().any(|bound| bound.load(Ordering::Acquire) == host) {
            return bind();
        }
        self.first(host, bind);
    }

    #[cold]
    #[inline(never)]
    fn first(&self, host: usize, bind: impl FnOnce()) {
        let _alone = lock_of(host).lock().unwrap_or_else(PoisonError::into_inner);
        bind();
        for bound in &self.0 {
            // Another form of the object can take the free place meanwhile.
            match bound.compare_exchange(0, host, Ordering::Release, Ordering::Relaxed) {
                Ok(_) => return,
                Err(held) if held == host => return,
                Err(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::Ordering::SeqCst;

    /// Eight threads, two title objects, one new host pipeline.
    #[test]
    fn first_binds_of_one_pipeline_never_overlap() {
        let objects = [FirstBinds::default(), FirstBinds::default()];
        let (inside, most, start) = (AtomicUsize::new(0), AtomicUsize::new(0), Barrier::new(8));
        std::thread::scope(|scope| {
            for thread in 0..8 {
                let (objects, inside, most, start) = (&objects, &inside, &most, &start);
                scope.spawn(move || {
                    start.wait();
                    objects[thread % 2].run(0x7ff0_1234_5670, || {
                        most.fetch_max(inside.fetch_add(1, SeqCst) + 1, SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        inside.fetch_sub(1, SeqCst);
                    });
                });
            }
        });
        assert_eq!(most.load(SeqCst), 1);
    }

    #[test]
    fn a_later_bind_of_each_form_takes_no_lock() {
        let object = FirstBinds::default();
        let forms = [0x1000, 0x2000, 0x3000, 0x4000];
        for host in forms {
            object.run(host, || {});
        }
        for host in forms {
            let _held = lock_of(host).lock().unwrap();
            let mut ran = false;
            object.run(host, || ran = true);
            assert!(ran);
        }
    }
}
