//! A copy fence orders prior work. A host queue that has never received
//! work has no writes or dependencies to order. Never infer this from
//! VINT_ASYNC_COMPUTE (the second queue can also be a direct queue).
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct CopyOrder {
    unused_compute: AtomicBool,
}

impl CopyOrder {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            unused_compute: AtomicBool::new(enabled),
        }
    }

    // Called before the first possible enqueue. Never reset, even after
    // completion, so an observed fence value cannot race a later writer.
    pub(super) fn touch(&self, queue: usize) {
        if queue == crate::queues::COMPUTE {
            self.unused_compute.store(false, Ordering::Release);
        }
    }

    pub(super) fn needs_wait(&self, queue: usize) -> bool {
        queue != crate::queues::COMPUTE || !self.unused_compute.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::CopyOrder;
    use crate::queues::{COMPUTE, GRAPHICS};

    #[test]
    fn copy_order_disabled_always_waits() {
        let order = CopyOrder::new(false);
        assert!(order.needs_wait(GRAPHICS));
        assert!(order.needs_wait(COMPUTE));
    }

    #[test]
    fn copy_order_first_compute_use_restores_all_waits() {
        let order = CopyOrder::new(true);
        assert!(order.needs_wait(GRAPHICS));
        order.touch(GRAPHICS);
        assert!(!order.needs_wait(COMPUTE));
        order.touch(COMPUTE);
        assert!(order.needs_wait(COMPUTE));
        order.touch(GRAPHICS);
        assert!(order.needs_wait(COMPUTE));
        assert!(order.needs_wait(GRAPHICS));
    }
}
