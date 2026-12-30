//! One thread looks for HID pads for every pad family in use (PlayStation,
//! generic), instead of one sleeping thread per family. It stays off the input
//! poll: a HID enumeration can take tens of milliseconds.
//!
//! It looks when Windows says a HID device came or went, not on a period: the
//! list of a PC's HID devices does not change while nobody touches a plug.
//! Two cases still look every [`SCAN`]: a device that is listed and does not
//! answer yet (a wireless adaptor whose pad is off gives no notice when the
//! pad comes on), and a system that cannot give the notice.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0_0,
    CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification, CR_SUCCESS, HCMNOTIFICATION,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::GUID_DEVINTERFACE_HID;

/// How often pads are looked for while a look may find more without a notice.
const SCAN: Duration = Duration::from_secs(2);

/// A family's look for its pads; `true` when a device was listed and did not
/// answer, so looking again later may find it.
pub(crate) type Scan = fn() -> bool;

static SCANS: Mutex<Vec<Scan>> = Mutex::new(Vec::new());

/// Times the set of HID devices changed (or a look was asked for).
static CHANGES: Mutex<u64> = Mutex::new(0);
static CHANGED: Condvar = Condvar::new();

/// Nobody reads the pads: no pad is looked for, and a reader ends at its next
/// report. Only a window of ours outside the game sets it ([`crate::desk`]).
static RESTING: AtomicBool = AtomicBool::new(false);

pub(crate) fn resting() -> bool {
    RESTING.load(Ordering::Acquire)
}

/// Rests, or reads again: then the pads are looked for at once.
pub(crate) fn rest(on: bool) {
    if RESTING.swap(on, Ordering::AcqRel) && !on {
        changed();
    }
}

fn changed() {
    *CHANGES.lock().unwrap_or_else(crate::kept) += 1;
    CHANGED.notify_all();
}

/// Windows calls this on one of its own threads when a HID interface comes or
/// goes. It only counts: the look happens on the waiting thread.
unsafe extern "system" fn notice(
    _: HCMNOTIFICATION,
    _: *const core::ffi::c_void,
    _: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    changed();
    0
}

/// Whether Windows tells of HID devices coming and going. Asked for once and
/// kept for the life of the process.
fn noticed() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface = CM_NOTIFY_FILTER_0_0 { ClassGuid: GUID_DEVINTERFACE_HID };
        let mut handle: HCMNOTIFICATION = std::ptr::null_mut();
        let answer =
            unsafe { CM_Register_Notification(&filter, std::ptr::null(), Some(notice), &mut handle) };
        if answer != CR_SUCCESS {
            tracing::info!(answer, "no notice of HID devices coming and going: pads are looked for every two seconds");
        }
        answer == CR_SUCCESS
    })
}

/// One waiter for changes of the HID devices.
pub(crate) struct Watch {
    seen: u64,
    /// The last wait ended on a change: a device can be listed a moment before
    /// it answers, so one more look follows a period later.
    settle: bool,
}

impl Watch {
    pub(crate) const fn new() -> Self {
        Self { seen: 0, settle: false }
    }

    /// Blocks until looking for pads can find something new: a HID device came
    /// or went; or a period passed and `retry` (a device did not answer), the
    /// last change is one period old, or Windows gives no notice.
    pub(crate) fn wait(&mut self, retry: bool) {
        let timed = retry || self.settle || !noticed();
        let changes = CHANGES.lock().unwrap_or_else(crate::kept);
        let same = |now: &mut u64| *now == self.seen;
        let changes = if timed {
            CHANGED.wait_timeout_while(changes, SCAN, same).unwrap_or_else(crate::kept).0
        } else {
            CHANGED.wait_while(changes, same).unwrap_or_else(crate::kept)
        };
        self.settle = *changes != self.seen;
        self.seen = *changes;
    }
}

/// Adds `scan` to the scanner (once per function) and runs a pass at once,
/// so a family's first pads are found without waiting.
pub(crate) fn want(scan: Scan) {
    static THREAD: OnceLock<()> = OnceLock::new();
    {
        let mut scans = SCANS.lock().unwrap_or_else(crate::kept);
        if scans.iter().any(|&known| std::ptr::fn_addr_eq(known, scan)) {
            return;
        }
        scans.push(scan);
    }
    let mut first = false;
    THREAD.get_or_init(|| {
        first = true;
        let started = std::thread::Builder::new().name("eh-pad-scan".into()).spawn(|| {
            let mut watch = Watch::new();
            loop {
                let scans = SCANS.lock().unwrap_or_else(crate::kept).clone();
                let mut retry = false;
                for scan in scans.into_iter().filter(|_| !resting()) {
                    retry |= scan();
                }
                watch.wait(retry);
            }
        });
        if let Err(error) = started {
            tracing::warn!(%error, "no HID pads: the thread looking for them could not start");
        }
    });
    if !first {
        changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_ends_the_wait_and_asks_for_one_more_look() {
        let mut watch = Watch::new();
        let before = *CHANGES.lock().unwrap();
        watch.seen = before;
        let waiter = std::thread::spawn(move || {
            let began = std::time::Instant::now();
            watch.wait(false);
            (watch, began.elapsed())
        });
        std::thread::sleep(Duration::from_millis(50));
        changed();
        let (watch, took) = waiter.join().unwrap();
        assert!(took < SCAN, "the change ended the wait, not the period: {took:?}");
        assert!(watch.settle, "a device may answer a moment after it is listed");
        // Other tests look for pads too: the count only goes up.
        assert_ne!(watch.seen, before);
    }
}
