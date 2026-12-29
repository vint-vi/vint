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
) -> Option<Plan> {
    // The original order breaks equal-size ties by ascending title address.
    // The caller enumerates members in address order.
    let mut order: Vec<_> = (0..requests.len())
        .filter(|&i| requests[i].heap == heap)
        .collect();
    order.sort_by_key(|&i| (Reverse(requests[i].size), i));
    first_fit(&order, requests, shares)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: u64 = super::super::PAGE as u64;

    #[test]
    fn aligned_first_fit_matches_exhaustive_search() {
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
            let old = plan(0, &requests, &shares).unwrap();
            assert_eq!(plan(1, &requests, &shares).unwrap().bytes, 4 * PAGE);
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
            }
        }
    }
}
