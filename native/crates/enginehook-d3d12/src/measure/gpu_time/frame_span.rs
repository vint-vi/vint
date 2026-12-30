//! One queue's GPU time per presented frame (`frame-times.tsv`), the pure
//! part: the executes a timer reads back, in submission order, folded per
//! frame index into the span from the first begin to the last end and the
//! busy time inside it. It reads the timestamps the timers already place at
//! command-list boundaries (`stamps`, `on`): no timestamp is added.

/// A finished frame of one queue, in GPU ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameGpu {
    pub frame: u64,
    /// First begin to last end of the timed executes (`None`: none timed).
    pub span: Option<u64>,
    /// Sum of the timed executes' intervals.
    pub busy: u64,
    /// Executes without a usable pair.
    pub untimed: u32,
}

/// The frame being folded (frame 0: none yet).
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameSpan {
    frame: u64,
    first: u64,
    last: u64,
    busy: u64,
    untimed: u32,
}

impl FrameSpan {
    /// Folds one read execute of `frame` with its (begin, end) pair (`None`
    /// or a torn pair: untimed). Answers the previous frame once an execute
    /// of a newer one arrives. An older frame index (not expected: reads come
    /// in submission order) folds into the current frame.
    pub fn fold(&mut self, frame: u64, pair: Option<(u64, u64)>) -> Option<FrameGpu> {
        let done = (frame > self.frame && self.frame != 0).then(|| self.finished());
        if frame > self.frame {
            *self = Self { frame, ..Self::default() };
        }
        match pair.and_then(|(begin, end)| super::interval(begin, end).map(|ticks| (begin, end, ticks))) {
            Some((begin, end, ticks)) => {
                self.first = if self.first == 0 { begin } else { self.first.min(begin) };
                self.last = self.last.max(end);
                self.busy += ticks;
            }
            None => self.untimed += 1,
        }
        done
    }

    fn finished(&self) -> FrameGpu {
        FrameGpu {
            frame: self.frame,
            span: (self.first != 0 && self.last >= self.first).then(|| self.last - self.first),
            busy: self.busy,
            untimed: self.untimed,
        }
    }
}

#[cfg(test)]
#[path = "tests_frame_span.rs"]
mod tests;
