//! Bench-only timestamp probes for the real copy lists. Each pair belongs to
//! a single list and is resolved by that list. Read only behind the existing
//! copy fence. No added signals, waits, or list splits.
use super::{CopyClass, Host};
use crate::gpu_profile::{before, extended};
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, atomic::Ordering};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

const PAIRS: u32 = 8192;

#[derive(Clone, Copy)]
struct Pending {
    slot: u32,
    fence: u64,
    batch: u64,
    ordinal: u64,
    classes: u64,
    copies: u64,
    bytes: u64,
}

#[derive(Default)]
struct Ring {
    next: u32,
    batch: u64,
    slots: VecDeque<Pending>,
}

impl Ring {
    fn free(&self, needed: usize) -> bool {
        needed <= PAIRS as usize - self.slots.len()
    }

    fn reserve(&mut self, fence: u64, ordinal: u64) -> Pending {
        debug_assert!(self.free(1));
        let slot = self.next;
        self.next = (self.next + 1) % PAIRS;
        Pending {
            slot,
            fence,
            batch: self.batch,
            ordinal,
            classes: 0,
            copies: 0,
            bytes: 0,
        }
    }

    fn complete(&mut self, done: u64) -> Option<Pending> {
        if done != u64::MAX && self.slots.front().is_some_and(|p| p.fence <= done) {
            self.slots.pop_front()
        } else {
            None
        }
    }
}

pub(super) struct Probe {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    // Persistent mapping owned by back. Used only with the ring locked.
    mapped: usize,
    hz: u64,
    ring: Mutex<Ring>,
}

impl Probe {
    fn new(host: &Host) -> windows::core::Result<Option<Self>> {
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
        // SAFETY: typed feature structure, our queue/device and a readback
        // buffer sized and aligned for exactly two u64 values per pair.
        unsafe {
            host.device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS3,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            )?;
            if !options.CopyQueueTimestampQueriesSupported.as_bool() {
                return Ok(None);
            }
            let hz = host.copy_queue.GetTimestampFrequency()?;
            let (mut tick, mut cpu) = (0, 0);
            host.copy_queue.GetClockCalibration(&mut tick, &mut cpu)?;
            if hz == 0 || tick == 0 {
                return Ok(None);
            }
            let mut heap = None;
            host.device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_COPY_QUEUE_TIMESTAMP,
                    Count: PAIRS * 2,
                    NodeMask: 0,
                },
                &mut heap,
            )?;
            let properties = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_READBACK,
                ..Default::default()
            };
            let mut back: Option<ID3D12Resource> = None;
            host.device.CreateCommittedResource(
                &properties,
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: u64::from(PAIRS) * 16,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut back,
            )?;
            let (Some(heap), Some(back)) = (heap, back) else {
                return Ok(None);
            };
            let mut ptr = std::ptr::null_mut();
            back.Map(0, None, Some(&mut ptr))?;
            if ptr.is_null() {
                return Ok(None);
            }
            crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &properties, &back);
            tracing::info!(hz, PAIRS, "Vint copy timestamps enabled");
            Ok(Some(Self {
                heap,
                back,
                mapped: ptr as usize,
                hz,
                ring: Mutex::new(Ring::default()),
            }))
        }
    }
}

pub(super) struct Batch<'a> {
    probe: &'a Probe,
    ring: MutexGuard<'a, Ring>,
    fence: u64,
    number: u64,
    lists: usize,
    current: Option<Pending>,
}

impl Host {
    /// As for copy_send_raw, the submission lock covers recording through
    /// ExecuteCommandLists. The next signal covers every such copy.
    pub(super) fn probe_batch(&self, number: u64, lists: usize) -> Option<Batch<'_>> {
        let probe = self
            .copy_probe
            .get_or_init(|| {
                if !crate::cardzones::profiling()
                    || !std::env::var_os("VINT_COPY_TIMESTAMPS").is_some_and(|s| s == "1")
                    || before() == 0
                {
                    return None;
                }
                match Probe::new(self) {
                    Ok(Some(probe)) => Some(probe),
                    Ok(None) => {
                        tracing::warn!("copy timestamps unsupported");
                        None
                    }
                    Err(e) => {
                        tracing::warn!(%e, "copy timestamps unavailable");
                        None
                    }
                }
            })
            .as_ref()?;
        if lists == 0 {
            return None;
        }
        let mut ring = probe.ring.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: status query only. Device removal returns u64::MAX and
        // must never make uncompleted slots look ready.
        let done = unsafe { self.copy_fence.GetCompletedValue() };
        if done == u64::MAX {
            return None;
        }
        while let Some(p) = ring.complete(done) {
            let ptr = probe.mapped as *const u64;
            // SAFETY: the copy fence covers the entire list, including its
            // ResolveQueryData. The ring reuses neither slot during this read.
            let (start, end) = unsafe {
                let at = ptr.add(2 * p.slot as usize);
                (at.read_volatile(), at.add(1).read_volatile())
            };
            extended(
                "D",
                &[
                    p.batch, p.ordinal, p.fence, p.classes, p.copies, p.bytes, start, end,
                ],
            );
        }
        if !ring.free(lists) {
            crate::gpu_profile::lost();
            return None;
        }
        ring.batch += 1;
        if ring.batch % 16 == 1 {
            let (mut tick, mut cpu) = (0, 0);
            let a = before();
            // SAFETY: calibration of the same queue as the timestamp queries.
            let ok = unsafe { self.copy_queue.GetClockCalibration(&mut tick, &mut cpu) }.is_ok();
            let b = before();
            if ok && tick > 0 {
                extended("K", &[tick, probe.hz, a, b]);
            } else {
                crate::gpu_profile::lost();
            }
        }
        let fence = self.copy_sent.load(Ordering::Acquire) + 1;
        Some(Batch {
            probe,
            ring,
            fence,
            number,
            lists,
            current: None,
        })
    }
}

impl Batch<'_> {
    pub(super) fn start(&mut self, list: &ID3D12GraphicsCommandList, ordinal: usize) {
        debug_assert!(self.current.is_none());
        let p = self.ring.reserve(self.fence, ordinal as u64);
        // SAFETY: this open copy list owns the reserved pair.
        unsafe { list.EndQuery(&self.probe.heap, D3D12_QUERY_TYPE_TIMESTAMP, p.slot * 2) };
        self.current = Some(p);
    }

    pub(super) fn note(&mut self, class: CopyClass, len: u64) {
        if let Some(p) = &mut self.current {
            p.classes |= 1 << class as usize;
            p.copies += 1;
            p.bytes += len;
        }
    }

    pub(super) fn end(&mut self, list: &ID3D12GraphicsCommandList) {
        let Some(p) = self.current.take() else { return };
        // SAFETY: both EndQuery calls precede the resolve on this very list.
        // Offset is 16-byte aligned and slot is strictly below PAIRS.
        unsafe {
            list.EndQuery(&self.probe.heap, D3D12_QUERY_TYPE_TIMESTAMP, p.slot * 2 + 1);
            list.ResolveQueryData(
                &self.probe.heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                p.slot * 2,
                2,
                &self.probe.back,
                u64::from(p.slot) * 16,
            );
        }
        self.ring.slots.push_back(p);
    }

    pub(super) fn sent(&self) {
        extended(
            "T",
            &[
                self.ring.batch,
                self.number,
                self.fence,
                self.lists as u64,
                before(),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_probe_preserves_uncompleted_slots_across_wrap() {
        let mut ring = Ring {
            next: PAIRS - 1,
            ..Ring::default()
        };
        for (i, f) in [5, 5, 6].into_iter().enumerate() {
            let p = ring.reserve(f, i as u64);
            ring.slots.push_back(p);
        }
        assert!(ring.complete(4).is_none());
        assert!(ring.complete(u64::MAX).is_none());
        assert_eq!(ring.complete(5).unwrap().slot, PAIRS - 1);
        assert_eq!(ring.complete(5).unwrap().slot, 0);
        assert!(ring.complete(5).is_none());
        assert!(!ring.free(PAIRS as usize));
        assert_eq!(ring.complete(6).unwrap().slot, 1);
        assert!(ring.free(PAIRS as usize));
    }

    #[test]
    fn copy_probe_rejects_full_ring_instead_of_overwriting() {
        let mut ring = Ring::default();
        assert!(!ring.free(PAIRS as usize + 1));
        for i in 0..PAIRS {
            let p = ring.reserve(7, u64::from(i));
            ring.slots.push_back(p);
        }
        assert!(!ring.free(1));
        assert!(ring.complete(6).is_none());
        assert_eq!(ring.complete(7).unwrap().slot, 0);
        assert!(ring.free(1));
        assert_eq!(ring.reserve(8, 0).slot, 0);
    }
}
