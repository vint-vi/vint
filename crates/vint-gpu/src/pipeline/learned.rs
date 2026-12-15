//! Exact additions to the next startup's warm set. Base graphics and mesh
//! states already have a resident draw list. The two exceptions are lazy
//! compute and quad masks, which otherwise wait for an in-game request.
//!
//! This file only schedules work. Every key still needs a resolved creation,
//! translation, blob validation and successful driver creation.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

const FILE: &str = "learned-pipelines-v1.bin";
const LIMIT: usize = 1024; // per kind, independent of explicit profiles
const DIGEST: usize = 32;
const ROW: usize = 1 + 32; // kind + full logical key (ASCII hex)
const MAX_BYTES: usize = DIGEST + ROW * LIMIT * 2;

/// First request and successful expensive creation can arrive in either
/// order, even on different threads. In Smooth the worker can finish after
/// the draw's wait budget expires. Neither event alone qualifies.
#[derive(Default)]
pub(super) struct Candidate(AtomicU8);

impl Candidate {
    const ASKED: u8 = 1;
    const BUILT: u8 = 2;

    pub(super) fn asked(&self) -> bool {
        self.0.fetch_or(Self::ASKED, Ordering::Relaxed) == Self::BUILT
    }

    /// An accepted blob can still cause an expensive driver compile. Keep
    /// the existing 50 ms compute threshold and catch mask loads that take
    /// a whole default Smooth budget. Cheap hits add no startup work.
    pub(super) fn ready(&self, mask: bool, compiled: bool, elapsed: Duration) -> bool {
        let threshold = Duration::from_millis(if mask { 8 } else { 50 });
        (compiled || elapsed >= threshold)
            && self.0.fetch_or(Self::BUILT, Ordering::Relaxed) == Self::ASKED
    }
}

#[derive(Clone, Default)]
struct Keys {
    order: VecDeque<String>,
    keys: HashSet<String>,
}

impl Keys {
    fn add(&mut self, key: &str) -> bool {
        if self.keys.contains(key) {
            return false;
        }
        if self.order.len() == LIMIT
            && let Some(oldest) = self.order.pop_front()
        {
            self.keys.remove(&oldest);
        }
        self.order.push_back(key.to_owned());
        self.keys.insert(key.to_owned());
        true
    }
}

#[derive(Clone, Default)]
pub(super) struct History {
    compute: Keys,
    // A mask is determined by its parent. Saving the parent avoids hashing
    // every possible variant during the scan and recovers a missing quad list.
    masks: Keys,
}

pub(super) fn previous() -> &'static History {
    static HISTORY: OnceLock<History> = OnceLock::new();
    HISTORY.get_or_init(|| {
        let Some(dir) = super::blobs::dir() else {
            return History::default();
        };
        History::load(dir).unwrap_or_else(|error| {
            tracing::warn!(%error, "pipelines: could not read learned prewarm keys");
            History::default()
        })
    })
}

impl History {
    pub(super) fn compute(&self, key: &str) -> bool {
        self.compute.keys.contains(key)
    }

    pub(super) fn mask(&self, parent: &str) -> bool {
        self.masks.keys.contains(parent)
    }

    pub(super) fn counts(&self) -> (usize, usize) {
        (self.compute.keys.len(), self.masks.keys.len())
    }

    pub(super) fn add(&mut self, mask: bool, key: &str) {
        if mask {
            self.masks.add(key);
        } else {
            self.compute.add(key);
        }
    }

    pub(super) fn extend(&mut self, later: &Self) -> usize {
        let mut added = 0;
        for (dst, src) in [
            (&mut self.compute, &later.compute),
            (&mut self.masks, &later.masks),
        ] {
            for key in &src.order {
                added += usize::from(dst.add(key));
            }
        }
        added
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (digest, body) = bytes.split_at_checked(DIGEST)?;
        if bytes.len() > MAX_BYTES
            || !body.len().is_multiple_of(ROW)
            || digest != blake3::hash(body).as_bytes()
        {
            return None;
        }
        let mut result = Self::default();
        for row in body.chunks_exact(ROW) {
            let keys = match row[0] {
                b'C' => &mut result.compute,
                b'Q' => &mut result.masks,
                _ => return None,
            };
            let key = std::str::from_utf8(&row[1..]).ok()?;
            if !key
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                || keys.order.len() >= LIMIT
                || !keys.add(key)
            {
                return None;
            }
        }
        Some(result)
    }

    pub(super) fn load(dir: &Path) -> io::Result<Self> {
        let file = match fs::File::open(dir.join(FILE)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        Ok(Self::decode(&bytes).unwrap_or_else(|| {
            tracing::warn!("pipelines: ignoring damaged learned prewarm keys");
            Self::default()
        }))
    }

    /// Called only by the serialized list writer, after the base creations
    /// are on disk. A failed rename leaves the earlier file intact.
    pub(super) fn save(&self, dir: &Path) -> io::Result<()> {
        if self.counts() == (0, 0) {
            return Ok(());
        }
        let mut merged = Self::load(dir)?;
        let added = merged.extend(self);
        if added == 0 {
            return Ok(());
        }
        let mut body = Vec::new();
        for (tag, keys) in [(b'C', &merged.compute), (b'Q', &merged.masks)] {
            for key in &keys.order {
                body.push(tag);
                body.extend_from_slice(key.as_bytes());
            }
        }
        let tmp = dir.join(format!("{FILE}.{}.tmp", std::process::id()));
        {
            let mut out = fs::File::create(&tmp)?;
            out.write_all(blake3::hash(&body).as_bytes())?;
            out.write_all(&body)?;
            out.sync_data()?;
        }
        fs::rename(tmp, dir.join(FILE))?;
        let (compute, masks) = merged.counts();
        tracing::info!(
            added,
            compute,
            masks,
            "pipelines: saved learned prewarm keys"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_requested_successful_misses_and_slow_hits_promote_once() {
        let later = Candidate::default();
        assert!(!later.asked());
        assert!(!later.ready(true, false, Duration::from_millis(7)));
        assert!(later.ready(true, false, Duration::from_millis(8)));
        assert!(!later.ready(true, true, Duration::ZERO));
        assert!(!later.asked());
        let early = Candidate::default();
        assert!(!early.ready(false, true, Duration::ZERO));
        assert!(early.asked());
        assert!(!early.asked());
        let slow = Candidate::default();
        assert!(!slow.asked());
        assert!(!slow.ready(false, false, Duration::from_millis(49)));
        assert!(slow.ready(false, false, Duration::from_millis(50)));
        let raced = Candidate::default();
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| raced.ready(true, true, Duration::ZERO));
            let first_draw = raced.asked();
            assert_ne!(worker.join().unwrap(), first_draw);
        });
    }

    #[test]
    fn history_is_bounded_and_rejects_invalid_records_even_with_a_valid_digest() {
        let mut history = History::default();
        let zero = "0".repeat(32);
        history.add(true, &zero);
        for i in 0..=LIMIT {
            history.add(false, &format!("{i:032x}"));
        }
        assert!(history.mask(&zero));
        assert!(!history.compute(&zero));
        assert_eq!(history.counts(), (LIMIT, 1));
        assert_eq!(history.extend(&history.clone()), 0);

        let signed = |body: &[u8]| [blake3::hash(body).as_bytes().as_slice(), body].concat();
        let row = format!("Q{zero}");
        let mut bytes = signed(row.as_bytes());
        assert!(History::decode(&bytes).unwrap().mask(&zero));
        bytes[DIGEST + 2] ^= 1;
        assert!(History::decode(&bytes).is_none());
        for invalid in [
            "Q0".into(),
            format!("X{zero}"),
            "z".repeat(ROW),
            row.repeat(2),
            row.repeat(2 * LIMIT + 1),
        ] {
            assert!(History::decode(&signed(invalid.as_bytes())).is_none());
        }
    }
}
