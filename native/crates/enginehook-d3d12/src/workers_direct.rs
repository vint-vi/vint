//! VINT, 2026-12-30. Scheduling for Direct only. One reserved slot for
//! synchronous reads, including helpers. Separate queues prevent a geometry
//! burst from standing ahead of a CPU read. Upload staging is independently
//! bounded by DirectStorage. Only a queue worker may wait for decoder space.

use super::{BACKGROUND_ROOM, Inner, Job, MIN_WORKERS, Once, Pool, Priority, Refusal, SHARED, SHARED_STARTED, State, Taken, WAITED_ROOM, background_limit, run, worker_count};
use enginehook_telemetry::count;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[cfg(test)]
#[path = "workers_direct_tests.rs"]
mod tests;

const MAX_AGE: Duration = Duration::from_millis(2);
pub(crate) const TEXTURE_BYTES: u64 = 64 << 20;

/// Keep the software storage tests independent of tests of the Full pool.
#[cfg(test)]
pub(crate) fn archive_test_pool() -> Result<&'static Pool, Refusal> {
    static TEST: std::sync::OnceLock<Result<Pool, Refusal>> = std::sync::OnceLock::new();
    TEST.get_or_init(|| Pool::start_placed(4, 2, "direct-test", false, Some(8))).as_ref().map_err(|e| *e)
}

/// Configure once, before any component asks for the shared play pool. Both
/// counts come from the host CPU sets available to this process.
pub fn configure_direct(logical: usize, physical: usize) -> Result<(), Refusal> {
    let mut fresh = false;
    let pool = SHARED.get_or_init(|| {
        fresh = true;
        let workers = worker_count(logical).min(physical.max(MIN_WORKERS));
        Pool::start_placed(workers, background_limit(workers), "vint-direct", true, Some(physical))
    });
    if !fresh {
        return Err(SHARED_STARTED);
    }
    let pool = pool.as_ref().map_err(|e| *e)?;
    tracing::info!(logical, physical, workers = pool.workers(), texture_workers = pool.texture_limit(), "Direct decoder limits");
    Ok(())
}

struct Read {
    job: Once,
    bytes: u32,
    coarse: bool,
    queued: Instant,
}

impl Read {
    fn new(job: Once, bytes: u32, coarse: bool) -> Self {
        Self { job, bytes, coarse, queued: Instant::now() }
    }
}

/// Once the head reaches the age limit it cannot be skipped by another
/// small read. Bound the search too, even during a whole city load.
fn pick(queue: &mut VecDeque<Read>) -> Option<Read> {
    if queue.front()?.queued.elapsed() >= MAX_AGE {
        return queue.pop_front();
    }
    let (index, _) = queue.iter().take(32).enumerate().min_by_key(|(_, r)| (!r.coarse, r.bytes))?;
    queue.remove(index)
}

#[derive(Default)]
pub(super) struct Schedule {
    workers: usize,
    running: usize,
    urgent_running: usize,
    urgent: VecDeque<Read>,
    cpu: VecDeque<Read>,
    geometry: VecDeque<Read>,
    textures: VecDeque<Read>,
    turn: usize,
    texture_limit: usize,
    texture_running: usize,
    texture_bytes: u64,
}

impl Schedule {
    pub(super) fn new(workers: usize, cores: usize) -> Self {
        let cap = match cores { 0..=6 => 1, 7..=8 => 2, _ => 4 };
        Self { workers, texture_limit: cap.min(workers.saturating_sub(1)), ..Self::default() }
    }

    pub(super) fn empty(&self) -> bool {
        self.urgent.is_empty() && self.cpu.is_empty() && self.geometry.is_empty() && self.textures.is_empty()
    }

    fn urgent(&mut self) -> Option<Taken> {
        if self.running == self.workers {
            return None;
        }
        let read = pick(&mut self.urgent)?;
        self.running += 1;
        self.urgent_running += 1;
        Some(Taken::Once(read.job, Priority::Urgent))
    }

    fn regular(&mut self) -> Option<Taken> {
        // Rotate across lanes. An empty lane costs no turn.
        for _ in 0..3 {
            let turn = self.turn;
            self.turn = (turn + 1) % 3;
            let read = match turn {
                0 => pick(&mut self.cpu),
                1 => pick(&mut self.geometry),
                _ if self.texture_running < self.texture_limit => pick(&mut self.textures),
                _ => None,
            };
            if let Some(read) = read {
                let priority = if turn == 2 {
                    self.texture_running += 1;
                    Priority::Texture(read.bytes)
                } else {
                    Priority::Waited
                };
                return Some(Taken::Once(read.job, priority));
            }
        }
        None
    }
}

impl State {
    pub(super) fn next(&mut self, inner: &Inner) -> Option<Taken> {
        if let Some(schedule) = &mut self.direct {
            if let Some(job) = schedule.urgent() {
                if schedule.urgent.len() + 1 == WAITED_ROOM {
                    inner.space.notify_all();
                }
                return Some(job);
            }
            if schedule.running == schedule.workers || schedule.running - schedule.urgent_running + 1 >= schedule.workers {
                return None;
            }
            if let Some(job) = schedule.regular() {
                schedule.running += 1;
                if schedule.cpu.len() + 1 == WAITED_ROOM || schedule.geometry.len() + 1 == WAITED_ROOM {
                    inner.space.notify_all();
                }
                return Some(job);
            }
        }
        let job = self.take_waited().or_else(|| {
            if self.background_running >= inner.background_limit {
                return None;
            }
            let task = self.background.pop_front()?;
            self.background_running += 1;
            Some(Taken::Once(task, Priority::Background))
        })?;
        if let Some(schedule) = &mut self.direct {
            schedule.running += 1;
        }
        Some(job)
    }
}

impl Inner {
    pub(super) fn finished(&self, priority: Priority) {
        let mut state = self.lock();
        if priority == Priority::Background {
            state.background_running -= 1;
        }
        if let Some(schedule) = &mut state.direct {
            schedule.running -= 1;
            if priority == Priority::Urgent {
                schedule.urgent_running -= 1;
            }
            if let Priority::Texture(bytes) = priority {
                schedule.texture_running -= 1;
                schedule.texture_bytes -= u64::from(bytes);
                self.space.notify_all();
            }
            if !schedule.empty() || !state.waited.is_empty() || !state.background.is_empty() || state.shutdown {
                self.ready.notify_one();
            }
        } else if !state.background.is_empty() || state.shutdown {
            self.ready.notify_one();
        }
    }
}

impl Pool {
    /// Queue workers post up to one wave of requests each. Wait only here
    /// if a future queue count grows past the current worst case.
    fn archive(&self, job: Once, bytes: u32, urgent: bool, geometry: bool) {
        let mut state = self.inner.lock();
        loop {
            let Some(schedule) = &mut state.direct else {
                state.waited.push_back(super::Entry::Once(job));
                break;
            };
            let queue = if urgent { &mut schedule.urgent } else if geometry { &mut schedule.geometry } else { &mut schedule.cpu };
            if queue.len() < WAITED_ROOM {
                queue.push_back(Read::new(job, bytes, false));
                count!(super::WAITED_POSTED, queue.len());
                break;
            }
            state = self.inner.space.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        drop(state);
        self.inner.ready.notify_one();
    }

    pub fn post_decode<J: Job>(&self, job: J, bytes: u32, urgent: bool) {
        self.archive(Once::new(job), bytes, urgent, false);
    }

    pub(crate) fn post_geometry<J: Job>(&self, job: J, bytes: u32) {
        self.archive(Once::new(job), bytes, false, true);
    }

    /// Only the title I/O worker waiting on a synchronous read calls this.
    /// The helper consumes one of the same slots as a pool thread.
    pub fn help_urgent(&self) -> bool {
        let Some(job) = self.inner.lock().direct.as_mut().and_then(Schedule::urgent) else { return false };
        self.inner.space.notify_all();
        run(job);
        self.inner.finished(Priority::Urgent);
        true
    }

    pub fn texture_limit(&self) -> usize {
        self.inner.lock().direct.as_ref().map_or(0, |s| s.texture_limit)
    }

    /// Nonblocking. Return ownership for a deferred retry when full.
    pub fn post_texture<J: Job>(&self, job: J, bytes: u32, coarse: bool) -> Result<(), J> {
        self.enqueue_texture(job, bytes, coarse, false)
    }

    /// VINT, 2026-12-31. Only the custom queue pump may wait for room,
    /// including the gap between a worker sending its result and returning
    /// its upload charge. A frame or submission thread never calls this.
    pub(crate) fn enqueue_texture<J: Job>(&self, job: J, bytes: u32, coarse: bool, wait: bool) -> Result<(), J> {
        let mut state = self.inner.lock();
        let schedule = loop {
            if state.shutdown || u64::from(bytes) > TEXTURE_BYTES {
                return Err(job);
            }
            let Some(schedule) = &mut state.direct else { return Err(job) };
            if schedule.textures.len() < BACKGROUND_ROOM && schedule.texture_bytes + u64::from(bytes) <= TEXTURE_BYTES {
                break schedule;
            }
            if !wait {
                return Err(job);
            }
            state = self.inner.space.wait(state).unwrap_or_else(|e| e.into_inner());
        };
        schedule.texture_bytes += u64::from(bytes);
        schedule.textures.push_back(Read::new(Once::new(job), bytes, coarse));
        drop(state);
        self.inner.ready.notify_one();
        Ok(())
    }
}
