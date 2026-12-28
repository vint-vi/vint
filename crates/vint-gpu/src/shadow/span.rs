//! Reduce CPU writes to upload heaps for large, CPU-owned buffer objects.
//! Write watch proposes a range. Optional full-write comparisons use
//! bounded CPU snapshots. Never read write-combined memory.
//! The caller serialises sampling and enqueueing under OWNED_SENDS.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock, Weak};

const PAGE: usize = 4096;
const LIMIT: usize = 128 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Full,
    ConsolePages,
    KernelPages,
}

fn requested(value: Option<&std::ffi::OsStr>) -> Mode {
    // A missing setting covers the CLI and launchers from earlier releases.
    // Treat any unrecognised explicit value conservatively.
    match value {
        None => Mode::ConsolePages,
        Some(s) if s == "1" => Mode::ConsolePages,
        Some(s) if s == "2" => Mode::KernelPages,
        _ => Mode::Full,
    }
}

pub(crate) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| requested(std::env::var_os("VINT_UPLOAD_SPANS").as_deref()))
}

pub(crate) fn enabled() -> bool {
    mode() != Mode::Full
}

pub(super) fn sample(size: usize) -> bool {
    (128 << 10..=4 << 20).contains(&size)
}

/// Stage just the requested bytes at the front of the upload piece. A
/// failed partial read must retry the normal whole-object read, including
/// its all-zero fallback, and force a full transfer next time.
pub(crate) fn stage(
    into: &mut [u8],
    range: Range<usize>,
    mut read: impl FnMut(usize, &mut [u8]) -> bool,
) -> (Range<usize>, bool) {
    if read(range.start, &mut into[..range.len()]) {
        return (range, true);
    }
    if range.len() == into.len() || !read(0, into) {
        into.fill(0);
    }
    (0..into.len(), false)
}

pub(crate) struct Samples<T> {
    previous: HashMap<usize, (Weak<T>, Box<[u8]>)>,
    bytes: usize,
    scratch: Vec<u8>,
}

impl<T> Samples<T> {
    pub(crate) fn new() -> Self {
        Self {
            previous: HashMap::new(),
            bytes: 0,
            scratch: Vec::new(),
        }
    }

    /// Only compare large full rewrites. If write watch already found a
    /// smaller interval, keep its fast path and forget the previous image.
    /// A fresh generation, failed read or unknown journal must never trim.
    pub(crate) fn rewrite(
        &mut self,
        copy: &Arc<T>,
        into: &mut [u8],
        proposed: Range<usize>,
        tracked: bool,
        mut read: impl FnMut(usize, &mut [u8]) -> bool,
    ) -> (Range<usize>, bool) {
        const CAP: usize = 32 << 20;
        let key = Arc::as_ptr(copy) as usize;
        let n = into.len();
        if n < 1 << 20 || n > 4 << 20 || proposed.len() != n || !tracked {
            if let Some((_, old)) = self.previous.remove(&key) {
                self.bytes -= old.len();
            }
            return stage(into, proposed, read);
        }
        if !self.previous.contains_key(&key) && self.bytes + n > CAP {
            self.previous.retain(|_, (id, bytes)| {
                if id.strong_count() > 0 {
                    return true;
                }
                self.bytes -= bytes.len();
                false
            });
            if self.bytes + n > CAP {
                return stage(into, proposed, read);
            }
        }
        if n > self.scratch.len() {
            self.scratch.reserve_exact(n - self.scratch.len());
            self.scratch.resize(n, 0);
        }
        if !read(0, &mut self.scratch[..n]) {
            if let Some((_, old)) = self.previous.remove(&key) {
                self.bytes -= old.len();
            }
            into.fill(0);
            return (0..n, false);
        }
        let data = &self.scratch[..n];
        let range = if let Some((_, old)) = self.previous.get_mut(&key) {
            // Shadow length is immutable. Compare exactly, never by a digest.
            assert_eq!(old.len(), n);
            let changed = changed_edges(old, data);
            if changed.is_empty() {
                0..PAGE
            } else {
                old[changed.clone()].copy_from_slice(&data[changed.clone()]);
                changed
            }
        } else {
            self.previous
                .insert(key, (Arc::downgrade(copy), data.into()));
            self.bytes += n;
            0..n
        };
        into[..range.len()].copy_from_slice(&data[range.clone()]);
        (range, true)
    }

    /// The weak reference reserves this identity without keeping the
    /// resource alive. First use, a length change, a failed read or the
    /// memory cap all fall back to sending the full object.
    pub(crate) fn stage(
        &mut self,
        copy: &Arc<T>,
        into: &mut [u8],
        proposed: Range<usize>,
        read: impl FnOnce(&mut [u8]) -> bool,
    ) -> (Range<usize>, Changes) {
        let key = Arc::as_ptr(copy) as usize;
        let len = into.len();
        if self.scratch.len() < len {
            self.scratch.reserve_exact(len - self.scratch.len());
            self.scratch.resize(len, 0);
        }
        let data = &mut self.scratch[..len];
        let mut changes = Changes::full(len);
        let ok = read(data);
        if !ok {
            // Match the ordinary upload fallback, including partial reads.
            data.fill(0);
            if let Some((_, old)) = self.previous.remove(&key) {
                self.bytes -= old.len();
            }
        } else if let Some((_, old)) = self.previous.get_mut(&key)
            && old.len() == len
        {
            changes = compare(old, data);
            // Sample pages are relative to the object. Kernel pages are
            // absolute, so check the exact omitted bytes on both edges.
            changes.missed = old[..proposed.start] != data[..proposed.start]
                || old[proposed.end..] != data[proposed.end..];
            let span = changes.span.clone();
            old[span.clone()].copy_from_slice(&data[span]);
        } else {
            if let Some((_, old)) = self.previous.remove(&key) {
                self.bytes -= old.len();
            }
            if self.bytes + len > LIMIT {
                self.previous.retain(|_, (id, bytes)| {
                    if id.strong_count() != 0 {
                        return true;
                    }
                    self.bytes -= bytes.len();
                    false
                });
            }
            if self.bytes + len <= LIMIT {
                self.previous.insert(
                    key,
                    (Arc::downgrade(copy), data.to_vec().into_boxed_slice()),
                );
                self.bytes += len;
            }
        }
        debug_assert!(changes.matched || changes.span == (0..len));
        changes.read_ok = ok;
        let sent = if changes.matched && !changes.missed {
            proposed
        } else {
            0..len
        };
        into[..sent.len()].copy_from_slice(&data[sent.clone()]);
        (sent, changes)
    }
}

/// Only the two edges matter for one contiguous copy. Stop comparing
/// once both ends are known, including any partial page at the end.
fn changed_edges(old: &[u8], data: &[u8]) -> Range<usize> {
    let mut pages = old.chunks(PAGE).zip(data.chunks(PAGE)).enumerate();
    let Some((first, _)) = pages.find(|(_, (a, b))| a != b) else {
        return 0..0;
    };
    let last = pages.rfind(|(_, (a, b))| a != b).map_or(first, |(i, _)| i);
    first * PAGE..((last + 1) * PAGE).min(data.len())
}

pub(crate) struct Changes {
    pub(super) missed: bool,
    pub(super) read_ok: bool,
    matched: bool,
    dirty: usize,
    span: Range<usize>,
    runs: usize,
}

impl Changes {
    fn full(len: usize) -> Self {
        Self {
            missed: false,
            read_ok: false,
            matched: false,
            dirty: len,
            span: 0..len,
            runs: 1,
        }
    }

    #[cfg(any(test, feature = "bench"))]
    pub(super) fn fields(&self) -> [u64; 4] {
        [
            self.matched as u64,
            self.dirty as u64,
            self.span.len() as u64,
            self.runs as u64,
        ]
    }
}

/// Changed pages, their enclosing range and the number of disjoint runs.
/// Equality is exact, including the last partial page.
fn compare(previous: &[u8], data: &[u8]) -> Changes {
    debug_assert_eq!(previous.len(), data.len());
    let mut c = Changes {
        missed: false,
        read_ok: true,
        matched: true,
        dirty: 0,
        span: 0..0,
        runs: 0,
    };
    for (i, (a, b)) in previous.chunks(PAGE).zip(data.chunks(PAGE)).enumerate() {
        if a == b {
            continue;
        }
        let start = i * PAGE;
        if c.dirty == 0 {
            c.span.start = start;
        }
        if c.dirty == 0 || start != c.span.end {
            c.runs += 1;
        }
        c.dirty += b.len();
        c.span.end = start + b.len();
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_on_with_full_upload_override() {
        assert_eq!(requested(None), Mode::ConsolePages);
        assert_eq!(requested(Some("1".as_ref())), Mode::ConsolePages);
        assert_eq!(requested(Some("2".as_ref())), Mode::KernelPages);
        assert_eq!(requested(Some("0".as_ref())), Mode::Full);
        assert_eq!(requested(Some("unknown".as_ref())), Mode::Full);
    }

    #[test]
    fn full_rewrites_keep_exact_edges_and_forget_invalid_images() {
        let len = (1 << 20) + 7;
        let copy = Arc::new(());
        let mut samples = Samples::new();
        let mut data = vec![7; len];
        let mut device = vec![0; len];
        let mut staging = vec![0; len];
        for i in 0..20 {
            let mut proposed = 0..len;
            match i {
                2 => data[len - 1] ^= 1,
                3 => {
                    data[3 * PAGE] ^= 1;
                    data[6 * PAGE + 2] ^= 1;
                }
                4 => {
                    data[48] ^= 1;
                    proposed = 17..90;
                }
                6 => data[20] ^= 1,
                8 => data.fill(0),
                _ => {}
            }
            let (sent, ok) = samples.rewrite(&copy, &mut staging, proposed, i != 6, |at, dst| {
                dst.copy_from_slice(&data[at..at + dst.len()]);
                i != 8
            });
            assert_eq!(ok, i != 8);
            assert_eq!(
                sent,
                match i {
                    0 | 5..=9 => 0..len,
                    2 => len - 7..len,
                    3 => 3 * PAGE..7 * PAGE,
                    4 => 17..90,
                    _ => 0..PAGE,
                }
            );
            device[sent.clone()].copy_from_slice(&staging[..sent.len()]);
            assert_eq!(device, data);
        }
        assert_eq!(Arc::strong_count(&copy), 1);
        drop(copy);
        let (sent, _) = samples.rewrite(&Arc::new(()), &mut staging, 0..len, true, |_, dst| {
            dst.copy_from_slice(&data);
            true
        });
        assert_eq!(sent, 0..len);
    }

    #[test]
    fn full_rewrite_cache_falls_back_at_capacity_and_collects_dead_owners() {
        let mut copies: Vec<_> = (0..9).map(Arc::new).collect();
        let len = 4 << 20;
        let mut staging = vec![0; len];
        let mut samples = Samples::new();
        for c in &copies {
            for pass in 0..2 {
                let (sent, _) = samples.rewrite(c, &mut staging, 0..len, true, |_, dst| {
                    dst.fill(42);
                    true
                });
                assert_eq!(sent.len(), if **c == 8 || pass == 0 { len } else { PAGE });
                assert!(samples.bytes <= 32 << 20);
            }
        }
        copies.drain(..8);
        samples.rewrite(&copies[0], &mut staging, 0..len, true, |_, dst| {
            dst.fill(1);
            true
        });
        assert_eq!(samples.bytes, len);
    }

    #[test]
    fn changed_pages_include_disjoint_ranges_and_a_partial_tail() {
        let mut a = vec![0; 4 * PAGE + 17];
        let b = a.clone();
        assert_eq!(compare(&a, &b).fields(), [1, 0, 0, 0]);
        a[PAGE + 1] = 3;
        a[2 * PAGE] = 4;
        assert_eq!(compare(&a, &b).span, PAGE..PAGE * 3);
        a[4 * PAGE + 16] = 1;
        assert_eq!(compare(&a, &b).fields(), [1, 8209, 12305, 2]);
        a[0] = 9;
        assert_eq!(compare(&a, &b).span, 0..a.len());
        assert!(!sample(131071));
        assert!(sample(131072));
        assert!(sample(4194304));
        assert!(!sample(4194305));
    }

    #[test]
    fn one_read_and_one_nonempty_send_reconstruct_each_close() {
        let mut s = Samples::new();
        let a = Arc::new(0);
        let mut expected = vec![1; PAGE * 32 + 7];
        let mut dest = vec![0; expected.len()];
        let mut upload = dest.clone();
        for i in 0..120 {
            let n = expected.len();
            match i {
                0 | 1 => {}
                2 => expected[n - 1] = 0,
                3 => expected[PAGE + 2] = 9,
                _ => {
                    expected[i * 7919 % n] ^= 0x81;
                    if i % 3 == 0 {
                        expected[i * 607 % n] ^= 0x5a;
                    }
                }
            }
            upload.fill(0xdd);
            let mut proposed = compare(&dest, &expected).span;
            if proposed.is_empty() {
                proposed = 0..PAGE;
            }
            let (at, c) = s.stage(&a, &mut upload, proposed, |dst| {
                dst.copy_from_slice(&expected);
                true
            });
            assert_eq!(c.matched, i > 0);
            assert!(!at.is_empty());
            match i {
                0 => assert_eq!(at, 0..n),
                1 => assert_eq!(at, 0..PAGE),
                2 => assert_eq!(at, n - 7..n),
                3 => assert_eq!(at, PAGE..PAGE * 2),
                _ => {}
            }
            assert!(upload[at.len()..].iter().all(|&b| b == 0xdd));
            dest[at.clone()].copy_from_slice(&upload[..at.len()]);
            assert_eq!(dest, expected);
        }
        assert_eq!(Arc::strong_count(&a), 1);
        drop(a);
        let (at, c) = s.stage(&Arc::new(0), &mut upload, 0..PAGE, |dst| {
            dst.copy_from_slice(&expected);
            true
        });
        assert!(!c.matched);
        assert_eq!(at, 0..expected.len());
    }

    #[test]
    fn incomplete_proposals_force_full_transfers_and_advance_the_oracle() {
        let a = Arc::new(());
        let mut s = Samples::new();
        let mut into = [0; PAGE * 2];
        let mut expected = [0; PAGE * 2];
        for (i, n) in [0, 6, PAGE + 4, PAGE, PAGE].into_iter().enumerate() {
            expected[n] = 7;
            let (sent, delta) = s.stage(&a, &mut into, 7..PAGE + 4, |bytes| {
                bytes.copy_from_slice(&expected);
                true
            });
            assert_eq!(delta.missed, i == 1 || i == 2);
            assert_eq!(
                sent,
                if i < 3 {
                    0..expected.len()
                } else {
                    7..PAGE + 4
                }
            );
            assert_eq!(into[..sent.len()], expected[sent]);
        }
    }

    #[test]
    fn partial_read_retries_whole_then_invalidates_even_on_success() {
        for full in [true, false] {
            let mut into = [0; 16];
            let mut calls = Vec::new();
            let (sent, ok) = stage(&mut into, 5..9, |at, bytes| {
                calls.push((at, bytes.len()));
                bytes.fill(1);
                at == 0 && full
            });
            assert!(!ok);
            assert_eq!(calls, [(5, 4), (0, 16)]);
            assert_eq!(sent, 0..16);
            assert_eq!(into, [u8::from(full); 16]);
        }
    }

    #[test]
    fn failed_reads_reset_history_and_probe_only_always_stages_the_full_copy() {
        let a = Arc::new(0);
        let mut s = Samples::new();
        let mut into = [0; PAGE * 2];
        let fill = |dst: &mut [u8]| {
            dst.fill(4);
            true
        };
        s.stage(&a, &mut into, 0..PAGE, fill);
        into.fill(0);
        let (at, c) = s.stage(&a, &mut into, 0..PAGE * 2, fill);
        assert!(c.matched && c.span.is_empty());
        assert_eq!(at.len(), into.len());
        assert!(into.iter().all(|&b| b == 4));
        let (at, _) = s.stage(&a, &mut into, 0..PAGE, |dst| {
            dst[0] = 1;
            false
        });
        assert_eq!(at.len(), into.len());
        assert!(into.iter().all(|&b| b == 0));
        assert_eq!(s.bytes, 0);
        assert!(!s.stage(&a, &mut into, 0..PAGE, fill).1.matched);
        assert!(!s.stage(&a, &mut into[..PAGE], 0..PAGE, fill).1.matched);
        assert_eq!(s.bytes, PAGE);
    }
}
