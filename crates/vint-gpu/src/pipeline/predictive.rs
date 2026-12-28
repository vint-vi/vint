//! Small, advisory PSO demand history. The scanner reads it once and the
//! existing cache writer checkpoints it. A draw never opens a file or waits
//! for the scanner. Cache recipes, translations and host blobs are unchanged.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};

const FILE: &str = "demand-v1.bin";
const LIMIT: usize = 32_768;
const PROMOTE: usize = 256;
const RECORD: usize = 17;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Demand {
    key: u128,
    // Keep a successful prediction for two more launches to avoid
    // oscillating between lazy and resident compute loads.
    urgency: u8,
}

#[derive(Default)]
pub(super) struct History {
    order: Vec<Demand>,
    ranks: HashMap<u128, usize>,
}

fn read(dir: &Path) -> Option<Vec<Demand>> {
    let path = dir.join(FILE);
    if fs::metadata(&path).ok()?.len() > (32 + LIMIT * RECORD) as u64 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let (digest, body) = bytes.split_at_checked(32)?;
    if body.len() % RECORD != 0 || blake3::hash(body).as_bytes() != digest {
        return None;
    }
    body.chunks_exact(RECORD)
        .map(|row| {
            (row[16] <= 3).then(|| Demand {
                key: u128::from_le_bytes(row[..16].try_into().unwrap()),
                urgency: row[16],
            })
        })
        .collect()
}

fn write(dir: &Path, order: &[Demand]) -> std::io::Result<()> {
    let mut bytes = vec![0; 32];
    for entry in order {
        bytes.extend_from_slice(&entry.key.to_le_bytes());
        bytes.push(entry.urgency);
    }
    let digest = blake3::hash(&bytes[32..]);
    bytes[..32].copy_from_slice(digest.as_bytes());
    let tmp = dir.join(format!("{FILE}.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(tmp, dir.join(FILE))
}

impl History {
    fn new(order: Vec<Demand>) -> Self {
        let ranks = order.iter().enumerate().map(|(i, d)| (d.key, i)).collect();
        Self { order, ranks }
    }

    fn next(&self, session: &[Demand]) -> Vec<Demand> {
        // A partial drive should not erase predictions further along the
        // route. Refresh repeat keys in first-use order, ignoring stale copies.
        let mut seen = HashSet::new();
        let mut all: Vec<_> = session
            .iter()
            .chain(&self.order)
            .copied()
            .filter(|d| seen.insert(d.key))
            .collect();
        all.sort_by_key(|d| std::cmp::Reverse(d.urgency));
        all.truncate(LIMIT);
        all
    }

    fn rank(&self, key: &str) -> Option<usize> {
        self.ranks
            .get(&u128::from_str_radix(key, 16).ok()?)
            .copied()
    }

    fn urgent(&self, rank: usize) -> bool {
        rank < PROMOTE && self.order[rank].urgency > 0
    }

    pub(super) fn priority(&self, base: &str, mask: Option<&str>, legacy: u8) -> (u8, usize) {
        let rank = self
            .rank(base)
            .into_iter()
            .chain(mask.and_then(|k| self.rank(k)))
            .min();
        match rank {
            Some(i) if self.urgent(i) => (0, i),
            Some(i) => (legacy.min(1) + 1, i),
            None => (legacy + 1, usize::MAX),
        }
    }
}

static PRIOR: OnceLock<History> = OnceLock::new();

pub(super) fn previous() -> &'static History {
    PRIOR.get_or_init(|| {
        let order = super::blobs::dir()
            .and_then(|dir| read(dir))
            .unwrap_or_else(|| {
                super::created::hots_ordered()
                    .iter()
                    .take(LIMIT)
                    .filter_map(|k| {
                        Some(Demand {
                            key: u128::from_str_radix(k, 16).ok()?,
                            urgency: 0,
                        })
                    })
                    .collect()
            });
        tracing::info!(
            keys = order.len(),
            "pipelines: Runtime V6 demand predictions"
        );
        History::new(order)
    })
}

pub(super) fn enabled() -> bool {
    crate::runtime_v6::predictive() || crate::runtime_v7::predictive()
}

pub(super) fn promote(key: &str) -> bool {
    enabled() && previous().rank(key).is_some_and(|i| previous().urgent(i))
}

// Called only on the first request of an eligible logical PSO.
pub(super) fn observe(key: &str, ready: bool, related: bool) -> Option<Demand> {
    use crate::runtime_v6::{PREDICTED, PREDICTED_HITS, PREDICTED_MISSES};
    let key = u128::from_str_radix(key, 16).ok()?;
    let prior = PRIOR
        .get()
        .and_then(|h| h.ranks.get(&key).map(|&i| h.order[i]));
    if crate::runtime_v7::predictive() {
        use crate::runtime_v7 as v7;
        v7::DEMANDS.fetch_add(1, Relaxed);
        if prior.is_some() || related {
            v7::PREDICTED.fetch_add(1, Relaxed);
            if ready {
                v7::READY.fetch_add(1, Relaxed);
            }
        }
    }
    if crate::runtime_v6::predictive() && prior.is_some() {
        PREDICTED.fetch_add(1, Relaxed);
        let counter = if ready {
            &PREDICTED_HITS
        } else {
            &PREDICTED_MISSES
        };
        counter.fetch_add(1, Relaxed);
    }
    let urgency = if ready {
        prior.map_or(0, |d| d.urgency.saturating_sub(1))
    } else {
        3
    };
    Some(Demand { key, urgency })
}

pub(super) fn checkpoint(dir: &Path, batch: &[Demand]) {
    if batch.is_empty() {
        return;
    }
    static SESSION: Mutex<Vec<Demand>> = Mutex::new(Vec::new());
    let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    session.extend_from_slice(batch);
    let order = previous().next(&session);
    if let Err(error) = write(dir, &order) {
        tracing::warn!(%error, "pipelines: V6 prediction checkpoint failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_v6_prediction_preserves_order_and_prioritizes_missed_variants() {
        let d = |key, urgency| Demand { key, urgency };
        let prior = History::new(vec![d(3, 3), d(4, 0)]);
        let order = prior.next(&[d(2, 0), d(1, 3), d(3, 2)]);
        assert_eq!(order, [d(1, 3), d(3, 2), d(2, 0), d(4, 0)]);
        let h = History::new(order);
        assert!(h.priority("2", Some("1"), 2) < h.priority("3", None, 0));
        assert!(h.priority("2", None, 1) < h.priority("4", None, 1));
        assert!(h.priority("4", None, 1) < h.priority("5", None, 1));
        assert!(!h.urgent(2));
        assert!(!h.urgent(PROMOTE));
    }

    #[test]
    fn runtime_v6_prediction_roundtrip_and_damage() {
        let dir = std::env::temp_dir().join(format!("vint-demand-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let order = [Demand {
            key: u128::MAX,
            urgency: 3,
        }];
        write(&dir, &order).unwrap();
        assert_eq!(read(&dir).unwrap(), order);
        let path = dir.join(FILE);
        let mut body = fs::read(&path).unwrap();
        body[32] ^= 1;
        fs::write(&path, &body).unwrap();
        assert!(read(&dir).is_none());
        fs::write(&path, &body[..12]).unwrap();
        assert!(read(&dir).is_none());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}

// Admit a small set of unobserved siblings of late mesh or material
// recipes. Names here are only a scheduling hint. Every PSO still uses
// its own complete recipe, compilation, driver checks and blob key.
#[derive(Default)]
pub(super) struct Families {
    stages: HashMap<(&'static str, String), u8>,
    admitted: usize,
}

impl Families {
    pub(super) fn seed(&mut self, stages: &[(&'static str, String)]) {
        for (stage, hash) in stages {
            if matches!(*stage, "mesh" | "pixel") {
                self.stages.insert((*stage, hash.clone()), 0);
            }
        }
    }

    pub(super) fn reserve(&self, cap: usize) -> usize {
        (self.stages.len() * 4).min(64).min(cap / 8)
    }

    pub(super) fn admit(&mut self, stages: &[(&'static str, String)], limit: usize) -> bool {
        if self.admitted >= limit {
            return false;
        }
        for stage in stages {
            if let Some(n) = self.stages.get_mut(stage)
                && *n < 4
            {
                *n += 1;
                self.admitted += 1;
                return true;
            }
        }
        false
    }
}

#[test]
fn runtime_v7_family_priority_is_bounded_and_stage_specific() {
    let mut f = Families::default();
    f.seed(&[
        ("mesh", "a".into()),
        ("pixel", "b".into()),
        ("compute", "c".into()),
    ]);
    assert_eq!(f.reserve(0), 0);
    assert_eq!(f.reserve(48), 6);
    assert!(!f.admit(&[("pixel", "a".into())], 6));
    assert!(!f.admit(&[("compute", "c".into())], 6));
    for _ in 0..4 {
        assert!(f.admit(&[("mesh", "a".into())], 6));
    }
    assert!(!f.admit(&[("mesh", "a".into())], 6));
    for _ in 0..2 {
        assert!(f.admit(&[("pixel", "b".into())], 6));
    }
    assert!(!f.admit(&[("pixel", "b".into())], 6));
}
