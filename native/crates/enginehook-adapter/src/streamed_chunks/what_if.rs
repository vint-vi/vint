//! The reuse cache under other bounds, for the measuring build only: every
//! take and give of [`super::memory`] is replayed on counts alone, so one run
//! says how many bytes would come fresh from the OS under each bound.

use std::collections::VecDeque;

use super::memory::PAGE;

enginehook_telemetry::counters! {
    // Asks a cache of this many MiB could not serve (units = bytes). `-old`:
    // a full cache drops its oldest blocks; the others refuse the new one.
    pub FRESH_0 = "streamed-chunks/fresh-if-0";
    pub FRESH_8 = "streamed-chunks/fresh-if-8";
    pub FRESH_16 = "streamed-chunks/fresh-if-16";
    pub FRESH_32 = "streamed-chunks/fresh-if-32";
    pub FRESH_64 = "streamed-chunks/fresh-if-64";
    pub FRESH_8_OLD = "streamed-chunks/fresh-if-8-old";
    pub FRESH_16_OLD = "streamed-chunks/fresh-if-16-old";
    pub FRESH_32_OLD = "streamed-chunks/fresh-if-32-old";
}

/// One bound replayed: the classes (pages) waiting for reuse, oldest first.
struct Replay {
    bound: usize,
    drops_oldest: bool,
    free: VecDeque<u32>,
    bytes: usize,
}

impl Replay {
    const fn new(mib: usize, drops_oldest: bool) -> Self {
        Self { bound: mib << 20, drops_oldest, free: VecDeque::new(), bytes: 0 }
    }

    /// Whether a block of `class` pages was waiting; it is handed out.
    fn take(&mut self, class: usize) -> bool {
        let Some(at) = self.free.iter().rposition(|&c| c as usize == class) else { return false };
        self.free.remove(at);
        self.bytes -= class * PAGE;
        true
    }

    fn give(&mut self, class: usize) {
        let bytes = class * PAGE;
        while self.drops_oldest && self.bytes + bytes > self.bound {
            let Some(old) = self.free.pop_front() else { break };
            self.bytes -= old as usize * PAGE;
        }
        if self.bytes + bytes <= self.bound {
            self.free.push_back(class as u32);
            self.bytes += bytes;
        }
    }
}

/// Every bound replayed (kept in the cache, under its lock).
pub struct WhatIf([Replay; 8]);

impl WhatIf {
    pub const fn new() -> Self {
        Self([
            Replay::new(0, false),
            Replay::new(8, false),
            Replay::new(16, false),
            Replay::new(32, false),
            Replay::new(64, false),
            Replay::new(8, true),
            Replay::new(16, true),
            Replay::new(32, true),
        ])
    }

    /// Replays an ask of `class` pages; the counters take what each bound
    /// would have asked the OS.
    pub fn take(&mut self, class: usize) {
        let fresh = self.0.each_mut().map(|replay| !replay.take(class));
        let bytes = class * PAGE;
        let counters = [&FRESH_0, &FRESH_8, &FRESH_16, &FRESH_32, &FRESH_64, &FRESH_8_OLD, &FRESH_16_OLD, &FRESH_32_OLD];
        for (counter, _) in counters.into_iter().zip(fresh).filter(|(_, fresh)| *fresh) {
            counter.add(bytes as u64);
        }
    }

    /// Replays a whole block of a kept class given back.
    pub fn give(&mut self, class: usize) {
        for replay in &mut self.0 {
            replay.give(class);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_replay_refuses_or_drops_its_oldest() {
        let mib = |n: usize| (n << 20) / PAGE;
        let (mut keeps, mut drops) = (Replay::new(8, false), Replay::new(8, true));
        for replay in [&mut keeps, &mut drops] {
            assert!(!replay.take(mib(4)), "nothing waits at first");
            for class in [mib(4), mib(3), mib(2)] {
                replay.give(class);
            }
        }
        assert_eq!((keeps.bytes, drops.bytes), (7 << 20, 5 << 20));
        assert!(keeps.take(mib(4)) && !keeps.take(mib(2)));
        assert!(!drops.take(mib(4)) && drops.take(mib(2)) && drops.take(mib(3)));
        assert_eq!(drops.bytes, 0);
        let mut none = Replay::new(0, true);
        none.give(1);
        assert!(!none.take(1));
    }
}
