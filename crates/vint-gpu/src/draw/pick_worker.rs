//! Bench trial for the CPU indexes of the indexed buffer pass.
//!
//! The recorder still resolves every descriptor, in the original order.
//! Only already-resolved values move to a helper. The helper owns the
//! per-heap indexes exclusively until the recorder joins it, under the
//! same HEAP_PICKS exclusion as a serial pass. It never dereferences a
//! title pointer, touches the list, writes a descriptor or issues GPU work.
//! The two sides can overlap without locks on the individual trees.

use super::{Picked, Picks};
use std::sync::{OnceLock, mpsc};

const BATCH: usize = 32;

fn selected(value: Option<&str>) -> bool {
    value == Some("1")
}

fn eligible(slots: usize, full: bool, detailed: bool) -> bool {
    // Leave tiny passes, full rebuilds and the per-step probe alone.
    !full && !detailed && (256..=8192).contains(&slots)
}

type Updates = Vec<(u32, Option<Picked>)>;

struct Job {
    state: Box<Picks>,
    updates: mpsc::Receiver<Updates>,
    returned: mpsc::Sender<Box<Picks>>,
}

impl Job {
    fn run(mut self) {
        for chunk in self.updates {
            for (index, record) in chunk {
                // Keep the old slot alive until after its replacement. It
                // may go later than in the serial loop, never earlier.
                let _old = self.state.take(index);
                if let Some(record) = record {
                    self.state.put(index, record);
                }
            }
        }
        self.state.publish();
        // A recorder that unwound no longer needs these private indexes.
        let _ = self.returned.send(self.state);
    }
}

fn worker() -> Option<&'static mpsc::Sender<Job>> {
    static WORKER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Job>();
            let started = std::thread::Builder::new()
                .name("Vint buffer views".into())
                .spawn(move || {
                    crate::host::frame_thread();
                    for job in rx {
                        job.run();
                    }
                });
            match started {
                Ok(_) => Some(tx),
                Err(error) => {
                    tracing::warn!(%error, "buffer view index worker unavailable");
                    None
                }
            }
        })
        .as_ref()
}

pub(super) struct Pipe {
    updates: mpsc::Sender<Updates>,
    returned: mpsc::Receiver<Box<Picks>>,
    chunk: Updates,
}

impl Pipe {
    pub(super) fn begin(
        picks: &mut Picks,
        slots: usize,
        full: bool,
        detailed: bool,
    ) -> Option<Self> {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        if !eligible(slots, full, detailed)
            || !*ENABLED.get_or_init(|| {
                let enabled = selected(std::env::var("VINT_PIPELINED_PICKS").ok().as_deref());
                if enabled {
                    tracing::info!("VINT_PIPELINED_PICKS=1 requested for incremental buffer views");
                }
                enabled
            })
        {
            return None;
        }
        Self::send_to(worker()?, picks)
    }

    fn send_to(tx: &mpsc::Sender<Job>, picks: &mut Picks) -> Option<Self> {
        // At most one live pass, bounded by eligible(). Never block the
        // recorder on channel capacity while resolving a descriptor.
        let (updates, rx) = mpsc::channel();
        let (ret, returned) = mpsc::channel();
        let job = Job {
            state: Box::new(std::mem::take(picks)),
            updates: rx,
            returned: ret,
        };
        if let Err(err) = tx.send(job) {
            *picks = *err.0.state;
            return None;
        }
        Some(Self {
            updates,
            returned,
            chunk: Vec::with_capacity(BATCH),
        })
    }

    pub(super) fn push(&mut self, index: u32, record: Option<Picked>) {
        self.chunk.push((index, record));
        if self.chunk.len() == BATCH {
            let ready = std::mem::replace(&mut self.chunk, Vec::with_capacity(BATCH));
            self.updates
                .send(ready)
                .expect("buffer view index worker stopped mid-pass");
        }
    }

    pub(super) fn finish(self, picks: &mut Picks) {
        if !self.chunk.is_empty() {
            self.updates
                .send(self.chunk)
                .expect("buffer view index worker stopped mid-pass");
        }
        drop(self.updates);
        // A loss after handoff must not publish a partial result.
        *picks = *self
            .returned
            .recv()
            .expect("missing complete buffer view index");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn item(slot: u32, index: u32) -> Picked {
        let start = (slot % 71) as u64 * 64;
        Picked {
            watch: (start, start + if index & 1 == 0 { 128 } else { 131072 }),
            entry: (index % 5 != 0).then_some(index % 47),
            copy: None,
        }
    }

    fn assert_equivalent(a: &mut Picks, b: &mut Picks) {
        assert_eq!((a.passes, a.seq, a.ended), (b.passes, b.seq, b.ended));
        assert_eq!(a.by_entry, b.by_entry);
        assert_eq!(a.by_watch, b.by_watch);
        assert_eq!(a.big_watch, b.big_watch);
        assert_eq!(a.slots.len(), b.slots.len());
        assert_eq!(a.spans.len(), b.spans.len());
        for (slot, record) in &a.slots {
            assert!(record.same(&b.slots[slot]));
        }
        for (key, span) in &a.spans {
            let other = &b.spans[key];
            assert!(Arc::ptr_eq(&span.shadow, &other.shadow));
            assert_eq!(span.from, other.from);
            assert_eq!(span.to, other.to);
        }
        let (p, q) = (a.publish(), b.publish());
        assert_eq!(p.owned.keys(), q.owned.keys());
        assert_eq!(p.owned.span_bytes(), q.owned.span_bytes());
        let ranges = |x: &super::super::PublishedSpans| {
            let mut spans: Vec<_> = x
                .unowned
                .iter()
                .map(|(s, a, b)| (Arc::as_ptr(s) as usize, *a, *b))
                .collect();
            spans.sort_unstable();
            spans
        };
        assert_eq!(ranges(&p), ranges(&q));
    }

    #[test]
    fn policy_requires_explicit_enable_and_incremental_work() {
        for value in [None, Some("0"), Some("typo"), Some("yes")] {
            assert!(!selected(value));
        }
        assert!(selected(Some("1")));
        assert!(eligible(1600, false, false));
        assert!(!eligible(2, false, false));
        assert!(!eligible(1600, true, false));
        assert!(!eligible(1600, false, true));
        assert!(!eligible(81000, false, false));
    }

    #[test]
    fn several_passes_match_serial_for_retired_changed_and_empty_slots() {
        let mut actual = Picks {
            passes: 18,
            seq: 17,
            ended: 16,
            ..Default::default()
        };
        let mut expected = Picks {
            passes: 18,
            seq: 17,
            ended: 16,
            ..Default::default()
        };
        for n in [
            BATCH * 3 + 5,
            BATCH,
            BATCH * 2,
            0,
            1,
            BATCH - 1,
            BATCH + 1,
            820,
        ] {
            let mut worker = Pipe::send_to(worker().unwrap(), &mut actual).unwrap();
            for i in 0..n as u32 {
                let slot = i % 123;
                let make = || ((i + n as u32) % 7 != 0).then(|| item(slot, i + n as u32));
                let _old = expected.take(slot);
                if let Some(p) = make() {
                    expected.put(slot, p);
                }
                worker.push(slot, make());
            }
            worker.finish(&mut actual);
            assert!(actual.published.is_some());
            assert_equivalent(&mut actual, &mut expected);
        }
    }

    #[test]
    fn no_worker_preserves_input_for_serial_pass() {
        let (tx, rx) = std::sync::mpsc::channel();
        drop(rx);
        let mut picks = Picks::default();
        picks.put(75, item(75, 29));
        assert!(Pipe::send_to(&tx, &mut picks).is_none());
        assert!(picks.slots[&75].same(&item(75, 29)));
    }

    #[test]
    fn caller_can_abandon_one_pass_without_wedging_the_worker() {
        let mut picks = Picks::default();
        let mut a = Pipe::send_to(worker().unwrap(), &mut picks).unwrap();
        for i in 0..(BATCH as u32 + 4) {
            a.push(i, Some(item(i, 4)));
        }
        drop(a);
        let mut b = Pipe::send_to(worker().unwrap(), &mut picks).unwrap();
        b.push(2, Some(item(2, 5)));
        b.finish(&mut picks);
        assert_eq!(picks.slots.len(), 1);
        assert!(picks.slots[&2].same(&item(2, 5)));
    }

    #[test]
    #[ignore = "requires a D3D12 adapter and a private test cache"]
    fn pick_worker_device_replay() {
        use crate::{host, hostmem::Pool, shadow::Shadow};
        // Distinct shadows of the same D3D12 object. The backing isn't an
        // identity, nor are the title coordinates. Never submit a list.
        let resource = host::host()
            .unwrap()
            .uav_buffer(Pool::Diagnostics, 65536)
            .unwrap();
        let make = |owned| Arc::new(Shadow::test_pick_copy(resource.clone(), owned));
        let mut serial = Picks::default();
        let mut stream = Picks::default();
        let copies: Vec<_> = (0..6200).map(|i| make(i % 101 != 0)).collect();
        let view = |slot: u32, seed: usize| {
            let id = (slot as usize + seed) % copies.len();
            let from = (slot as u64 % 64) * 256;
            Picked {
                copy: Some((copies[id].clone(), from, from + 512)),
                entry: Some(slot % 17011),
                watch: (from, from + 512),
            }
        };
        for slot in 0..81000 {
            serial.put(slot, view(slot, 0));
            stream.put(slot, view(slot, 0));
        }
        assert_equivalent(&mut serial, &mut stream);
        let witness = make(true);
        let weak = Arc::downgrade(&witness);
        let mut probe = view(81000, 1);
        probe.copy = Some((witness, 0, 65536));
        stream.put(81000, probe);
        let old = stream.publish();
        let mut first = Pipe::send_to(worker().unwrap(), &mut stream).unwrap();
        first.push(81000, None);
        first.finish(&mut stream);
        assert_equivalent(&mut serial, &mut stream);
        assert!(weak.upgrade().is_some());
        drop(old);
        assert!(weak.upgrade().is_none());
        // Cover duplicate spans, retirements, live replacements, an
        // unchanged pass and batches whose final chunk is partial.
        let mut seed = 1729u64;
        for n in [257, 1627, 2176, 630, 4096, 1600, 1, 0, 8192] {
            let mut slots: Vec<_> = (0..n)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (seed % 81000) as u32
                })
                .collect();
            slots.sort_unstable();
            slots.dedup();
            let mut pipe = Pipe::send_to(worker().unwrap(), &mut stream).unwrap();
            for slot in slots {
                let next =
                    || (slot % 7 != 0).then(|| view(slot, if slot % 3 == 0 { 0 } else { n }));
                let _old = serial.take(slot);
                if let Some(v) = next() {
                    serial.put(slot, v);
                }
                pipe.push(slot, next());
            }
            pipe.finish(&mut stream);
            assert_equivalent(&mut serial, &mut stream);
        }
        println!(
            "verified 81000 slots, 6200 shadow identities, mixed ranges, releases and old batch lifetime"
        );
    }
}
