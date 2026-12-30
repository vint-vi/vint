//! The records behind a load ([`super::super::loads`]), at the uploader: how a
//! record finds its place, how held ones leave and who waits for them.

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use enginehook_contract::plan::LoadLane;

use super::super::loads::{Behind, Disk, Names};
use super::super::upload_order::Section;
use super::*;

/// Where a record goes: its lane, the order section of its resources and its
/// value.
pub(super) struct Place<'a> {
    pub lane: crate::locks::NativeGuard<'a, NativeLane>,
    pub section: Section<'a>,
    pub value: u64,
    /// `Some`: the record is held; `lane` is the held lane, whose guard is the
    /// submit lock.
    pub behind: Option<Behind>,
}

impl UploadTimeline {
    /// Binds the DirectStorage queues whose loads [`Self::loading`] names;
    /// a second binding is `storage-installed-twice`.
    pub fn bind_disks(&self, disks: [Disk; LoadLane::COUNT]) -> Result<(), Refusal> {
        self.loads.bind(disks)
    }

    /// A DirectStorage load into `region` of `resource` is on its way: `value`
    /// of `lane` proves it. A record that meets it before that is held. It
    /// takes no upload value: its proof is its own.
    pub fn loading(&self, lane: LoadLane, value: u64, resource: &ID3D12Resource, region: Region) {
        count!(UPLOAD_LOADS);
        self.loads.note(lane, value, resource.as_raw() as usize, region);
    }

    /// The place of a record of `names`. Lane, then order shards: a submit
    /// takes only lanes, one at a time.
    ///
    /// The loads are asked before the value is read. A held record of the
    /// resource that is not on the CPU any more was sent by a submit that had
    /// raised the open value past it, so a record that finds it gone reads a
    /// value that runs after it.
    pub(super) fn enter(&self, names: &Names) -> Place<'_> {
        let shards = || self.order.enter_reading(names.resources, names.reads, names.regions);
        loop {
            let lane = self.lane();
            let section = shards();
            if !self.loads.any() || self.loads.behind(names).is_none() {
                // Read inside the shards: a later record of one resource never
                // reads a smaller value; read under the lane: a submit that
                // raised it visits this lane after this record (contract
                // invariants 1, 2, 6).
                return Place { lane, section, value: self.open.load(Ordering::SeqCst), behind: None };
            }
            drop(section);
            drop(lane);
            // What was read of the disk may be old.
            self.loads.look();
            let lane = self.submit_lock();
            let section = shards();
            if let behind @ Some(_) = self.loads.behind(names) {
                // Above every value handed out, below every later one.
                let value = self.open.load(Ordering::SeqCst) + 1;
                self.open.store(value + 1, Ordering::SeqCst);
                return Place { lane, section, value, behind };
            }
            // Landed meanwhile: an ordinary record.
        }
    }

    /// Books the `count` oldest held records as sent at `first` and the values
    /// after it, which are signalled. Under the submit lock.
    pub(super) fn held_sent(&self, count: usize, first: u64) {
        let mut visible = 0;
        for sent in self.loads.sent(count, first) {
            count!(UPLOAD_HELD_SENT);
            enginehook_telemetry::since!(UPLOAD_HELD_TIME, sent.since);
            if sent.visible {
                visible += 1;
                self.visible[sent.engine.index()].fetch_max(sent.value, Ordering::AcqRel);
            }
            self.staging.tag(&sent.staging, sent.value);
        }
        self.loads.settled(count, visible);
    }

    /// Before an engine queue's lists: every held record they may read leaves
    /// the CPU, its disk waited for here. Not expected: the title reads what it
    /// copies out of a load only after that load's own status.
    #[cold]
    #[track_caller]
    pub(super) fn land_visible(&self) -> Result<(), Refusal> {
        while let Some(behind) = self.loads.before_visible() {
            count!(UPLOAD_VISIBLE_BEHIND_LOAD);
            self.wait_loads(behind)?;
            self.submit()?;
        }
        // One being sent by another thread: its value is known once that
        // submit ends.
        drop(self.submit_lock());
        Ok(())
    }

    /// Waits on the CPU for the loads in the way of every held record at or
    /// below `value`.
    #[track_caller]
    pub(super) fn land_upto(&self, value: u64) -> Result<(), Refusal> {
        self.wait_loads(self.loads.upto(value))
    }

    /// Waits on the CPU until the loads of `behind` are proven, as long as the
    /// disk takes; a failed one stops by its own name inside. A device removed
    /// meanwhile is [`DEVICE_LOST`], whatever name the disk's fence gives it.
    /// A long wait is said in the log, with the caller that needed the copy.
    #[track_caller]
    fn wait_loads(&self, behind: Behind) -> Result<(), Refusal> {
        if behind.is_none() {
            return Ok(());
        }
        let start = std::time::Instant::now();
        let waited = self.loads.wait(behind);
        crate::machine::disk_waits::note(start.elapsed(), std::panic::Location::caller());
        waited.map_err(|why| {
            // SAFETY: a live device; reads only.
            let removed = why == crate::storage::FENCE_FAILED || unsafe { self.device.GetDeviceRemovedReason() }.is_err();
            if removed {
                crate::removal::report(&self.device, "storage-proof");
                DEVICE_LOST
            } else {
                why
            }
        })
    }

    /// Whether `value` was given to a held record that has not run.
    pub(in crate::resource) fn holds(&self, value: u64) -> bool {
        self.loads.holds(value)
    }

    /// The clock of `engine`'s route for a failure report: its lists as they
    /// ran, or while a held record has not, the clock as last observed. Never
    /// submits, locks or waits.
    pub(in crate::resource) fn completed_report(&self, engine: Engine) -> u64 {
        if self.loads.unfinished() { self.completed_seen(engine) } else { self.ran(engine) }
    }
}

impl Uploader {
    /// Whether the record given `value` ran, whatever the held ones of others
    /// wait for: the question [`Self::wait_executed`] waits on. Unlike
    /// [`Self::executed`] it knows a held record's value for what it is.
    pub fn has_run(&self, value: u64) -> bool {
        let (engine, at) = Engine::of(value);
        at == 0 || (!self.timeline.holds(at) && self.timeline.ran(engine) >= at)
    }
}
