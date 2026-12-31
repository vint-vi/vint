//! VINT, 2026-12-31. Observe the blocking part of main-thread task graph
//! joins through the existing wait import. See vint-hle/src/joinwake.rs for
//! the matching pool layout and queued-work limit. Only the measuring-build
//! trial can ask the adapter to assist through its own worker sleep seam.

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The build for which the join return address and pool layout are known.
pub const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const JOIN_RETURN: usize = 0x0509_898d;
const POOLS: usize = 0x071b_fd00;
const STRIDE: usize = 0x40;
const QUEUE_STRIDE: usize = 0x6008;

type Assist = fn(usize, usize, usize, u8, u8) -> u8;

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    workers: usize,
    word: u64,
    eligible: u8,
    limit: u8,
}

/// Installed only for the measured build above. An unknown pool is zero,
/// distinguishable from a valid pool with no work by its worker count.
/// Neither pool can receive an experimental wake if either is unknown.
pub fn sample(sleep_mask: fn(usize) -> u8, assist: Option<Assist>) -> Option<([u64; 2], [u8; 2], bool)> {
    let base = crate::runtime::main_image()?;
    if enginehook_seam::stack::title_callers()[0] != base.checked_add(JOIN_RETURN)? {
        return None;
    }
    let pools = base.checked_add(POOLS)?;
    let entries = [pools, pools.checked_add(STRIDE)?];
    let snapshots: [_; 2] = std::array::from_fn(|i| pool(entries[i], i, sleep_mask));
    let mut signals = [0; 2];
    if let (Some(wake), [Some(a), Some(b)]) = (assist, &snapshots) {
        for (i, s) in [a, b].into_iter().enumerate() {
            if s.limit != 0 {
                signals[i] = wake(i, entries[i], s.workers, s.eligible, s.limit);
            }
        }
    }
    Some((snapshots.map(|s| s.map_or(0, |s| s.word)), signals, assist.is_some()))
}

/// Take checked copies instead of borrowing title memory across a race with
/// another thread. A copy of a pool and its arrays is not an atomic snapshot.
fn read(address: usize, words: &mut [u32]) -> Option<()> {
    let len = std::mem::size_of_val(words);
    let mut copied = 0;
    // SAFETY: The kernel checks the source. The output holds exactly len
    // bytes and every bit pattern is valid for u32.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const _, words.as_mut_ptr().cast(), len, &mut copied)
    };
    (ok != 0 && copied == len).then_some(())
}

fn pool(at: usize, index: usize, sleep_mask: fn(usize) -> u8) -> Option<Snapshot> {
    let mut header = [0; 9];
    read(at, &mut header)?;
    let [wlo, whi, qlo, qhi, id, n, levels, _, running] = header;
    let workers = wlo as usize | (whi as usize) << 32;
    let queues = qlo as usize | (qhi as usize) << 32;
    if workers == 0 || queues == 0 || workers & 7 != 0 || queues & 3 != 0
        || id as usize != index || !(1..=8).contains(&n) || levels >= 16 || running != 1
    {
        return None;
    }
    let mut words = [0; 8 * STRIDE / 4];
    read(workers, &mut words[..n as usize * STRIDE / 4])?;
    let mut busy = 0u8;
    for k in 0..n as usize {
        let flag = words[(k * STRIDE + 0x10) / 4];
        if flag > 1 {
            return None;
        }
        busy |= (flag as u8) << k;
    }
    // A clear flag alone can mean a worker still spinning. Require the same
    // worker's sleep mark on both sides of reading the queue cursors too.
    let marked = sleep_mask(index) & (u8::MAX >> (8 - n));
    let mut queued = 0u64;
    for level in 0..=levels as usize {
        let mut pair = [0; 2];
        read(queues.checked_add(level * QUEUE_STRIDE)?, &mut pair)?;
        let jobs = pair[0].wrapping_sub(pair[1]);
        if jobs > 2048 {
            return None;
        }
        queued += u64::from(jobs);
    }
    let asleep = marked & sleep_mask(index);
    let eligible = asleep & !busy;
    let word = queued << 32
        | u64::from(n) << 24
        | u64::from(busy.count_ones()) << 16
        | u64::from(asleep.count_ones()) << 8
        | u64::from(eligible.count_ones());
    // The standard renderer asks for min(busy + queued, workers).
    // Only its incremental count is eligible, and only if marked asleep.
    let limit = queued.min(u64::from(eligible.count_ones())) as u8;
    Some(Snapshot { workers, word, eligible, limit })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_work_bounds_the_number_of_additional_workers() {
        let workers = [0usize; 3 * STRIDE / 8];
        for (queued, limit) in [(0, 0), (1, 1), (2, 2), (20, 3)] {
            let queue = [queued, 0u32];
            let header = [workers.as_ptr() as usize, queue.as_ptr() as usize, 3 << 32, 0, 1];
            assert_eq!(pool(header.as_ptr() as usize, 0, |_| 7).unwrap().limit, limit);
        }
    }

    #[test]
    fn distinguishes_spinning_and_busy_from_idle_workers_marked_asleep() {
        let mut workers = [0usize; 3 * STRIDE / 8];
        workers[0x10 / 8] = 1;
        let queue = [1u32, u32::MAX];
        let mut header = [workers.as_ptr() as usize, queue.as_ptr() as usize, 3 << 32, 0, 1];
        let at = header.as_ptr() as usize;
        // Worker 0 is busy with a mark in transition, 1 is spinning, 2 is asleep.
        let seen = pool(at, 0, |_| 5).unwrap();
        assert_eq!(seen.word, 2 << 32 | 3 << 24 | 1 << 16 | 2 << 8 | 1);
        assert_eq!((seen.eligible, seen.limit), (4, 1));
        assert_eq!(pool(at, 0, |_| 0).unwrap().limit, 0, "spinning");
        assert_eq!(pool(at, 0, |_| 1).unwrap().limit, 0, "only the busy worker has a mark");
        assert_eq!(pool(at, 1, |_| 5), None);
        header[4] = 0;
        assert_eq!(pool(header.as_ptr() as usize, 0, |_| 5), None, "stopped");
        header[4] = 1;
        header[2] = 9 << 32;
        assert_eq!(pool(header.as_ptr() as usize, 0, |_| 5), None);
    }
}
