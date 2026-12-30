//! Where the writer puts the next payloads: at the end of the data file, or
//! in a dead range of it.
//!
//! A conversion that supersedes payloads would otherwise grow the file by
//! everything it writes, although about as much dies. The rule for taking a
//! dead range again is the one of any store that never overwrites what a
//! reader may still open: no manifest that can be opened names it. So the
//! ranges are those the newest checkpoint does not name, once that checkpoint
//! is on the disk and the final manifest of the state before, with its copy,
//! is gone ([`super::Writer::manifest`]). What dies later is free after the
//! next checkpoint.
//!
//! The idea, not the code: the free pages of LMDB,
//! <https://github.com/LMDB/lmdb/blob/mdb.master/libraries/liblmdb/lmdb.h>.

/// How much the writer gathers for one write, how often it makes what it
/// wrote durable, and when dead ranges are worth taking.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pace {
    /// Appended payloads gather to this size and go out in one write.
    pub(crate) chunk: usize,
    /// Bytes written between two checkpoints.
    pub(crate) checkpoint: u64,
    /// Dead bytes for which the writer gives up the final manifest: less is
    /// left to the compaction.
    pub(crate) worth: u64,
    /// The shortest range taken: each one is a write of its own.
    pub(crate) range: u64,
    /// Steps until a test's crash.
    #[cfg(test)]
    pub(crate) steps: Option<usize>,
    /// The longest data file a test's volume holds.
    #[cfg(test)]
    pub(crate) capacity: Option<u64>,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            chunk: super::CHUNK,
            checkpoint: super::CHECKPOINT_BYTES,
            worth: 1 << 30,
            range: 16 << 10,
            #[cfg(test)]
            steps: None,
            #[cfg(test)]
            capacity: None,
        }
    }
}

/// The place of the writer in the data file.
pub(super) struct Spot {
    /// Where the next chunk lands.
    pub(super) at: u64,
    /// The end of the dead range it lands in; none at the file's end.
    until: Option<u64>,
    /// The length of the data file.
    pub(super) end: u64,
    /// The dead ranges left, length then offset, the longest last.
    ranges: Vec<(u64, u64)>,
}

impl Spot {
    pub(super) fn new(end: u64) -> Self {
        Self { at: end, until: None, end, ranges: Vec::new() }
    }

    /// Whether `len` bytes behind the `buffered` ones have to go elsewhere:
    /// past the end of this range, or into a range while at the file's end.
    pub(super) fn moves_on(&self, buffered: u64, len: u64) -> bool {
        match self.until {
            Some(until) => self.at + buffered + len > until,
            None => self.ranges.last().is_some_and(|r| r.0 >= len),
        }
    }

    /// Goes to the longest dead range, or to the file's end when it does not
    /// hold `len` bytes. Nothing may be buffered.
    pub(super) fn move_on(&mut self, len: u64) {
        match self.ranges.pop_if(|r| r.0 >= len) {
            Some((room, offset)) => (self.at, self.until) = (offset, Some(offset + room)),
            None => (self.at, self.until) = (self.end, None),
        }
    }

    /// Whether the next write makes the file longer.
    pub(super) fn grows(&self) -> bool {
        self.until.is_none()
    }

    /// `len` bytes were written at [`Self::at`].
    pub(super) fn wrote(&mut self, len: u64) {
        self.at += len;
        self.end = self.end.max(self.at);
    }

    /// Takes the dead ranges between `live` payloads (offset, length) that
    /// are at least `shortest` long, in place of those known before.
    pub(super) fn set_ranges(&mut self, mut live: Vec<(u64, u32)>, shortest: u64) {
        live.sort_unstable();
        self.ranges.clear();
        let mut at = 0;
        for (offset, len) in live.into_iter().chain([(self.end, 0)]) {
            if offset >= at + shortest {
                self.ranges.push((offset - at, at));
            }
            at = at.max(offset + u64::from(len));
        }
        self.ranges.sort_unstable();
        (self.at, self.until) = (self.end, None);
    }

    /// Only the file's end from here on: a manifest just written names, or
    /// one still there may name, what the ranges held.
    pub(super) fn append_only(&mut self) {
        self.ranges.clear();
        (self.at, self.until) = (self.end, None);
    }
}

#[cfg(test)]
#[path = "reuse/tests.rs"]
mod tests;
