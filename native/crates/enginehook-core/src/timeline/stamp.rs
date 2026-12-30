//! A set of points, at most one per clock.

use enginehook_contract::plan::LoadLane;

use crate::point::{Point, QueueId};

/// The engine queues: the direct queue and the four async compute queues.
pub const ENGINE_QUEUES: usize = 5;
/// Every clock something waits for: the engine queues, the uploader's two
/// routes and the DirectStorage lanes.
pub const CLOCKS: usize = ENGINE_QUEUES + 2 + LoadLane::COUNT;

const COPY: usize = ENGINE_QUEUES;
pub(super) const UPLOAD_DIRECT: usize = ENGINE_QUEUES + 1;
const STORAGE: usize = ENGINE_QUEUES + 2;

/// The index of an engine queue's clock; `None` for any other queue.
pub(super) fn engine(queue: QueueId) -> Option<usize> {
    match queue {
        QueueId::Direct => Some(0),
        QueueId::Compute(slot) if usize::from(slot) < ENGINE_QUEUES - 1 => Some(1 + usize::from(slot)),
        _ => None,
    }
}

/// The engine queue whose clock has index `at`.
pub(super) fn queue_at(at: usize) -> QueueId {
    if at == 0 { QueueId::Direct } else { QueueId::Compute((at - 1) as u8) }
}

/// The clock and the value of `point`; `None` for a compute slot out of range.
pub(super) fn clock_of(point: Point) -> Option<(usize, u64)> {
    Some(match point {
        Point::Queue(QueueId::Copy, value) => (COPY, value),
        Point::Queue(QueueId::UploadDirect, value) => (UPLOAD_DIRECT, value),
        Point::Queue(queue, value) => (engine(queue)?, value),
        Point::Storage(lane, value) => (STORAGE + lane.index(), value),
    })
}

/// The point at `value` on the clock with index `clock`.
pub(super) fn point_at(clock: usize, value: u64) -> Point {
    match clock {
        COPY => Point::Queue(QueueId::Copy, value),
        UPLOAD_DIRECT => Point::Queue(QueueId::UploadDirect, value),
        at if at >= STORAGE => Point::Storage(LoadLane::ALL[at - STORAGE], value),
        at => Point::Queue(queue_at(at), value),
    }
}

/// One value per clock; 0 names nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp([u64; CLOCKS]);

impl Stamp {
    pub const EMPTY: Self = Self([0; CLOCKS]);

    pub(super) fn at(&self, clock: usize) -> u64 {
        self.0[clock]
    }

    pub(super) fn set(&mut self, clock: usize, value: u64) {
        self.0[clock] = value;
    }

    pub(super) fn raise(&mut self, clock: usize, value: u64) {
        self.0[clock] = self.0[clock].max(value);
    }

    pub(super) fn join(&mut self, other: &Self) {
        for (mine, theirs) in self.0.iter_mut().zip(other.0) {
            *mine = (*mine).max(theirs);
        }
    }

    /// The clocks it names, with their values.
    pub(super) fn clocks(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.0.iter().copied().enumerate().filter(|(_, value)| *value != 0)
    }
}
