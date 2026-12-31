//! Measuring build, and only in a run that asks (`--switch
//! storage-staging-watch=on`): whether the disk and the GPU work side by side
//! while content loads: what a larger staging would be judged by. Decides nothing.
//!
//! The runtime takes a request into its staging when the unpacked bytes of
//! those in it leave room for it, reads it, unpacks it and gives the room back.
//! It tells none of that. A thread looks once a
//! millisecond while loads are on their way at what is known: the bytes
//! handed over, the bytes this process read from disk, and the bytes whose
//! fence passed. Read and not landed is what the GPU has before it. Limits:
//! another read of the process counts as one of ours until nothing is on its
//! way; the GPU's part is "has work", not "runs", since its queue may stand
//! behind the frame's.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use enginehook_contract::plan::{Load, LoadLane};
use enginehook_telemetry::since;
use windows::Win32::Graphics::Direct3D12::ID3D12Fence;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, IO_COUNTERS};

/// Who works, while loads are on their way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Now {
    /// The disk reads and the GPU has content to unpack.
    Both,
    /// The disk reads, the GPU has nothing: it waits for the disk.
    Disk,
    /// The disk stands with loads left, the staging taken: it waits for the GPU.
    Full,
    /// The disk stands with loads left and room in the staging.
    Room,
    /// Everything is read; the GPU has the last of it.
    Last,
    /// Nothing read is left to unpack and nothing is being read.
    Neither,
}

const STATES: usize = 6;
const NAMES: [&str; STATES] = [
    "disk and GPU together",
    "disk alone (the GPU waits for it)",
    "GPU alone, staging taken (the disk waits for it)",
    "GPU alone, room in the staging",
    "GPU alone, everything read",
    "neither",
];

/// The disk counts as reading this long after its last bytes.
const READING: Duration = Duration::from_millis(2);
/// Fewer bytes than this are no work: an edge of the bookkeeping.
const LITTLE: u64 = 64 << 10;

/// A load on its way: its batch, what the disk reads for it and what it is
/// unpacked.
struct Going {
    value: u64,
    disk: u64,
    raw: u64,
}

/// One look.
struct Look {
    at: Instant,
    ticks: u64,
    /// Bytes this process read so far.
    read: u64,
    /// The value each queue's fence passed.
    done: [u64; LoadLane::COUNT],
}

#[derive(Default)]
struct State {
    going: [VecDeque<Going>; LoadLane::COUNT],
    /// Sums over `going`, and the most unpacked bytes there were.
    disk: u64,
    raw: u64,
    peak: u64,
    /// Of `disk`, the bytes read.
    arrived: u64,
    /// The last look's bytes read, when they last grew, and the state since.
    read: u64,
    grew: Option<Instant>,
    now: Option<(Now, Instant, u64)>,
    /// Per state the time, and what landed.
    time: [Duration; STATES],
    landed_disk: u64,
    landed_raw: u64,
    stopping: bool,
}

impl State {
    fn handed(&mut self, lane: usize, going: Going) {
        self.disk += going.disk;
        self.raw += going.raw;
        self.peak = self.peak.max(self.raw);
        self.going[lane].push_back(going);
    }

    fn look(&mut self, look: &Look, staging: u64) {
        let grown = look.read - self.read;
        self.read = look.read;
        if grown != 0 {
            self.grew = Some(look.at);
        }
        self.arrived = (self.arrived + grown).min(self.disk);
        for (going, done) in self.going.iter_mut().zip(look.done) {
            while let Some(load) = going.pop_front_if(|load| load.value <= done) {
                self.disk -= load.disk;
                self.raw -= load.raw;
                self.arrived = self.arrived.saturating_sub(load.disk);
                self.landed_disk += load.disk;
                self.landed_raw += load.raw;
            }
        }
        let reading = self.grew.is_some_and(|at| look.at - at <= READING);
        let work = self.arrived >= LITTLE;
        let left = self.disk - self.arrived >= LITTLE;
        let now = match (reading, work) {
            _ if self.going.iter().all(VecDeque::is_empty) => None,
            (true, true) => Some(Now::Both),
            (true, false) => Some(Now::Disk),
            (false, true) if left && self.raw > staging => Some(Now::Full),
            (false, true) if left => Some(Now::Room),
            (false, true) => Some(Now::Last),
            (false, false) => Some(Now::Neither),
        };
        if now != self.now.map(|(now, ..)| now) {
            self.book(look.at);
            self.now = now.map(|now| (now, look.at, look.ticks));
        }
        if now.is_none() {
            self.arrived = 0;
            self.grew = None;
        }
    }

    /// Ends the stretch that runs.
    fn book(&mut self, at: Instant) {
        let Some((now, from, ticks)) = self.now.take() else { return };
        self.time[now as usize] += at - from;
        match now {
            Now::Both => since!(super::STORAGE_BOTH, ticks),
            Now::Disk => since!(super::STORAGE_DISK_ALONE, ticks),
            Now::Full => since!(super::STORAGE_STAGING_FULL, ticks),
            Now::Room => since!(super::STORAGE_STAGING_ROOM, ticks),
            Now::Last => since!(super::STORAGE_LAST, ticks),
            Now::Neither => since!(super::STORAGE_NEITHER, ticks),
        }
    }

    fn line(&self, staging: u64) -> String {
        let busy: Duration = self.time.iter().sum();
        let rate = |bytes: u64| if busy.is_zero() { 0.0 } else { bytes as f64 / 1048576.0 / busy.as_secs_f64() };
        let parts: Vec<String> = NAMES.iter().zip(self.time).map(|(name, time)| format!("{name} {} ms", time.as_millis())).collect();
        format!(
            "DirectStorage so far, staging {} MiB: {} MiB read, {} unpacked in {} ms ({:.0} and {:.0} MiB/s), at most {} unpacked MiB on their way; {}",
            staging >> 20,
            self.landed_disk >> 20,
            self.landed_raw >> 20,
            busy.as_millis(),
            rate(self.landed_disk),
            rate(self.landed_raw),
            self.peak >> 20,
            parts.join(", "),
        )
    }
}

pub(super) struct Flow {
    staging: u64,
    state: Mutex<State>,
    wake: Condvar,
}

/// The fences the thread reads.
struct Fences(Vec<ID3D12Fence>);
// SAFETY: free-threaded D3D12 interfaces; only their completed value is read.
unsafe impl Send for Fences {}

/// The thread, ended and joined when this drops.
pub(super) struct Watch {
    flow: Arc<Flow>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.flow.lock().stopping = true;
        self.flow.wake.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What the disk reads for a range: whole pages.
fn pages(offset: u64, len: u32) -> u64 {
    (offset + u64::from(len)).next_multiple_of(4096) - (offset & !4095)
}

fn read_so_far() -> u64 {
    let mut io = IO_COUNTERS::default();
    // SAFETY: this process and an out record.
    let _ = unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut io) };
    io.ReadTransferCount
}

impl Flow {
    /// `None`: the run did not ask.
    pub(super) fn new(staging: u32) -> Option<Arc<Self>> {
        enginehook_telemetry::ab_on!("storage-staging-watch", false)
            .then(|| Arc::new(Self { staging: staging.into(), state: Mutex::default(), wake: Condvar::new() }))
    }

    pub(super) fn watch(self: &Arc<Self>, fences: Vec<ID3D12Fence>) -> Watch {
        let (flow, fences) = (Arc::clone(self), Fences(fences));
        let thread = std::thread::Builder::new().name("storage-flow".into()).spawn(move || flow.run(&fences));
        Watch { flow: Arc::clone(self), thread: Some(thread.expect("a measuring run has its thread")) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `load` was handed over in the batch `value` of `lane`.
    pub(super) fn handed(&self, lane: LoadLane, value: u64, load: &Load) {
        let mut state = self.lock();
        let idle = state.going.iter().all(VecDeque::is_empty);
        if idle {
            state.read = read_so_far();
        }
        state.handed(lane.index(), Going { value, disk: pages(load.offset, load.stored_len), raw: load.raw_len.into() });
        drop(state);
        if idle {
            self.wake.notify_one();
        }
    }

    fn run(&self, fences: &Fences) {
        let mut state = self.lock();
        loop {
            while !state.stopping && state.going.iter().all(VecDeque::is_empty) {
                state = self.wake.wait(state).unwrap_or_else(|p| p.into_inner());
            }
            if state.stopping {
                return;
            }
            // SAFETY: live fences; a removed device's proves nothing here.
            let done = std::array::from_fn(|i| fences.0.get(i).map_or(0, |fence| unsafe { fence.GetCompletedValue() }));
            state.look(&Look { at: Instant::now(), ticks: enginehook_telemetry::stamp(), read: read_so_far(), done }, self.staging);
            drop(state);
            std::thread::sleep(Duration::from_millis(1));
            state = self.lock();
        }
    }
}

/// The totals so far, for the log at the steps of the start. `None`: not open,
/// or the run did not ask.
pub(crate) fn line() -> Option<String> {
    let lane = super::state::open_lanes().next()?;
    let flow = lane.common.flow.as_ref()?;
    let line = flow.lock().line(flow.staging);
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    #[test]
    fn a_range_is_read_in_whole_pages() {
        assert_eq!([pages(0, 1), pages(4095, 2), pages(4096, 4096), pages(100, 8092)], [4096, 8192, 4096, 8192]);
    }

    /// Four loads of 4 MiB, 2 on disk, against a staging of 8.
    #[test]
    fn each_moment_says_who_works_and_who_waits() {
        let mut state = State::default();
        let start = Instant::now();
        for value in 1..=4 {
            state.handed(0, Going { value, disk: 2 * MIB, raw: 4 * MIB });
        }
        assert_eq!((state.raw, state.disk), (16 * MIB, 8 * MIB));
        let mut look = |ms: u64, read: u64, done: u64| {
            state.look(&Look { at: start + Duration::from_millis(ms), ticks: 1, read, done: [done, 0, 0] }, 8 * MIB);
            (state.now.map(|(now, ..)| now), state.time.map(|t| t.as_millis() as u64))
        };
        assert_eq!(look(0, 0, 0).0, Some(Now::Neither), "handed over, nothing read yet");
        assert_eq!(look(5, LITTLE / 2, 0).0, Some(Now::Disk));
        assert_eq!(look(8, 2 * MIB, 0).0, Some(Now::Both));
        assert_eq!(look(10, 4 * MIB, 0).0, Some(Now::Both));
        assert_eq!(look(13, 4 * MIB, 0).0, Some(Now::Full), "16 MiB unpacked on their way, the staging holds 8");
        assert_eq!(look(20, 4 * MIB, 2).0, Some(Now::Neither), "all that was read is unpacked");
        assert_eq!(look(21, 6 * MIB, 2).0, Some(Now::Both));
        assert_eq!(look(24, 6 * MIB, 2).0, Some(Now::Room), "8 MiB on their way fit");
        assert_eq!(look(26, 8 * MIB, 3).0, Some(Now::Both));
        assert_eq!(look(30, 8 * MIB, 3).0, Some(Now::Last));
        let (now, time) = look(33, 8 * MIB, 4);
        assert_eq!(now, None, "nothing on its way");
        assert_eq!(time, [5 + 3 + 4, 3, 7, 2, 3, 5 + 1]);
        let line = state.line(8 * MIB);
        assert!(line.contains("staging 8 MiB: 8 MiB read, 16 unpacked in 33 ms") && line.contains("at most 16 unpacked"), "{line}");
    }
}
