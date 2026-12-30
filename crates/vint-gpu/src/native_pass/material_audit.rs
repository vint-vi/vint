//! Count opportunities for material specialization, never select a shader.
//! Sample three words from the exact t225/t226 ranges at the indirect draw,
//! behind all normal title writes. Consume only aggregate predicates at the
//! normal submission fence. This diagnostic changes the GPU workload.

use crate::{
    barriers::{self, Wait},
    descriptor::host::HostHeap,
    host::{HostList, host},
    hostmem::Pool,
};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use vint_shader::emit::ConstantView;
use windows::Win32::Graphics::Direct3D12::{D3D12_RANGE, ID3D12Resource};

const CAP: usize = 16;
const STRIDE: usize = 16;
const FLAGS: u64 = 1852;
const WEIGHTS: u64 = 472;
const COUNT: usize = super::light_records::SOURCES.len();

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) && *ON.get_or_init(|| {
        std::env::var_os("VINT_NATIVE_MATERIAL_AUDIT").is_some_and(|v| v == "1")
            && super::resolved::wants_payload()
    })
}

#[derive(Default)]
struct Counters {
    recorded: AtomicU64,
    rejected: AtomicU64,
    failed: AtomicU64,
    bins: [AtomicU64; 16],
}

static TOTAL: [Counters; COUNT] = [const {
    Counters {
        recorded: AtomicU64::new(0),
        rejected: AtomicU64::new(0),
        failed: AtomicU64::new(0),
        bins: [const { AtomicU64::new(0) }; 16],
    }
}; COUNT];

fn bin([bits, a, b]: [u32; 3]) -> usize {
    // Ordered, treating either signed zero as zero. Require a finite value.
    // Keep positive subnormals out even if the shader flushes them.
    let non_positive = |v: u32| v & 0x7fff_ffff < 0x7f80_0000 && (v == 0 || v >> 31 != 0);
    usize::from(bits & 8 != 0)
        | (usize::from(bits & 16 != 0) << 1)
        | (usize::from(!non_positive(a)) << 2)
        | (usize::from(!non_positive(b)) << 3)
}

fn indices(material: usize, views: &[ConstantView]) -> Option<[usize; 2]> {
    // The directional material visits these two descriptors in reverse.
    // Match the complete shader's packet indices and signed extents before
    // naming any bytes. Reordered or newly compacted tables are ineligible.
    const PLAN: [(u32, u32, u32); COUNT] = [
        (46, 47, 544),
        (48, 49, 544),
        (58, 59, 544),
        (50, 51, 496),
        (46, 47, 544),
        (51, 52, 544),
    ];
    let &(flags, weights, end) = PLAN.get(material)?;
    let [i, j] = if material == 5 { [1, 0] } else { [0, 1] };
    let (x, y) = (views.get(i)?, views.get(j)?);
    ((x.origin.index, x.end, y.origin.index, y.end) == (flags, 2768, weights, end))
        .then_some([i, j])
}

fn offset(
    window: (u64, u64),
    origin: u64,
    relative: u64,
    len: u64,
    buffer: (u64, u64),
) -> Option<u64> {
    let address = origin.checked_add(relative)?;
    let end = address.checked_add(len)?;
    (origin >= window.0
        && window.0 >= buffer.0
        && buffer.0 != 0
        && address.is_multiple_of(4)
        && end <= window.0.checked_add(window.1)?
        && end <= buffer.0.checked_add(buffer.1)?)
    .then(|| address - buffer.0)
}

type Source = (ID3D12Resource, u64);

fn resolve(
    heap: &HostHeap,
    material: usize,
    views: &[ConstantView],
    data: &[u32],
    roots: &[u64],
) -> Option<[Source; 2]> {
    let [x, y] = indices(material, views)?;
    let source = |i: usize, relative: u64, bytes: u64| {
        let view = views.get(i)?;
        let [slot, shift] = view
            .origin
            .resolve(*data.get(view.origin.index as usize)?)?;
        let window = heap.constant_window(slot)?;
        let start = *roots.get(i)?;
        if window.0.checked_add(u64::from(shift))? != start {
            return None;
        }
        let buffer = heap.audit_constant(slot)?;
        // SAFETY: audit_constant clones a live, list-retained raw buffer.
        let range = unsafe { (buffer.GetGPUVirtualAddress(), buffer.GetDesc().Width) };
        Some((buffer, offset(window, start, relative, bytes, range)?))
    };
    Some([source(x, FLAGS, 4)?, source(y, WEIGHTS, 8)?])
}

pub(super) fn observe(
    list: &HostList,
    heap: &HostHeap,
    material: usize,
    views: &[ConstantView],
    data: &[u32],
    roots: &[u64],
) {
    let Some(count) = TOTAL.get(material) else {
        return;
    };
    if let Some(pair) = resolve(heap, material, views, data, roots) {
        let mut done = false;
        list.material_batch(|batch| done = batch.append(list, material, pair));
        if done {
            count.recorded.fetch_add(1, Relaxed);
            return;
        }
    }
    count.rejected.fetch_add(1, Relaxed);
}

#[derive(Default)]
pub(crate) struct Batch {
    readback: Option<ID3D12Resource>,
    rows: Vec<(usize, [Source; 2])>,
}

impl Batch {
    fn append(&mut self, list: &HostList, index: usize, pair: [Source; 2]) -> bool {
        if self.rows.len() >= CAP {
            return false;
        }
        if self.readback.is_none() {
            self.readback =
                host().and_then(|h| h.read_back_buffer(Pool::Diagnostics, (CAP * STRIDE) as u64));
        }
        let Some(back) = &self.readback else {
            return false;
        };
        let base = (self.rows.len() * STRIDE) as u64;
        barriers::wait(list, Wait::CopyBefore);
        // SAFETY: resolve checked both ranges against immutable descriptor
        // windows and resource widths. Each row owns a disjoint readback
        // range and the list retains its sources through completion.
        unsafe {
            list.list
                .CopyBufferRegion(back, base, &pair[0].0, pair[0].1, 4);
            list.list
                .CopyBufferRegion(back, base + 4, &pair[1].0, pair[1].1, 8);
        }
        barriers::wait(list, Wait::CopyAfter);
        self.rows.push((index, pair));
        true
    }

    pub(crate) fn land(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        let Some(back) = &self.readback else { return };
        let range = D3D12_RANGE {
            Begin: 0,
            End: self.rows.len() * STRIDE,
        };
        let mut ptr = std::ptr::null_mut();
        // SAFETY: called on submission landing, after the producing fence.
        // Each recorded row wrote three dwords. Never read the padding.
        unsafe {
            let mapped = back.Map(0, Some(&range), Some(&mut ptr)).is_ok();
            for (row, (index, _)) in self.rows.drain(..).enumerate() {
                let counts = &TOTAL[index];
                if mapped && !ptr.is_null() {
                    let at = ptr.cast::<u8>().add(row * STRIDE).cast::<[u32; 3]>();
                    counts.bins[bin(at.read_unaligned())].fetch_add(1, Relaxed);
                } else {
                    counts.failed.fetch_add(1, Relaxed);
                }
            }
            if mapped {
                back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            }
        }
    }
}

pub(super) fn report() {
    if enabled() {
        for (shader, count) in super::light_records::SOURCES.iter().zip(&TOTAL) {
            let bins: [u64; 16] = std::array::from_fn(|i| count.bins[i].load(Relaxed));
            tracing::info!(
                shader = &shader[..16],
                recorded = count.recorded.load(Relaxed),
                rejected = count.rejected.load(Relaxed),
                failed = count.failed.load(Relaxed),
                landed = bins.iter().sum::<u64>(),
                eligible = bins[0] + bins[2],
                ?bins,
                "native material predicates"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_audit_exact_range_and_predicates() {
        let resource = (0x10000, 0x4000);
        let window = (0x10200, 0xa00);
        assert_eq!(offset(window, 0x104c0, FLAGS, 4, resource), Some(0xbfc));
        for root in [0, 0x101f0, 0x104c1, 0x104cc, 0x20000, u64::MAX] {
            assert_eq!(offset(window, root, FLAGS, 4, resource), None);
        }
        assert_eq!(offset(window, 0x104c0, FLAGS, 4, (0x10000, 0xbfc)), None);
        assert_eq!(bin([0, 0, 0x80000000]), 0);
        assert_eq!(bin([16, 0x80000001, 0xbf800000]), 2);
        assert_eq!(bin([8, 1, 0]), 5);
        assert_eq!(bin([24, 0, 0x7fc00000]), 11);
        assert_eq!(bin([24, 0x7f800000, 0xff800000]), 15);
    }

    #[test]
    #[ignore = "requires D3D12, VINT_NATIVE_RESOLVED=7 and VINT_NATIVE_MATERIAL_AUDIT=1"]
    fn material_audit_device_replay() -> anyhow::Result<()> {
        use anyhow::{Context, ensure};
        ensure!(enabled(), "enable material audit with Direct reads");
        let h = host().context("D3D12 adapter")?;
        let heap = HostHeap::new(false, 256).context("view heap")?;
        let slot = heap.dynamic(2).context("two list slots")?;
        let list = h.new_list()?;
        let (upload, dst) = h.upload_buffer(Pool::Upload, 8192).context("GPU data")?;
        let mut bytes = [0u32; 2048];
        let va = unsafe { upload.GetGPUVirtualAddress() };
        // An inline origin at byte 128 in a subview, plus a distinct
        // non-inline SRV at 4096. Distractors catch a missing adjustment.
        bytes[FLAGS as usize / 4] = 8;
        bytes[(256 + FLAGS as usize) / 4] = 8;
        bytes[(256 + 128 + FLAGS as usize) / 4] = 16;
        bytes[(4096 + WEIGHTS as usize) / 4] = (-1.0f32).to_bits();
        bytes[(4096 + WEIGHTS as usize) / 4 + 1] = 1.0f32.to_bits();
        // SAFETY: the upload holds exactly these bytes and lives to execution.
        unsafe {
            dst.cast::<u32>()
                .copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
            upload.Unmap(0, None);
        }
        ensure!(heap.constant_at(slot, &upload, 256, 3072));
        ensure!(heap.constant_at(slot + 1, &upload, 4096, 544));
        let view = |index, end| ConstantView {
            origin: vint_shader::emit::ResolvedOrigin {
                index,
                inline_slot: slot,
                limit: slot + 1,
            },
            end,
        };
        let views = [view(46, 2768), view(47, 544)];
        let mut packet = [0; 48];
        packet[46] = 0x80000008;
        packet[47] = slot + 1;
        let roots = [va + 256 + 128, va + 4096];
        ensure!(resolve(&heap, 0, &views, &packet, &[va, roots[1]]).is_none());
        let count = &TOTAL[0];
        let before = count.bins[10].load(Relaxed);
        observe(&list, &heap, 0, &views, &packet, &roots);
        list.close();
        h.execute(&[&list]);
        // SAFETY: synchronous completion makes the device status observable.
        unsafe {
            h.device.GetDeviceRemovedReason()?;
        }
        ensure!(
            count.bins[10].load(Relaxed) == before + 1,
            "expected flag 16 and positive second coefficient"
        );
        heap.make_null(slot);
        ensure!(resolve(&heap, 0, &views, &packet, &roots).is_none());
        ensure!(heap.audit_constant(slot).is_none());
        heap.release(slot, 2);
        ensure!(heap.audit_constant(slot + 1).is_none());
        Ok(())
    }

    #[test]
    fn material_audit_rejects_unexpected_order_or_end() {
        let make = |index, end| ConstantView {
            origin: vint_shader::emit::ResolvedOrigin {
                index,
                inline_slot: 10,
                limit: 50,
            },
            end,
        };
        let mut ordinary = [make(46, 2768), make(47, 544)];
        assert_eq!(indices(0, &ordinary), Some([0, 1]));
        ordinary[1].end = 480;
        assert_eq!(indices(0, &ordinary), None);
        let mut reversed = [make(52, 544), make(51, 2768)];
        assert_eq!(indices(5, &reversed), Some([1, 0]));
        reversed.swap(0, 1);
        assert_eq!(indices(5, &reversed), None);
        assert_eq!(indices(5, &[]), None);
    }
}
