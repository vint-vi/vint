//! Placement planning only. A page shared with one neighbour never grants
//! permission to overlap a different neighbour.
use std::cmp::Reverse;

pub(super) struct Request {
    pub size: u64,
    pub alignment: u64,
    pub heap: usize,
}

pub(super) struct Plan {
    pub offsets: Vec<u64>,
    pub bytes: u64,
    pub alignment: u64,
}

// Visit spans by increasing start. A conflict rules out every candidate
// through that span's end. Later starts cannot close an earlier fitting gap.
// This gives the old lowest aligned offset without retrying every prior end.
fn first_fit(order: &[usize], requests: &[Request], shares: &[Vec<bool>]) -> Option<Plan> {
    let mut placed: Vec<(u64, u64, usize)> = Vec::with_capacity(order.len());
    let mut offsets = vec![0; requests.len()];
    let mut bytes = super::PAGE as u64;
    let mut alignment = super::PAGE as u64;
    for &i in order {
        let req = &requests[i];
        let mut at = 0u64;
        for &(start, end, other) in &placed {
            if start >= at.checked_add(req.size)? {
                break;
            }
            if end > at && !shares[i][other] {
                at = end.checked_next_multiple_of(req.alignment)?;
            }
        }
        let end = at.checked_add(req.size)?;
        offsets[i] = at;
        bytes = bytes.max(end);
        alignment = alignment.max(req.alignment);
        let pos = placed.partition_point(|p| p.0 <= at);
        placed.insert(pos, (at, end, i));
    }
    Some(Plan {
        offsets,
        bytes: bytes.checked_next_multiple_of(alignment)?,
        alignment,
    })
}

pub(super) fn plan(
    heap: usize,
    requests: &[Request],
    shares: &[Vec<bool>],
    compact: bool,
) -> Option<Plan> {
    // The original order breaks equal-size ties by ascending title address.
    // The caller enumerates members in address order.
    let mut order: Vec<_> = (0..requests.len())
        .filter(|&i| requests[i].heap == heap)
        .collect();
    order.sort_by_key(|&i| (Reverse(requests[i].size), i));
    let mut best = first_fit(&order, requests, shares)?;
    if !compact || order.len() < 3 {
        return Some(best);
    }
    let initial = best.bytes;
    let mut degree = vec![0; requests.len()];
    for &i in &order {
        degree[i] = order.iter().filter(|&&j| shares[i][j]).count();
    }
    // A large resource with many possible overlaps can crowd out the only
    // overlap available to two smaller ones. Try constrained members first
    // within ties, within size bands, then over the whole heap.
    for shift in [0, 2, 64] {
        order.sort_by_key(|&i| {
            let size = requests[i].size;
            let band = if shift == 0 {
                size
            } else {
                (size.max(1).ilog2() / shift) as u64
            };
            (Reverse(band), degree[i], Reverse(size), i)
        });
        if let Some(candidate) = first_fit(&order, requests, shares)
            && candidate.bytes < best.bytes
        {
            best = candidate;
        }
    }
    tracing::info!(
        heap,
        members = order.len(),
        initial,
        packed = best.bytes,
        "alias heap placement"
    );
    Some(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: u64 = super::super::PAGE as u64;

    #[test]
    fn keep_the_only_available_overlap_for_the_last_member() {
        // Greedy A-B leaves C and D apart. C-A and D-B fit on two pages.
        let requests: Vec<_> = (0..4)
            .map(|_| Request {
                size: PAGE,
                alignment: PAGE,
                heap: 0,
            })
            .collect();
        let mut shares = vec![vec![false; 4]; 4];
        for (i, j) in [(0, 1), (0, 2), (1, 3)] {
            shares[i][j] = true;
            shares[j][i] = true;
        }
        let old = plan(0, &requests, &shares, false).unwrap();
        let new = plan(0, &requests, &shares, true).unwrap();
        assert_eq!(old.bytes, 3 * PAGE);
        assert_eq!(new.bytes, 2 * PAGE);
        assert_eq!(new.offsets[0], new.offsets[2]);
        assert_eq!(new.offsets[1], new.offsets[3]);
        assert_ne!(new.offsets[0], new.offsets[1]);
    }

    #[test]
    fn aligned_first_fit_matches_exhaustive_search_and_compaction_is_safe() {
        for mask in 0..1024 {
            let requests: Vec<_> = [9, 6, 5, 4, 3, 2]
                .into_iter()
                .enumerate()
                .map(|(i, n)| Request {
                    size: n * PAGE,
                    alignment: PAGE << (i % 3),
                    heap: usize::from(i == 5),
                })
                .collect();
            let mut shares = vec![vec![false; 6]; 6];
            for i in 0..5 {
                for j in 0..i {
                    shares[i][j] = mask & (1 << (i * (i - 1) / 2 + j)) != 0;
                    shares[j][i] = shares[i][j];
                }
            }
            let old = plan(0, &requests, &shares, false).unwrap();
            let new = plan(0, &requests, &shares, true).unwrap();
            assert!(new.bytes <= old.bytes);
            assert_eq!(plan(1, &requests, &shares, true).unwrap().bytes, 4 * PAGE);
            for i in 0..5 {
                let r = &requests[i];
                let first = (0..)
                    .map(|x| x * r.alignment)
                    .find(|&at| {
                        (0..i).all(|j| {
                            shares[i][j]
                                || old.offsets[j] + requests[j].size <= at
                                || at + r.size <= old.offsets[j]
                        })
                    })
                    .unwrap();
                assert_eq!(old.offsets[i], first);
                let at = new.offsets[i];
                assert_eq!(at % r.alignment, 0);
                assert!(at + r.size <= new.bytes);
                for j in 0..i {
                    assert!(
                        shares[i][j]
                            || new.offsets[j] + requests[j].size <= at
                            || at + r.size <= new.offsets[j]
                    );
                }
            }
        }
    }
}
