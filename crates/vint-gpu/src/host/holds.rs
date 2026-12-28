//! Lifetime storage for the buffer-view pass. A list can still own yesterday's
//! snapshot while the next one adds or retires a handful of buffers.
use super::OwnedBatch;
use crate::shadow::Shadow;
use std::sync::Arc;

const STRIPES: usize = 128;

fn stripe(key: usize) -> usize {
    ((key >> 4) ^ (key >> 12) ^ (key >> 20)) % STRIPES
}

pub(super) enum Holds<T> {
    Flat { _all: Box<[Arc<T>]> },
    Split(Vec<Arc<Vec<Arc<T>>>>),
}

impl<T> Holds<T> {
    pub(super) fn new(items: impl Iterator<Item = Arc<T>>, incremental: bool) -> Self {
        if !incremental {
            return Self::Flat {
                _all: items.collect(),
            };
        }
        let mut groups = vec![Vec::new(); STRIPES];
        for item in items {
            groups[stripe(Arc::as_ptr(&item) as usize)].push(item);
        }
        Self::Split(groups.into_iter().map(Arc::new).collect())
    }

    // One final change per identity. Keep the flat, sorted key array used
    // for hazard checks separate from the references that retain resources.
    fn update(
        &self,
        keys: &[usize],
        mut changes: Vec<(usize, Option<Arc<T>>)>,
    ) -> Option<(Self, Arc<[usize]>)> {
        let Self::Split(groups) = self else {
            return None;
        };
        let mut groups = groups.clone();
        let mut next = Vec::with_capacity(keys.len() + changes.len());
        changes.sort_unstable_by_key(|x| x.0);
        let mut rest = keys;
        for (key, add) in changes {
            let i = rest.partition_point(|&k| k < key);
            next.extend_from_slice(&rest[..i]);
            rest = &rest[i..];
            let group = Arc::make_mut(&mut groups[stripe(key)]);
            if let Some(item) = add {
                debug_assert_eq!(Arc::as_ptr(&item) as usize, key);
                debug_assert_ne!(rest.first(), Some(&key));
                group.push(item);
                next.push(key);
            } else {
                if rest.first() != Some(&key) {
                    return None;
                }
                rest = &rest[1..];
                let index = group.iter().position(|x| Arc::as_ptr(x) as usize == key)?;
                group.swap_remove(index);
            }
        }
        next.extend_from_slice(rest);
        Some((Self::Split(groups), next.into()))
    }
}

impl OwnedBatch {
    pub(crate) fn updated(
        self: &Arc<Self>,
        edits: Vec<(usize, Option<Arc<Shadow>>)>,
        #[cfg(all(test, feature = "bench", not(feature = "diagnostics")))] span_bytes: u64,
    ) -> Option<Arc<Self>> {
        if edits.is_empty() {
            #[cfg(all(test, feature = "bench", not(feature = "diagnostics")))]
            if self.span_bytes != span_bytes {
                // Replay compares extents even though only identity matters to a hold.
                let (shadows, keys) = self.shadows.update(&self.keys, edits)?;
                return Some(Arc::new(Self {
                    shadows,
                    keys,
                    span_bytes,
                }));
            }
            return Some(self.clone());
        }
        let (shadows, keys) = self.shadows.update(&self.keys, edits)?;
        Some(Arc::new(Self {
            shadows,
            keys,
            #[cfg(all(test, feature = "bench", not(feature = "diagnostics")))]
            span_bytes,
        }))
    }
}

#[test]
fn sparse_holds_preserve_old_lists_and_exact_sorted_keys() {
    let id = |x: &Arc<u32>| Arc::as_ptr(x) as usize;
    let mut items: Vec<_> = (0..6200).map(Arc::new).collect();
    let old = Holds::new(items.iter().cloned(), true);
    let mut keys: Vec<_> = items.iter().map(id).collect();
    keys.sort_unstable();
    let removed = items.swap_remove(211);
    let witness = Arc::downgrade(&removed);
    let extra = Arc::new(9999);
    let edits = vec![(id(&extra), Some(extra.clone())), (id(&removed), None)];
    let (next, actual) = old.update(&keys, edits).unwrap();
    drop(removed);
    items.push(extra);
    let mut expected: Vec<_> = items.iter().map(id).collect();
    expected.sort_unstable();
    assert_eq!(actual.as_ref(), expected);
    let (Holds::Split(a), Holds::Split(b)) = (&old, &next) else {
        unreachable!()
    };
    assert!(a.iter().zip(b).filter(|(x, y)| Arc::ptr_eq(x, y)).count() >= STRIPES - 2);
    assert!(witness.upgrade().is_some());
    drop(old);
    assert!(witness.upgrade().is_none());
    drop(items);
    let mut held: Vec<_> = b.iter().flat_map(|g| g.iter().map(id)).collect();
    held.sort_unstable();
    assert_eq!(held, expected);
}
