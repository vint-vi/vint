//! Tests only: a test that makes a GPU queue wait on a fence the CPU signals
//! later must never end (pass, assert or STRICT STOP panic) with that queue
//! still blocked. Tearing a process down with a GPU-blocked queue wedges the
//! driver.
//!
//! [`GpuWaitRelease`] holds the `(fence, value)` pairs a test makes the GPU
//! wait for and the queues it uses. On drop (unwind included) it CPU-signals
//! every fence still below its value to exactly that value (never `u64::MAX`,
//! the device-removed value the product reads, and never past what the test
//! would have signalled, so process-wide fences keep their meaning after a
//! pass), then waits, bounded, for every held queue to drain.
//!
//! Declare it AFTER the queues and the uploader it covers: locals drop in
//! reverse order, so it releases them before their own drops run.

use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12CommandQueue, ID3D12Device, ID3D12Fence};

/// How long the drop waits for the held queues to drain.
const IDLE_BOUND: Duration = Duration::from_secs(2);

pub(crate) struct GpuWaitRelease {
    waits: Vec<(ID3D12Fence, u64)>,
    /// Each queue with its own idle fence (queues finish out of order).
    queues: Vec<(ID3D12CommandQueue, Option<ID3D12Fence>)>,
    device: ID3D12Device,
}

impl GpuWaitRelease {
    /// A guard on `device`; build it before the first GPU wait.
    pub(crate) fn new(device: &ID3D12Device) -> Self {
        GpuWaitRelease { waits: Vec::new(), queues: Vec::new(), device: device.clone() }
    }

    /// A GPU queue waits until `fence` reaches `value`; the drop signals it
    /// there if the test did not.
    pub(crate) fn wait(mut self, fence: &ID3D12Fence, value: u64) -> Self {
        self.waits.push((fence.clone(), value));
        self
    }

    /// A queue the drop waits to drain.
    pub(crate) fn queue(mut self, queue: &ID3D12CommandQueue) -> Self {
        // SAFETY: a plain fence create on a live device.
        let idle = unsafe { self.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.ok();
        self.queues.push((queue.clone(), idle));
        self
    }

    /// Signals every held fence still below its value.
    fn release(&self) {
        for (fence, value) in &self.waits {
            // SAFETY: live fences; a CPU signal never blocks.
            unsafe {
                if fence.GetCompletedValue() < *value {
                    let _ = fence.Signal(*value);
                }
            }
        }
    }
}

impl Drop for GpuWaitRelease {
    fn drop(&mut self) {
        self.release();
        for (queue, idle) in &self.queues {
            if let Some(idle) = idle {
                // SAFETY: a live queue and fence; the queue signals after its work.
                let _ = unsafe { queue.Signal(idle, 1) };
            }
        }
        let start = Instant::now();
        // SAFETY: live fences.
        let busy = || self.queues.iter().any(|(_, idle)| idle.as_ref().is_some_and(|f| unsafe { f.GetCompletedValue() } < 1));
        while busy() {
            if start.elapsed() > IDLE_BOUND {
                // Never panic in a drop that may run during an unwind.
                eprintln!("gpu-wait-release: queues still busy after {IDLE_BOUND:?}");
                return;
            }
            // A GPU signal that ran after ours may have lowered a fence:
            // release again until the queues drain.
            self.release();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
