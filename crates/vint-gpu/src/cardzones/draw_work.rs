//! Sample non-lighting draws and dispatches on the existing timestamp boundaries,
//! or measure each bracketed lighting command in a separate run.
//! A query covers a stretch, possibly including several indirect draws.
//! The list owns both the queries and their results through GPU completion.
use super::{DRAWS, OnceLock, lighting};
use std::hash::{BuildHasher, RandomState};
use windows::Win32::Graphics::Direct3D12::*;

const STEP: usize = 16;
type Counts = D3D12_QUERY_DATA_PIPELINE_STATISTICS1;
const KIND: D3D12_QUERY_TYPE = D3D12_QUERY_TYPE_PIPELINE_STATISTICS1;

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        super::profiling() && std::env::var_os("VINT_DRAW_WORK").is_some_and(|s| s == "1")
    })
}

fn supported(device: &ID3D12Device) -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let mut caps = D3D12_FEATURE_DATA_D3D12_OPTIONS9::default();
        // SAFETY: feature query writes to its matching structure.
        let ok = unsafe {
            device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS9,
                    (&raw mut caps).cast(),
                    size_of_val(&caps) as u32,
                )
                .is_ok()
        } && caps.MeshShaderPipelineStatsSupported.as_bool();
        tracing::info!(
            supported = ok,
            stride = if lighting::counts() { 1 } else { STEP },
            "pipeline statistics"
        );
        ok
    })
}

struct Queries {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    mapped: *const Counts,
    capacity: usize,
}

impl Queries {
    fn new() -> Option<Self> {
        let host = crate::host::host()?;
        if !supported(&host.device) {
            return None;
        }
        // Every lighting command has an opening and a closing mark. Even
        // if the final close overflows, its query still fits this budget.
        let capacity = super::limit().div_ceil(if lighting::counts() { 2 } else { STEP });
        let mut heap = None;
        let mut mapped = std::ptr::null_mut();
        let back = host.read_back_buffer(
            crate::hostmem::Pool::Diagnostics,
            (capacity * size_of::<Counts>()) as u64,
        )?;
        // SAFETY: private heap and readback buffer with exactly one slot per
        // possible sample. No reads until the list's completion fence.
        unsafe {
            host.device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS1,
                        Count: capacity as u32,
                        NodeMask: 0,
                    },
                    &mut heap,
                )
                .ok()?;
            back.Map(0, None, Some(&mut mapped)).ok()?;
        }
        Some(Self {
            heap: heap?,
            back,
            mapped: mapped.cast(),
            capacity,
        })
    }
}

fn eligible(scope: Option<&str>, name: &str) -> bool {
    (name.starts_with(DRAWS) || name.starts_with("compute "))
        && !matches!(scope, Some("phase 1" | "phase 1: lighting"))
}

/// One random starting residue per list recording. Never restart at zero
/// for every short list or a repeated first pipeline dominates the sample.
#[derive(Default)]
pub(super) struct Probe {
    queries: Option<Queries>,
    marks: Vec<u32>,
    next: usize,
    active: bool,
}

impl Probe {
    pub(super) fn reset(&mut self) {
        self.active = false;
        self.marks.clear();
        self.next = RandomState::new().hash_one(()) as usize % STEP;
    }

    fn take(&mut self) -> bool {
        if self.next == 0 {
            self.next = STEP - 1;
            true
        } else {
            self.next -= 1;
            false
        }
    }

    pub(super) fn end(&mut self, list: &ID3D12GraphicsCommandList) {
        if std::mem::take(&mut self.active) {
            let queries = self.queries.as_ref().unwrap();
            // SAFETY: only an open query on this list can set active.
            unsafe { list.EndQuery(&queries.heap, KIND, (self.marks.len() - 1) as u32) };
        }
    }

    pub(super) fn begin(
        probe: &mut Option<Box<Self>>,
        list: &ID3D12GraphicsCommandList,
        scope: Option<&str>,
        name: &str,
        at: u32,
    ) {
        let count_all = lighting::counts();
        if count_all {
            if !lighting::count_command(scope, name) {
                return;
            }
        } else if !enabled() || !eligible(scope, name) {
            return;
        }
        let p = probe.get_or_insert_with(|| {
            let mut p = Box::<Self>::default();
            p.reset();
            p
        });
        if !count_all && !p.take() {
            return;
        }
        p.open(list, at);
    }

    fn open(&mut self, list: &ID3D12GraphicsCommandList, at: u32) {
        if self.queries.is_none() {
            // SAFETY: query the actual host command list, not the guest kind.
            if unsafe { list.GetType() } == D3D12_COMMAND_LIST_TYPE_DIRECT {
                self.queries = Queries::new();
            }
        }
        let Some(q) = self
            .queries
            .as_ref()
            .filter(|q| self.marks.len() < q.capacity)
        else {
            crate::gpu_profile::lost();
            return;
        };
        let index = self.marks.len() as u32;
        self.marks.push(at);
        // SAFETY: the last boundary ended any preceding query. Each dense
        // query index is reserved once per recording on a direct list.
        unsafe { list.BeginQuery(&q.heap, KIND, index) };
        self.active = true;
    }

    pub(super) fn resolve(&self, list: &ID3D12GraphicsCommandList) {
        if !self.marks.is_empty() {
            assert!(!self.active);
            let q = self.queries.as_ref().unwrap();
            // SAFETY: only the dense prefix of completed queries, into
            // this list's bounded COPY_DEST readback, after its last stamp.
            unsafe { list.ResolveQueryData(&q.heap, KIND, 0, self.marks.len() as u32, &q.back, 0) };
        }
    }

    /// Called by landed_on after the submission's fence and before reuse.
    pub(super) fn landed(&self, sid: u64, start: u64) {
        for (index, &mark) in self.marks.iter().enumerate() {
            let q = self.queries.as_ref().unwrap();
            // SAFETY: after the fence, within the resolved prefix of the
            // persistently mapped resource owned by this recording.
            let c = unsafe { &*q.mapped.add(index) };
            if lighting::counts() {
                crate::gpu_profile::extended(
                    "L",
                    &[
                        sid,
                        start,
                        mark.into(),
                        c.CSInvocations,
                        c.PSInvocations,
                        c.VSInvocations,
                        c.IAPrimitives,
                        c.MSInvocations,
                    ],
                );
                continue;
            }
            crate::gpu_profile::draw_work([
                sid,
                start,
                mark.into(),
                c.PSInvocations,
                c.VSInvocations,
                c.IAPrimitives,
                c.MSInvocations,
                c.MSPrimitives,
                c.CInvocations,
                c.CPrimitives,
                c.CSInvocations,
            ]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_budget_covers_every_residue_and_short_list() {
        for n in [1, 15, 16, 17, 255, 4095] {
            let mut hits = vec![0; n];
            for offset in 0..STEP {
                let mut p = Probe {
                    next: offset,
                    ..Default::default()
                };
                let mut count = 0;
                for h in &mut hits {
                    if p.take() {
                        *h += 1;
                        count += 1;
                    }
                }
                assert!(count <= n.div_ceil(STEP));
            }
            assert!(hits.iter().all(|&x| x == 1));
        }
    }

    #[test]
    fn only_non_lighting_graphics_counts() {
        assert!(eligible(None, "draws: mesh m + pixel p"));
        assert!(eligible(Some("phase 11"), "draws: vertex v"));
        assert!(!eligible(Some("phase 1: lighting"), "draws: mesh m"));
        assert!(!eligible(Some("phase 1"), "draws: vertex v"));
        assert!(eligible(None, "compute c"));
        assert!(!eligible(Some("phase 1"), "compute c"));
        assert!(!eligible(None, "title: barriers"));
    }

    #[test]
    #[ignore = "standalone D3D12 device with pipeline statistics1"]
    fn direct_list_statistics_replay() {
        use crate::{host, hostmem::Pool, indirect};
        let host = host::host().expect("D3D12 device");
        let (input, data) = host.upload_buffer(Pool::Upload, 12).unwrap();
        // SAFETY: one uint3 in a 12-byte upload, immutable until completion.
        unsafe {
            data.cast::<[u32; 3]>().write([1, 1, 1]);
            input.Unmap(0, None);
        }
        let list = host.new_list().unwrap();
        let mut probe = Probe::default();
        for iteration in 0..2 {
            if iteration != 0 {
                list.reset();
            }
            probe.reset();
            for n in 0..3 {
                probe.open(&list.list, n * 16);
                assert!(probe.active);
                for _ in 0..(n + iteration) {
                    indirect::bound_split(&list, (&input, 0)).unwrap();
                }
                probe.end(&list.list);
            }
            probe.resolve(&list.list);
            list.close();
            host.execute(&[&list]);
            let q = probe.queries.as_ref().unwrap();
            // SAFETY: synchronous execute, three resolved query records.
            unsafe {
                host.device.GetDeviceRemovedReason().unwrap();
                for n in 0..3 {
                    let c = &*q.mapped.add(n);
                    assert_eq!(c.CSInvocations, 64 * (n as u64 + u64::from(iteration)));
                    assert_eq!(
                        (c.VSInvocations, c.PSInvocations, c.MSInvocations),
                        (0, 0, 0)
                    );
                }
            }
        }
    }
}
