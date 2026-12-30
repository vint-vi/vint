//! What is written to the XInput pads, on a thread of its own: neither
//! XInput nor Windows.Gaming.Input says how long a write takes, and neither
//! takes a time limit. The thread that reads the pads only leaves here what
//! each motor is to do, so a driver that keeps a write holds up no reading:
//! else every button would stay as it was last read. SDL writes its pads the
//! same way (`SDL_hidapi_rumble.c`).

use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::motors::Motors;
use crate::{PADS, PadState};

/// A write that takes this long is named in the log.
const SLOW: Duration = Duration::from_secs(1);
/// How long the end of the game waits for the motors to rest.
const AT_THE_END: Duration = Duration::from_millis(250);

/// One write: the motors of a slot, with what finding its pad needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Order {
    pub motors: Motors,
    /// What the pad read as the order was given.
    pub pad: Option<PadState>,
    /// How many XInput slots held a pad.
    pub slots: usize,
    /// The slot is read through Microsoft GameInput's XInput.
    pub shim: bool,
}

/// What the writing thread is given to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Job {
    /// The pad of this slot went away.
    Gone(usize),
    Write(usize, Order),
    /// Every motor rests; `true`: XInput's own two as well.
    Rest(bool),
}

#[derive(Default)]
struct Wanted {
    gone: [bool; PADS],
    /// The newest order of each slot: one that was not written yet is replaced.
    orders: [Option<Order>; PADS],
    rest: Option<bool>,
    /// Since when a job is being done.
    busy: Option<Instant>,
    /// The slow write was named.
    named: bool,
}

impl Wanted {
    fn next(&mut self) -> Option<Job> {
        if let Some(xinput) = self.rest.take() {
            return Some(Job::Rest(xinput));
        }
        if let Some(slot) = (0..PADS).find(|&slot| self.gone[slot]) {
            self.gone[slot] = false;
            return Some(Job::Gone(slot));
        }
        (0..PADS).find_map(|slot| self.orders[slot].take().map(|order| Job::Write(slot, order)))
    }

    /// How long the write that goes on has taken, once per slow write.
    fn slow(&mut self, now: Instant) -> Option<Duration> {
        let took = now.duration_since(self.busy?);
        (took >= SLOW && !std::mem::replace(&mut self.named, true)).then_some(took)
    }
}

#[derive(Default)]
pub(super) struct Writer {
    wanted: Mutex<Wanted>,
    changed: Condvar,
}

impl Writer {
    fn wanted(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(crate::kept)
    }

    /// Leaves `order` for `slot`. Never waits for a write.
    fn order(&self, slot: usize, order: Order) {
        let mut wanted = self.wanted();
        wanted.orders[slot] = Some(order);
        let slow = wanted.slow(Instant::now());
        drop(wanted);
        self.changed.notify_all();
        if let Some(took) = slow {
            tracing::warn!(slot, ms = took.as_millis() as u64, "pad-motors-held: Windows has not come back from writing a pad's motors; the pad is still read, its vibration waits");
        }
    }

    /// The pad of `slot` is gone, and with it what it was to do.
    fn gone(&self, slot: usize) {
        let mut wanted = self.wanted();
        wanted.orders[slot] = None;
        wanted.gone[slot] = true;
    }

    /// Has every motor rest, and waits for it at most `limit`; `false`: a
    /// write did not come back in that time.
    fn rest(&self, xinput: bool, limit: Duration) -> bool {
        let mut wanted = self.wanted();
        *wanted = Wanted { rest: Some(xinput), busy: wanted.busy, named: wanted.named, ..Default::default() };
        self.changed.notify_all();
        let waits = |wanted: &mut Wanted| wanted.rest.is_some() || wanted.busy.is_some();
        !self.changed.wait_timeout_while(wanted, limit, waits).unwrap_or_else(crate::kept).1.timed_out()
    }

    /// Does the jobs as they come, for the life of the process.
    fn serve(&self, mut does: impl FnMut(Job)) -> ! {
        let mut wanted = self.wanted();
        loop {
            let Some(job) = wanted.next() else {
                wanted = self.changed.wait(wanted).unwrap_or_else(crate::kept);
                continue;
            };
            wanted.busy = Some(Instant::now());
            drop(wanted);
            does(job);
            wanted = self.wanted();
            wanted.busy = None;
            wanted.named = false;
            self.changed.notify_all();
        }
    }
}

/// The writer, once a motor was to run.
static WRITER: OnceLock<Option<&'static Writer>> = OnceLock::new();

fn started() -> Option<&'static Writer> {
    WRITER.get().copied().flatten()
}

/// Leaves the motors of `slot` to the writing thread, which starts with the
/// first order.
pub(super) fn order(slot: usize, order: Order) {
    let writer = WRITER.get_or_init(|| {
        let writer: &'static Writer = Box::leak(Box::default());
        let mut pads = super::trigger_motors::Matched::default();
        match std::thread::Builder::new().name("eh-pad-motors".into()).spawn(move || writer.serve(|job| super::carry_out(&mut pads, job))) {
            Ok(_) => Some(writer),
            Err(error) => {
                tracing::warn!(%error, "no vibration on XInput pads: the thread that writes it could not start");
                None
            }
        }
    });
    if let Some(writer) = writer {
        writer.order(slot, order);
    }
}

/// The pad of `slot` is gone: whatever comes next is matched anew.
pub(super) fn gone(slot: usize) {
    if let Some(writer) = started() {
        writer.gone(slot);
    }
}

/// Stops the motors as the game ends; without an order none ever ran.
pub(super) fn rest(xinput: bool) {
    if let Some(writer) = started()
        && !writer.rest(xinput, AT_THE_END)
    {
        tracing::warn!("pad-motors-held: the game ends without waiting any longer for a pad's motors");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn low(low: u16) -> Order {
        Order { motors: Motors { low, ..Motors::OFF }, pad: None, slots: 1, shim: false }
    }

    /// A writer whose every job says that it began and then waits to be let go.
    fn held() -> (&'static Writer, mpsc::Receiver<Job>, mpsc::Sender<()>) {
        let writer: &'static Writer = Box::leak(Box::default());
        let (began, jobs) = mpsc::channel();
        let (go, let_go) = mpsc::channel();
        std::thread::spawn(move || {
            writer.serve(|job| {
                let _ = began.send(job);
                let _ = let_go.recv();
            })
        });
        (writer, jobs, go)
    }

    const LONG: Duration = Duration::from_secs(10);

    #[test]
    fn a_write_that_does_not_come_back_holds_up_neither_orders_nor_the_end() {
        let (writer, jobs, go) = held();
        writer.order(0, low(1));
        assert_eq!(jobs.recv_timeout(LONG), Ok(Job::Write(0, low(1))));
        // The write goes on: these return all the same, and the newest counts.
        writer.order(0, low(2));
        writer.order(0, low(3));
        assert!(!writer.rest(true, Duration::from_millis(20)), "the end does not wait for ever");
        go.send(()).unwrap();
        assert_eq!(jobs.recv_timeout(LONG), Ok(Job::Rest(true)), "to rest goes before what was ordered");
        go.send(()).unwrap();
        assert!(writer.rest(false, LONG) || jobs.try_recv().is_ok());
    }

    #[test]
    fn the_newest_order_of_a_slot_is_the_one_written() {
        let mut wanted = Wanted::default();
        wanted.orders[1] = Some(low(1));
        wanted.orders[1] = Some(low(2));
        wanted.gone[1] = true;
        assert_eq!(wanted.next(), Some(Job::Gone(1)), "a pad that came is matched anew first");
        assert_eq!(wanted.next(), Some(Job::Write(1, low(2))));
        assert_eq!(wanted.next(), None);
    }

    #[test]
    fn a_slow_write_is_named_once() {
        let began = Instant::now();
        let mut wanted = Wanted { busy: Some(began), ..Default::default() };
        assert_eq!(wanted.slow(began + SLOW / 2), None);
        assert_eq!(wanted.slow(began + SLOW), Some(SLOW));
        assert_eq!(wanted.slow(began + SLOW * 2), None);
        assert_eq!(Wanted::default().slow(began), None, "nothing is being written");
    }
}
