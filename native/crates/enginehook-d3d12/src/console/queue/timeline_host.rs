//! The D3D12 side of [`enginehook_core::timeline`]: the native calls of the
//! five engine queues, each made where the timeline says.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_core::point::{Point, QueueId};
use enginehook_core::timeline::{ENGINE_QUEUES, Host, Refused};
use enginehook_telemetry::{count, timed};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12CommandQueue, ID3D12Fence};

use super::clock::QueueClock;
use super::ledger;
use crate::error::{Error, Result};
use crate::present::PresentCall;
use crate::queue::{Queue, QueueKindTag};
use crate::resource::upload::UploadTimeline;
use crate::resource::upload_queues::Boarded;

/// The host refused a call the timeline made.
pub const HOST: &str = "timeline-host";
/// A point on a clock no queue or fence was given for.
pub const NO_CLOCK: &str = "timeline-no-clock";

const REMOVED: u64 = u64::MAX;

/// What an item of an engine queue does.
pub(crate) enum Work {
    /// One `ExecuteCommandLists` of closed lists.
    Lists(Vec<Option<ID3D12CommandList>>),
    /// The `Present` call; the timeline gives it back to its caller.
    Present(PresentCall),
}

/// One engine queue as the timeline drives it, whichever kind it is.
pub(crate) trait Clock: Send + Sync {
    fn owner(&self) -> &ID3D12CommandQueue;
    fn fence(&self) -> &ID3D12Fence;
    fn execute(&self, lists: &[Option<ID3D12CommandList>]) -> Result<()>;
    fn signal(&self, value: u64) -> Result<()>;
}

/// An engine queue and its clock.
pub(crate) struct EngineQueue<K: QueueKindTag> {
    pub queue: Arc<Queue<K>>,
    pub clock: QueueClock<K>,
}

impl<K: QueueKindTag + Send + Sync> Clock for EngineQueue<K> {
    fn owner(&self) -> &ID3D12CommandQueue {
        self.queue.raw()
    }

    fn fence(&self) -> &ID3D12Fence {
        self.clock.fence()
    }

    fn execute(&self, lists: &[Option<ID3D12CommandList>]) -> Result<()> {
        #[cfg(not(feature = "shader-capture"))]
        return self.queue.execute(lists);
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::execute(self.queue.raw(), lists, &mut |lists| self.queue.execute(lists))
    }

    fn signal(&self, value: u64) -> Result<()> {
        self.clock.signal(value)
    }
}

/// The engine queues' clocks, by the timeline's queue index.
pub(crate) type Clocks = [Option<Arc<dyn Clock>>; ENGINE_QUEUES];

/// The index of `queue` in [`Clocks`]; past the end for a queue that is none.
pub(crate) fn index(queue: QueueId) -> usize {
    match queue {
        QueueId::Direct => 0,
        QueueId::Compute(slot) => 1 + usize::from(slot),
        QueueId::Copy | QueueId::UploadDirect => ENGINE_QUEUES,
    }
}

/// The clocks the timeline's points name. A timeline value is the fence's own
/// value on every clock.
pub(crate) struct Queues<'a> {
    pub clocks: &'a Clocks,
    /// The fences of the two upload routes, once an uploader is bound.
    pub uploads: Option<[&'a ID3D12Fence; 2]>,
    /// The uploader whose direct lists may ride in an execute of the direct
    /// queue (`resource::upload_queues`, "ride").
    pub riders: Option<&'a UploadTimeline>,
    /// Per engine queue the newest value of the copy route it was handed a
    /// wait for.
    pub waited_uploads: &'a [AtomicU64; ENGINE_QUEUES],
    /// Emptied list vectors, for the next items.
    pub spare: &'a mut Vec<Vec<Option<ID3D12CommandList>>>,
    /// Lists not executed yet: the next ones of the queue join them when no
    /// call comes between (contract, rule 2).
    pub open: Option<(QueueId, Vec<Option<ID3D12CommandList>>)>,
    /// The uploads in front of the open lists, signalled behind them.
    pub aboard: Option<Boarded<'a>>,
}

fn refused(name: &'static str, detail: String) -> Refused {
    Refused { name, detail }
}

fn host(queue: QueueId, what: &str, error: &Error) -> Refused {
    refused(HOST, format!("{what} {queue}: {error}"))
}

impl<'a> Queues<'a> {
    fn clock(&self, queue: QueueId) -> std::result::Result<&'a dyn Clock, Refused> {
        self.clocks.get(index(queue)).and_then(Option::as_deref).ok_or_else(|| refused(NO_CLOCK, format!("queue={queue}")))
    }

    fn fence(&self, point: Point) -> std::result::Result<(&'a ID3D12Fence, u64), Refused> {
        match (point, self.uploads) {
            (Point::Queue(QueueId::Copy, value), Some([copy, _])) => Ok((copy, value)),
            (Point::Queue(QueueId::UploadDirect, value), Some([_, direct])) => Ok((direct, value)),
            (Point::Queue(QueueId::Copy | QueueId::UploadDirect, _) | Point::Storage(..), _) => {
                Err(refused(NO_CLOCK, format!("point={point:?}")))
            }
            (Point::Queue(queue, value), _) => Ok((self.clock(queue)?.fence(), value)),
        }
    }

    /// Executes the open lists and hands the uploads that are aboard; before
    /// every other call of the host.
    fn flush(&mut self) -> std::result::Result<(), Refused> {
        self.close()?;
        self.riders.map_or(Ok(()), UploadTimeline::send_alone).map_err(|why| host(QueueId::UploadDirect, "execute", &why))
    }

    /// Executes the open lists.
    fn close(&mut self) -> std::result::Result<(), Refused> {
        let Some((queue, mut lists)) = self.open.take() else {
            return Ok(());
        };
        let clock = self.clock(queue)?;
        #[cfg(feature = "telemetry")]
        crate::measure::sync_trace::call(Some(clock.owner()), format_args!("Execute(lists={})", lists.len()));
        timed!(crate::console::labels::QUEUE_EXECUTE_TIME, clock.execute(&lists)).map_err(|why| host(queue, "execute", &why))?;
        lists.clear();
        self.spare.push(lists);
        self.aboard.take().map_or(Ok(()), Boarded::executed).map_err(|why| host(QueueId::UploadDirect, "signal", &why))
    }

    /// The uploads aboard, for a call of `queue` that starts now.
    fn boarded(&self, queue: QueueId) -> Option<Boarded<'a>> {
        // Taken already: the open lists have them in front.
        let riders = self.riders.filter(|_| queue == QueueId::Direct && self.aboard.is_none())?;
        riders.boarded()
    }
}

impl Host for Queues<'_> {
    type Work = Work;

    fn wait(&mut self, queue: QueueId, point: Point) -> std::result::Result<(), Refused> {
        self.flush()?;
        let (native, (fence, value)) = (self.clock(queue)?.owner(), self.fence(point)?);
        #[cfg(feature = "diagnostics")]
        crate::measure::gpu_waits::wait(native, fence, value);
        #[cfg(feature = "telemetry")]
        crate::measure::sync_trace::call(Some(native), format_args!("Wait({point:?})"));
        // SAFETY: a live queue and fence; the GPU waits, the CPU does not.
        timed!(crate::queue::GPU_WAIT_TIME, unsafe { native.Wait(fence, value) })
            .map_err(|why| refused(HOST, format!("wait {queue} {point:?}: {why}")))?;
        match point {
            Point::Queue(QueueId::Copy, value) => {
                count!(crate::queue::WAIT_UPLOAD);
                self.waited_uploads[index(queue)].fetch_max(value, Ordering::Release);
            }
            Point::Queue(QueueId::UploadDirect, _value) => {
                count!(crate::queue::WAIT_UPLOAD_DIRECT);
                #[cfg(feature = "telemetry")]
                if let Some(riders) = self.riders {
                    riders.waited(_value);
                }
            }
            _ => count!(crate::queue::WAIT_QUEUE),
        }
        ledger::waited(native, point);
        #[cfg(feature = "telemetry")]
        {
            super::inner_signals::track(index(queue), super::inner_signals::Track::broke);
            if let Point::Queue(of, value) = point {
                super::inner_signals::track(index(of), |track| track.waited(value));
            }
        }
        crate::measure::gpu_time::note_wait(native, fence, value, None);
        Ok(())
    }

    fn run(&mut self, queue: QueueId, work: Work) -> std::result::Result<(), Refused> {
        match work {
            Work::Lists(mut lists) => {
                #[cfg(feature = "telemetry")]
                super::inner_signals::track(index(queue), super::inner_signals::Track::ran);
                if let Some(mut aboard) = self.boarded(queue) {
                    // A call of their own with the title's lists behind them:
                    // what is open does not get an upload in its middle.
                    self.close()?;
                    let mut call = self.spare.pop().unwrap_or_default();
                    aboard.move_into(&mut call);
                    call.append(&mut lists);
                    self.spare.push(lists);
                    (self.open, self.aboard) = (Some((queue, call)), Some(aboard));
                    return Ok(());
                }
                if let Some((_, open)) = self.open.as_mut().filter(|(of, _)| *of == queue) {
                    count!(crate::console::labels::LABEL_EXECUTES_JOINED);
                    open.append(&mut lists);
                    self.spare.push(lists);
                    return Ok(());
                }
                self.flush()?;
                self.open = Some((queue, lists));
                Ok(())
            }
            Work::Present(_) => Err(refused(HOST, format!("a present was handed to {queue} as work"))),
        }
    }

    fn signal(&mut self, queue: QueueId, value: u64) -> std::result::Result<(), Refused> {
        self.flush()?;
        let clock = self.clock(queue)?;
        if queue == QueueId::Direct {
            timed!(crate::queue::SIGNAL_ORDER_DIRECT, clock.signal(value))
        } else {
            timed!(crate::queue::SIGNAL_ORDER_COMPUTE, clock.signal(value))
        }
        .map_err(|why| host(queue, "signal", &why))?;
        #[cfg(feature = "telemetry")]
        crate::measure::sync_trace::call(Some(clock.owner()), format_args!("Signal({queue}#{value})"));
        #[cfg(feature = "telemetry")]
        if let Some(Some(kind)) = super::inner_signals::track(index(queue), |track| track.signalled(value)) {
            use super::inner_signals::Kind;
            let direct = u64::from(queue == QueueId::Direct);
            match kind {
                Kind::JoinUnwaited => count!(crate::queue::INNER_JOIN_UNWAITED, direct),
                Kind::JoinWaited => count!(crate::queue::INNER_JOIN_WAITED, direct),
                Kind::Alone => count!(crate::queue::INNER_ALONE, direct),
            }
        }
        Ok(())
    }

    /// A removed device has proved nothing: the wait is handed, and whoever
    /// reads the device next stops with the removal's own report.
    fn completed(&mut self, point: Point) -> std::result::Result<u64, Refused> {
        // SAFETY: a live fence.
        let value = unsafe { self.fence(point)?.0.GetCompletedValue() };
        Ok(if value == REMOVED { 0 } else { value })
    }

    fn asked(&mut self, queue: QueueId, label: u8, value: u64) {
        if let Ok(clock) = self.clock(queue) {
            ledger::asked(clock.owner(), label, value);
        }
    }

    fn wrote(&mut self, queue: QueueId, label: u8, value: u64) -> std::result::Result<(), Refused> {
        self.flush()?;
        if let Ok(clock) = self.clock(queue) {
            ledger::wrote(clock.owner(), label, value);
            crate::measure::gpu_time::note_signal(clock.owner(), label);
            #[cfg(feature = "telemetry")]
            count!(crate::queue::LABEL_SIGNALS_UNWAITED, crate::measure::sync_trace::label_signalled(label));
        }
        Ok(())
    }

    fn handed_all(&mut self) -> std::result::Result<(), Refused> {
        self.flush()
    }
}

#[cfg(test)]
#[path = "tests_timeline_host.rs"]
mod tests;
