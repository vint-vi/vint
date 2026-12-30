//! The labels: which points each label value is reached at.

use super::stamp::{ENGINE_QUEUES, Stamp};

/// The title's labels (its free list bounds them).
pub const LABELS: usize = 128;
/// Writes kept per label. A wait older than all of them takes the oldest one
/// kept: also handed, so later but never stuck.
pub const KEPT: usize = 4;

/// One write that raised a label.
#[derive(Clone, Copy, Debug)]
pub struct Write {
    pub value: u64,
    /// The index of the queue that wrote it.
    pub(super) queue: usize,
    /// What a waiter waits for.
    pub(super) needs: Stamp,
    /// What whoever waited for `needs` runs after (`needs` included).
    pub(super) after: Stamp,
}

impl Write {
    const NONE: Self = Self { value: 0, queue: 0, needs: Stamp::EMPTY, after: Stamp::EMPTY };
}

#[derive(Clone, Copy)]
struct Row {
    /// Rising in value, the newest last; value 0: none.
    writes: [Write; KEPT],
    /// The last value each queue wrote.
    last: [u64; ENGINE_QUEUES],
}

/// Per label its recent writes. A label starts at 0 and means the highest
/// value written, whichever queue wrote it.
pub struct LabelTable {
    rows: Box<[Row]>,
}

impl Default for LabelTable {
    fn default() -> Self {
        Self::new()
    }
}

impl LabelTable {
    pub fn new() -> Self {
        Self { rows: vec![Row { writes: [Write::NONE; KEPT], last: [0; ENGINE_QUEUES] }; LABELS].into_boxed_slice() }
    }

    /// The first write kept that reaches `value`; `None`: nobody wrote it yet.
    pub fn resolve(&self, label: u8, value: u64) -> Option<&Write> {
        self.rows.get(usize::from(label))?.writes.iter().find(|write| write.value != 0 && write.value >= value)
    }

    /// The last write that raised `label`.
    pub fn newest(&self, label: u8) -> Option<&Write> {
        self.rows.get(usize::from(label))?.writes.last().filter(|write| write.value != 0)
    }

    /// Books `write`. One that does not raise the label is not kept: a wait
    /// for its value has an earlier write. `Err`: it is lower than the same
    /// queue's last value, which is the answer.
    pub(super) fn write(&mut self, label: u8, write: Write) -> Result<(), u64> {
        let row = &mut self.rows[usize::from(label)];
        let last = &mut row.last[write.queue];
        if write.value < *last {
            return Err(*last);
        }
        *last = write.value;
        if write.value > row.writes[KEPT - 1].value {
            row.writes.rotate_left(1);
            row.writes[KEPT - 1] = write;
        }
        Ok(())
    }
}
