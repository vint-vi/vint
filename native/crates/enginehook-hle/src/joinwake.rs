//! VINT, 2026-12-30. Report the blocking part of main-thread task graph
//! joins. See vint-hle/src/joinwake.rs for the matching pool layout. The
//! title's wait import is already timed. Never install a new title hook,
//! consume a sleep mark, or signal a worker here.

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The build for which the join return address and pool layout are known.
pub const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const JOIN_RETURN: usize = 0x0509_898d;
const POOLS: usize = 0x071b_fd00;
const STRIDE: usize = 0x40;
const QUEUE_STRIDE: usize = 0x6008;

/// Installed only for the measured build above. An unknown pool is zero,
/// distinguishable from a valid pool with no work by its worker count.
pub fn sample(sleep_mask: fn(usize) -> u8) -> Option<[u64; 2]> {
    let base = crate::runtime::main_image()?;
    if enginehook_seam::stack::title_callers()[0] != base.checked_add(JOIN_RETURN)? {
        return None;
    }
    let pools = base.checked_add(POOLS)?;
    Some(std::array::from_fn(|i| pool(pools + i * STRIDE, i, sleep_mask).unwrap_or(0)))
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

fn pool(at: usize, index: usize, sleep_mask: fn(usize) -> u8) -> Option<u64> {
    let mut header = [0; 7];
    read(at, &mut header)?;
    let [wlo, whi, qlo, qhi, id, n, levels] = header;
    let workers = wlo as usize | (whi as usize) << 32;
    let queues = qlo as usize | (qhi as usize) << 32;
    if workers == 0 || queues == 0 || id as usize != index || !(1..=8).contains(&n) || levels >= 16 {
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
    Some(
        queued << 32
            | u64::from(n) << 24
            | u64::from(busy.count_ones()) << 16
            | u64::from(asleep.count_ones()) << 8
            | u64::from((asleep & !busy).count_ones()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_spinning_and_busy_from_idle_workers_marked_asleep() {
        let mut workers = [0u32; 3 * STRIDE / 4];
        workers[0x10 / 4] = 1;
        let queue = [1u32, u32::MAX];
        let mut header = [workers.as_ptr() as usize, queue.as_ptr() as usize, 3 << 32, 0];
        let at = header.as_ptr() as usize;
        // Worker 0 is busy with a mark in transition, 1 is spinning, 2 is asleep.
        assert_eq!(pool(at, 0, |_| 5), Some(2 << 32 | 3 << 24 | 1 << 16 | 2 << 8 | 1));
        assert_eq!(pool(at, 0, |_| 0), Some(2 << 32 | 3 << 24 | 1 << 16));
        assert_eq!(pool(at, 1, |_| 5), None);
        header[2] = 9 << 32;
        assert_eq!(pool(header.as_ptr() as usize, 0, |_| 5), None);
    }
}
