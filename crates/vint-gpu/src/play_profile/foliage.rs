//! Original-frame foliage evidence. No title pointers, CPU shadow contents or
//! synchronous GPU waits. The writer retains details only around markers.
use super::{Event, send, session};
use crate::{
    barriers::{self, Wait},
    host::HostList,
    object::This,
};
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Instant,
};
use windows::Win32::Graphics::Direct3D12::{D3D12_RANGE, ID3D12Resource};

pub(crate) fn matches(hash: &str, bytes: &[u8]) -> bool {
    // Per-object transform, not tree batch culling. Hundreds of dispatches
    // per frame crowd the actual cull and mesh evidence out of the history.
    if hash == "e30970f1727063fd" {
        return false;
    }
    matches!(
        hash,
        "55679a0547649d0b"
            | "89d08e561897d4e5"
            | "7c9a6a83826cdfac"
            | "21f7ad7863620328"
            | "1e1cb1f01cf77868"
            | "ac25246bda75ffca"
            | "adc5c689b0552cc2"
            | "64ea0f3428db6a24"
    ) || [b"Tree".as_slice(), b"Foliage", b"Imposter"]
        .iter()
        .any(|name| {
            bytes
                .windows(name.len())
                .any(|part| part.eq_ignore_ascii_case(name))
        })
}

const CAP: usize = 112;
const SLOT: usize = 2048;
const ARG_BYTES: usize = 1024;
const VIEW_BYTES: usize = 128;

#[derive(Default)]
pub(crate) struct Batch {
    buffer: Option<ID3D12Resource>,
    rows: Vec<Box<Sample>>,
}

pub(crate) struct Source {
    pub buffer: ID3D12Resource,
    pub offset: u64,
    pub bytes: u64,
    pub id: u64,
    pub slot: u32,
    pub entry: u32,
    pub stride: u32,
}
pub(crate) struct Args<'a> {
    pub buffer: &'a ID3D12Resource,
    pub offset: u64,
    pub id: u64,
    pub count: Option<(&'a ID3D12Resource, u64, u64)>,
}

pub(super) struct Sample {
    session: u64,
    at: Instant,
    frame: u64,
    shader: u64,
    key: u128,
    state: u64,
    mask: Option<u64>,
    kind: &'static str,
    outcome: &'static str,
    dims: [u32; 3],
    gpu: &'static str,
    args: Option<[u64; 2]>,
    counter: Option<[u64; 2]>,
    count: Option<u32>,
    xyz: Vec<[u32; 3]>,
    views: Vec<([u64; 5], Vec<u32>)>,
}

// Unmatched commands only need an identity when they fail.
pub(crate) struct Probe(
    Option<Box<Sample>>,
    Option<(u64, This, Option<u64>, &'static str, [u32; 3])>,
);
impl Probe {
    pub fn new(this: This, mask: Option<u64>, kind: &'static str, dims: [u32; 3]) -> Self {
        let session = session();
        if session == 0 {
            return Self(None, None);
        }
        let Some(identity) = crate::pipeline::foliage(this, false) else {
            return Self(None, Some((session, this, mask, kind, dims)));
        };
        Self::named(session, identity, mask, kind, dims)
    }
    fn named(
        session: u64,
        (shader, key, state): (u64, u128, u64),
        mask: Option<u64>,
        kind: &'static str,
        dims: [u32; 3],
    ) -> Self {
        Self(
            Some(Box::new(Sample {
                session,
                at: Instant::now(),
                frame: crate::frame::current(),
                shader,
                key,
                state,
                mask,
                kind,
                dims,
                outcome: "dropped",
                gpu: "none",
                args: None,
                counter: None,
                count: None,
                xyz: Vec::new(),
                views: Vec::new(),
            })),
            None,
        )
    }
    pub fn status(&mut self, status: &'static str) {
        if let Some((session, this, mask, kind, dims)) = self.1.take()
            && !matches!(status, "recorded" | "masked" | "split")
            && let Some(identity) = crate::pipeline::foliage(this, true)
        {
            self.0 = Self::named(session, identity, mask, kind, dims).0.take();
            self.0.as_mut().unwrap().gpu = "other_shader";
        }
        if let Some(row) = &mut self.0 {
            row.outcome = status;
        }
    }
    pub fn groups(&mut self, dims: [u32; 3]) {
        if let Some(row) = &mut self.0 {
            row.dims = dims;
        }
    }
    pub fn recorded(
        &mut self,
        list: &HostList,
        args: Option<Args<'_>>,
        views: impl FnOnce() -> Vec<Source>,
    ) {
        self.1 = None;
        let Some(row) = &mut self.0 else { return };
        row.outcome = "recorded";
        if let Some(a) = &args {
            row.args = Some([a.id, a.offset]);
            row.counter = a.count.map(|(_, at, id)| [id, at]);
            if row.dims[1] < 12 || row.dims[1] % 4 != 0 || row.dims[1] as usize > ARG_BYTES {
                row.gpu = "stride";
                return;
            }
        }
        // Reserve independent capacity for cull outputs and mesh counts.
        // Keep the argument sample even when skipping the larger view copies.
        static CULL: AtomicU64 = AtomicU64::new(0);
        static MESH: AtomicU64 = AtomicU64::new(0);
        let compute = row.kind.starts_with("compute");
        let (budget, limit) = if compute { (&CULL, 16) } else { (&MESH, 96) };
        let base = row.frame << 16;
        let Ok(previous) = budget.try_update(Relaxed, Relaxed, |v| {
            if v & !0xffff != base {
                Some(base + 1)
            } else if v & 0xffff < limit {
                Some(v + 1)
            } else {
                None
            }
        }) else {
            row.gpu = "budget";
            return;
        };
        let index = if previous & !0xffff == base {
            previous & 0xffff
        } else {
            0
        };
        let views = if compute || args.is_none() || index % 6 == row.frame % 6 {
            views()
        } else {
            Vec::new()
        };
        if args.is_none() && views.is_empty() {
            row.gpu = "no_views";
            return;
        }
        list.foliage_batch(|batch| {
            let row = self.0.as_mut().unwrap();
            if batch.rows.len() >= CAP {
                row.gpu = "list_limit";
                return;
            }
            if batch.buffer.is_none() {
                batch.buffer = crate::host::host().and_then(|h| {
                    h.read_back_buffer(crate::hostmem::Pool::Diagnostics, (CAP * SLOT) as u64)
                });
            }
            let Some(dest) = &batch.buffer else {
                row.gpu = "allocation";
                return;
            };
            let base = (batch.rows.len() * SLOT) as u64;
            barriers::wait(list, Wait::CopyBefore);
            // SAFETY: the arguments are the validated ExecuteIndirect ranges.
            // Views are cut to held shadow ranges. Disjoint destinations are
            // inside this list's allocation, kept through completion and reset.
            unsafe {
                if let Some(a) = args {
                    let [max, stride, _] = row.dims;
                    let n = max.min(ARG_BYTES as u32 / stride);
                    if n > 0 {
                        list.list.CopyBufferRegion(
                            dest,
                            base,
                            a.buffer,
                            a.offset,
                            u64::from(n * stride),
                        );
                    }
                    if let Some((buffer, offset, _)) = a.count {
                        list.list.CopyBufferRegion(
                            dest,
                            base + ARG_BYTES as u64,
                            buffer,
                            offset,
                            4,
                        );
                    }
                }
                for (i, v) in views.iter().take(6).enumerate() {
                    let bytes = v.bytes.min(VIEW_BYTES as u64) & !3;
                    debug_assert!(bytes >= 4);
                    let offset = ARG_BYTES + 4 + i * VIEW_BYTES;
                    list.list.CopyBufferRegion(
                        dest,
                        base + offset as u64,
                        &v.buffer,
                        v.offset,
                        bytes,
                    );
                    row.views.push((
                        [
                            v.slot.into(),
                            v.entry.into(),
                            v.id,
                            v.offset,
                            v.stride.into(),
                        ],
                        vec![0; bytes as usize / 4],
                    ));
                }
            }
            barriers::wait(list, Wait::CopyAfter);
            batch.rows.push(self.0.take().unwrap());
        });
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        if self.1.is_some() {
            self.status("dropped");
        }
        if let Some(row) = self.0.take() {
            send(row.session, Event::Foliage(row));
        }
    }
}

fn decode(words: &[u32], max: u32, stride: u32, count: Option<u32>) -> Vec<[u32; 3]> {
    if stride < 12 || stride % 4 != 0 {
        return Vec::new();
    }
    words
        .chunks_exact(stride as usize / 4)
        .take(max.min(count.unwrap_or(max)) as usize)
        .map(|v| [v[0], v[1], v[2]])
        .collect()
}
impl Batch {
    pub(crate) fn land(&mut self) {
        let Some(buffer) = &self.buffer else { return };
        if self.rows.is_empty() {
            return;
        }
        let range = D3D12_RANGE {
            Begin: 0,
            End: self.rows.len() * SLOT,
        };
        let mut ptr = std::ptr::null_mut();
        // SAFETY: read_backs runs after the submission fence. Only read words
        // actually copied, even when the GPU count exceeds the sampled prefix.
        unsafe {
            let ok = buffer.Map(0, Some(&range), Some(&mut ptr)).is_ok() && !ptr.is_null();
            for (i, mut row) in self.rows.drain(..).enumerate() {
                if row.session != session() {
                    continue;
                }
                row.gpu = "map_failed";
                if ok {
                    let src = ptr.cast::<u32>().add(i * SLOT / 4);
                    row.gpu = "ok";
                    if row.args.is_some() {
                        let [max, stride, _] = row.dims;
                        if row.counter.is_some() {
                            row.count = Some(*src.add(ARG_BYTES / 4));
                        }
                        let n = max.min(ARG_BYTES as u32 / stride);
                        row.xyz = decode(
                            std::slice::from_raw_parts(src, (n * stride / 4) as usize),
                            max,
                            stride,
                            row.count,
                        );
                    }
                    for (j, (_, words)) in row.views.iter_mut().enumerate() {
                        std::ptr::copy_nonoverlapping(
                            src.add((ARG_BYTES + 4 + j * VIEW_BYTES) / 4),
                            words.as_mut_ptr(),
                            words.len(),
                        );
                    }
                }
                send(row.session, Event::Foliage(row));
            }
            if ok {
                buffer.Unmap(0, Some(&D3D12_RANGE::default()));
            }
        }
    }
}

#[derive(Default)]
pub(super) struct History {
    pending: VecDeque<Box<Sample>>,
    until: Option<Instant>,
    evicted: u64,
}
impl History {
    pub(super) fn push(
        &mut self,
        row: Box<Sample>,
        start: Instant,
        out: &mut impl Write,
    ) -> io::Result<()> {
        if self.until.is_some_and(|t| row.at <= t) {
            return row.write(start, out);
        }
        while self
            .pending
            .front()
            .is_some_and(|v| row.at.saturating_duration_since(v.at).as_secs() >= 7)
        {
            self.pending.pop_front();
        }
        if self.pending.len() >= 65536 {
            self.pending.pop_front();
            self.evicted += 1;
        }
        self.pending.push_back(row);
        Ok(())
    }
    pub(super) fn mark(
        &mut self,
        at: Instant,
        start: Instant,
        out: &mut impl Write,
    ) -> io::Result<()> {
        self.until = Some(at + std::time::Duration::from_secs(2));
        writeln!(
            out,
            "{{\"type\":\"foliage_window\",\"t_us\":{},\"evicted\":{}}}",
            at.saturating_duration_since(start).as_micros(),
            std::mem::take(&mut self.evicted)
        )?;
        for row in self.pending.drain(..) {
            if at.saturating_duration_since(row.at).as_secs() < 6 {
                row.write(start, out)?;
            }
        }
        Ok(())
    }
}
impl Sample {
    fn write(&self, start: Instant, out: &mut impl Write) -> io::Result<()> {
        let t = self.at.saturating_duration_since(start).as_micros();
        write!(
            out,
            "{{\"type\":\"foliage\",\"t_us\":{t},\"frame\":{},\"shader\":\"{:016x}\",\"key\":\"{:032x}\",\"state\":{},\"mask\":{},\"kind\":\"{}\",\"outcome\":\"{}\",\"dims\":{:?},\"gpu\":\"{}\",\"args\":{},\"counter\":{},\"count\":{},\"xyz\":{:?},\"views\":[",
            self.frame,
            self.shader,
            self.key,
            self.state,
            self.mask.map_or("null".into(), |v| v.to_string()),
            self.kind,
            self.outcome,
            self.dims,
            self.gpu,
            self.args.map_or("null".into(), |v| format!("{v:?}")),
            self.counter.map_or("null".into(), |v| format!("{v:?}")),
            self.count.map_or("null".into(), |v| v.to_string()),
            self.xyz
        )?;
        for (i, (key, words)) in self.views.iter().enumerate() {
            if i != 0 {
                write!(out, ",")?;
            }
            write!(out, "[{key:?},{words:?}]")?;
        }
        writeln!(out, "]}}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn indirect_prefix_obeys_stride_count_and_maximum() {
        let words = [2, 3, 4, 99, 0, 2, 1, 98];
        assert!(decode(&words, 2, 16, Some(0)).is_empty());
        assert_eq!(decode(&words, 2, 16, Some(1)), [[2, 3, 4]]);
        assert_eq!(decode(&words, 1, 16, Some(7)), [[2, 3, 4]]);
        assert_eq!(decode(&words, 5, 16, None), [[2, 3, 4], [0, 2, 1]]);
        assert!(decode(&words, 1, 8, None).is_empty());
        assert!(matches("unknown", b"CS_Tree_BatchCull_ValidateInst"));
        assert!(matches("adc5c689b0552cc2", b""));
        assert!(!matches("unknown", b"CS_Water"));
        assert!(!matches("e30970f1727063fd", b"CS_ComputeImposterTransform"));
    }

    #[test]
    fn marker_keeps_pre_roll_and_late_completions_without_duplicates() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut history = History::default();
        let mut output = Vec::new();
        let sample = |s| {
            let mut row = Probe::named(1, (1, 2, 1), Some(0), "mesh_indirect", [3, 12, 1])
                .0
                .take()
                .unwrap();
            row.at = at(s);
            row.count = Some(0);
            row
        };
        history.push(sample(0), start, &mut output).unwrap();
        history.push(sample(3), start, &mut output).unwrap();
        assert!(output.is_empty());
        history.mark(at(7), start, &mut output).unwrap();
        history.push(sample(6), start, &mut output).unwrap();
        history.push(sample(9), start, &mut output).unwrap();
        history.mark(at(8), start, &mut output).unwrap();
        history.push(sample(11), start, &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert_eq!(text.matches("\"count\":0").count(), 3);
        assert_eq!(text.matches("\"mask\":0").count(), 3);
        assert!(!text.contains("\"t_us\":0,"));
        assert_eq!(history.pending.len(), 1);
    }
}
