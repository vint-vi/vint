//! Refreshes of host copies that pass over title memory nothing was noted
//! written in (`VINT_COLD_SKIP=0` turns it off, `VINT_COLD_SKIP=alt`
//! alternates every 20 s for an A/B in one run; on by default). Ported from
//! a community `shadow/cold_skip.rs` onto this tree's
//! single journal.
//!
//! A refresh walks every 64 KiB page of its range and compares the asking
//! the copy last took the page at with the asking that last found it
//! written ([`crate::shadow::Shadow`]'s `copy_stale`). A large copy that
//! many submissions refresh is walked whole each time, mostly to find
//! nothing.
//!
//! The journal keeps, per 2 MiB chunk ([`CHUNK_PAGES`] pages, aligned to
//! the address space), the number of its last write note
//! (`crate::watch`). A copy keeps per chunk that mark plus one, taken when
//! a walk of the whole chunk found every page fresh.
//! While the mark is below it nothing was noted written in the chunk since,
//! and a copy's pages only get fresher otherwise (taken at a later asking,
//! or a journal entry dropped), so the chunk has no stale page and is passed
//! over in O(1).

use std::ops::Range;

use crate::watch::{Changes, PAGE};

/// Pages of a chunk: 2 MiB of 64 KiB pages.
pub(crate) const CHUNK_PAGES: usize = 32;

/// `VINT_COLD_SKIP`: 0 off, 1 on (default), 2 alternating (`alt`).
pub(crate) fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let val = std::env::var("VINT_COLD_SKIP").ok();
        let mode = parse_mode(val.as_deref());
        tracing::info!(
            "refreshes: {} (VINT_COLD_SKIP)",
            match mode {
                0 => "every page looked at",
                1 => "2 MiB chunks with no write since their last look passed over",
                _ => "passing over unwritten chunks alternates on and off every 20 s",
            }
        );
        mode
    })
}

fn parse_mode(val: Option<&str>) -> u8 {
    match val.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("0" | "false" | "off" | "no") => 0,
        Some("alt") => 2,
        _ => 1,
    }
}

/// Both tables belong to the same host copy. Their indices are relative
/// to its first page and chunk, even for a small copy at a high address.
pub(super) struct History {
    pub(super) pages: Vec<u64>,
    verified: Vec<u64>,
}

impl History {
    pub(super) fn new(pages: usize) -> Self {
        Self {
            pages: vec![0; pages],
            verified: Vec::new(),
        }
    }

    /// Copy runs of dirty pages inside this request. Only mark a page as
    /// current if the request covers all its bytes in this buffer. Return
    /// bytes copied and the numbers of pages examined and skipped.
    pub(super) fn refresh(
        &mut self,
        buffer: Range<usize>,
        request: Range<usize>,
        changes: &Changes,
        mut copy: impl FnMut(usize, usize) -> usize,
    ) -> (usize, u64, u64) {
        debug_assert!(buffer.start <= request.start && request.start < request.end);
        debug_assert!(request.end <= buffer.end);
        let base = buffer.start / PAGE;
        let first = request.start / PAGE;
        let end = request.end.div_ceil(PAGE);
        let first_chunk = base / CHUNK_PAGES;
        let mut written = changes.written.as_slice();
        let mut marks = changes.marks.as_deref().unwrap_or_default();
        let mut run = None;
        let mut bytes = 0;
        let mut skipped = 0;
        let mut page = first;
        while page < end {
            let chunk = page / CHUNK_PAGES;
            let chunk_end = (chunk + 1) * CHUNK_PAGES;
            let whole = changes.marks.is_some()
                && chunk * CHUNK_PAGES * PAGE >= request.start
                && chunk_end * PAGE <= request.end;
            let index = chunk - first_chunk;
            let mut mark = 0;
            if whole {
                if let Some(&(c, m)) = marks.first()
                    && c == chunk
                {
                    mark = m;
                    marks = &marks[1..];
                }
                if self.verified.get(index).is_some_and(|&v| mark < v) {
                    // End an open run *before* this chunk. Its old write
                    // records must also be passed, or they hide the next
                    // dirty page from the ordered scan below.
                    if let Some(start) = run.take() {
                        bytes += copy(start, page * PAGE);
                    }
                    written = &written[written.partition_point(|&(p, _)| p < chunk_end)..];
                    skipped += CHUNK_PAGES;
                    page = chunk_end;
                    continue;
                }
            }

            let mut all_fresh = whole;
            while page < chunk_end.min(end) {
                let write = match written.first() {
                    Some(&(p, w)) if p == page => {
                        written = &written[1..];
                        w
                    }
                    _ => 0,
                };
                let at = &mut self.pages[page - base];
                if *at == 0 || write > *at {
                    all_fresh = false;
                    let from = (page * PAGE).max(request.start);
                    #[cfg(feature = "diagnostics")]
                    {
                        let to = ((page + 1) * PAGE).min(request.end);
                        let why = if *at == 0 {
                            crate::regions::Why::First
                        } else {
                            crate::regions::Why::Written
                        };
                        crate::regions::why(from, to, why);
                        crate::askwhy::said(to - from);
                    }
                    if (page * PAGE).max(buffer.start) >= request.start
                        && ((page + 1) * PAGE).min(buffer.end) <= request.end
                    {
                        *at = changes.now;
                    }
                    run.get_or_insert(from);
                } else if let Some(start) = run.take() {
                    bytes += copy(start, page * PAGE);
                }
                page += 1;
            }
            if all_fresh {
                if self.verified.len() <= index {
                    self.verified.resize(index + 1, 0);
                }
                self.verified[index] = mark + 1;
            }
        }
        if let Some(start) = run {
            bytes += copy(start, request.end);
        }
        (bytes, (end - first - skipped) as u64, skipped as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: usize = 0x4000_0000_0000;
    const CHUNK: usize = CHUNK_PAGES * PAGE;

    #[test]
    fn skipped_chunk_ends_a_dirty_run_and_advances_past_old_writes() {
        let bytes = START..START + 3 * CHUNK;
        let mut history = History::new(3 * CHUNK_PAGES);
        history.pages.fill(1);
        let middle = START / CHUNK + 1;
        let page = middle * CHUNK_PAGES;
        let mut changes = Changes {
            now: 1,
            written: vec![(page, 1)],
            marks: Some(vec![(middle, 1)]),
        };
        let walk = |history: &mut History, changes: &Changes| {
            let mut runs = Vec::new();
            let counts = history.refresh(bytes.clone(), bytes.clone(), changes, |from, to| {
                runs.push(from..to);
                to - from
            });
            (runs, counts)
        };
        assert_eq!(walk(&mut history, &changes).1, (0, 96, 0));
        assert_eq!(history.verified.len(), 3);
        changes.now = 2;
        changes.written = vec![(page - 1, 2), (page, 1), (page + CHUNK_PAGES, 2)];
        changes.marks = Some(vec![(middle - 1, 2), (middle, 1), (middle + 1, 2)]);
        let (runs, counts) = walk(&mut history, &changes);
        let a = START + CHUNK;
        let b = a + CHUNK;
        assert_eq!(runs, [a - PAGE..a, b..b + PAGE]);
        assert_eq!(counts, (2 * PAGE, 64, 32));
        assert_eq!(walk(&mut history, &changes).1, (0, 64, 32));
        assert_eq!(walk(&mut history, &changes).1, (0, 0, 96));

        // Alternating the option off must also bypass previously verified chunks.
        changes.marks = None;
        assert_eq!(walk(&mut history, &changes).1, (0, 96, 0));
    }

    #[test]
    fn two_overlapping_copies_match_an_independent_page_walk() {
        let mut seed = 42u64;
        let mut next = |limit: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % limit
        };
        let buffers = [
            START..START + 5 * CHUNK,
            START + PAGE + 4..START + 5 * CHUNK - 3,
        ];
        let mut histories = buffers.clone().map(|b| {
            let count = b.end.div_ceil(PAGE) - b.start / PAGE;
            (History::new(count), vec![0u64; count])
        });
        let mut journal = [0u64; 5 * CHUNK_PAGES];
        let mut passed = 0;
        for now in 1..=400 {
            for _ in 0..next(5) {
                journal[next(journal.len())] = now;
            }
            for (buf, (history, expected)) in buffers.iter().zip(&mut histories) {
                let request = if next(3) == 0 {
                    let x = buf.start + next(buf.len());
                    x..x + 1 + next(buf.end - x)
                } else {
                    buf.clone()
                };
                let pages = request.start / PAGE..request.end.div_ceil(PAGE);
                let written = pages
                    .clone()
                    .filter_map(|p| {
                        let w = journal[p - START / PAGE];
                        (w != 0).then_some((p, w))
                    })
                    .collect();
                let chunks = request.start.div_ceil(CHUNK)..request.end / CHUNK;
                let marks = (next(4) != 0).then(|| {
                    chunks
                        .filter_map(|c| {
                            let pos = (c - START / CHUNK) * CHUNK_PAGES;
                            let w = *journal[pos..pos + CHUNK_PAGES].iter().max().unwrap();
                            (w != 0).then_some((c, w))
                        })
                        .collect()
                });
                let changes = Changes {
                    now,
                    written,
                    marks,
                };
                let mut runs = Vec::new();
                let (bytes, looked, skipped) =
                    history.refresh(buf.clone(), request.clone(), &changes, |a, b| {
                        runs.push(a..b);
                        b - a
                    });
                let mut desired: Vec<Range<usize>> = Vec::new();
                for page in pages.clone() {
                    let at = &mut expected[page - buf.start / PAGE];
                    if *at != 0 && *at >= journal[page - START / PAGE] {
                        continue;
                    }
                    let begin = (page * PAGE).max(buf.start);
                    let end = ((page + 1) * PAGE).min(buf.end);
                    if request.start <= begin && request.end >= end {
                        *at = now;
                    }
                    let a = begin.max(request.start);
                    let b = end.min(request.end);
                    if let Some(last) = desired.last_mut().filter(|r| r.end == a) {
                        last.end = b;
                    } else {
                        desired.push(a..b);
                    }
                }
                assert_eq!(runs, desired);
                assert_eq!(history.pages, *expected);
                assert_eq!(bytes, desired.iter().map(|r| r.len()).sum::<usize>());
                assert_eq!(looked + skipped, pages.len() as u64);
                passed += skipped;
            }
        }
        assert!(passed > 0);
    }
}
