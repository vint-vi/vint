use std::sync::atomic::AtomicBool;

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
use windows_sys::Win32::System::Threading::{CreateEventA, INFINITE, SetEvent, WaitForSingleObject};

use super::install::{Form, decode};
use super::*;

/// The longest look of a worker.
const LONGEST: Duration = Duration::from_micros(LOOKS[0] as u64);

const ROWS: &str = include_str!("../../sites/job-wake.toml");
const SLEEP_RVA: usize = 0x221_c3b9;
const WAKE_RVA: usize = 0x4da_42a7;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

/// A worker of a queue of our own, with a real auto-reset event.
struct Fake {
    flag: AtomicU32,
    running: AtomicU32,
    mark: AtomicU32,
    event: usize,
    signals: AtomicUsize,
}

impl Fake {
    fn new() -> Self {
        // SAFETY: an unnamed auto-reset event.
        let event = unsafe { CreateEventA(std::ptr::null(), 0, 0, std::ptr::null()) } as usize;
        assert_ne!(event, 0);
        Fake { flag: AtomicU32::new(0), running: AtomicU32::new(1), mark: AtomicU32::new(0), event, signals: AtomicUsize::new(0) }
    }

    fn worker(&self) -> Worker<'_> {
        Worker { flag: &self.flag, running: &self.running, mark: &self.mark, event: self.event, queue: 0, index: 0 }
    }

    fn signal(&self) {
        // SAFETY: our live event.
        assert_ne!(unsafe { SetEvent(self.event as _) }, 0);
    }

    fn sleep(&self, spin: Duration) {
        // SAFETY: our live event.
        self.worker().sleep(spin, |event| assert_eq!(unsafe { WaitForSingleObject(event as _, INFINITE) }, WAIT_OBJECT_0));
    }

    /// The title's waker: only a worker whose flag is 0 is woken.
    fn wake(&self) {
        if self.flag.load(Ordering::SeqCst) == 0 {
            self.flag.store(1, Ordering::Relaxed);
            self.worker().wake(|_| {
                self.signals.fetch_add(1, Ordering::Relaxed);
                self.signal();
            });
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        // SAFETY: our event, no waiter left.
        unsafe { CloseHandle(self.event as _) };
    }
}

#[test]
fn a_flag_set_before_the_sleep_costs_no_system_call() {
    let fake = Fake::new();
    fake.wake();
    fake.worker().sleep(Duration::ZERO, |_| panic!("the worker slept"));
    assert_eq!((fake.signals.load(Ordering::Relaxed), fake.mark.load(Ordering::Relaxed)), (0, 0));
}

#[test]
fn a_left_over_signal_does_not_end_the_next_sleep() {
    let fake = Fake::new();
    fake.signal();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            fake.sleep(Duration::ZERO);
            done.store(true, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(30));
        assert!(!done.load(Ordering::SeqCst));
        fake.wake();
    });
    assert_eq!(fake.signals.load(Ordering::Relaxed), 1);
}

#[test]
fn the_titles_stop_ends_a_sleep_without_the_flag() {
    for spin in [Duration::ZERO, LONGEST] {
        let fake = Fake::new();
        std::thread::scope(|s| {
            s.spawn(|| fake.sleep(spin));
            std::thread::sleep(Duration::from_millis(5));
            fake.running.store(0, Ordering::SeqCst);
            fake.signal();
        });
        assert_eq!((fake.flag.load(Ordering::Relaxed), fake.mark.load(Ordering::Relaxed)), (0, 0));
    }
}

/// Jobs pushed by two threads, taken by one worker that sleeps as the title's
/// does: a lost wake would leave a job behind and hang.
#[test]
fn no_wake_is_lost_between_two_pushers_and_a_worker() {
    const JOBS: usize = 40_000;
    for spin in [Duration::ZERO, Duration::from_nanos(200), LONGEST] {
        let fake = Fake::new();
        fake.flag.store(1, Ordering::SeqCst);
        let ready = AtomicUsize::new(0);
        let take = || ready.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok();
        std::thread::scope(|s| {
            for pusher in 0..2usize {
                let (fake, ready) = (&fake, &ready);
                s.spawn(move || {
                    for job in 0..JOBS {
                        ready.fetch_add(1, Ordering::SeqCst);
                        fake.wake();
                        for _ in 0..(job * 7 + pusher * 13) % 90 {
                            std::hint::spin_loop();
                        }
                    }
                });
            }
            let mut done = 0;
            while done < 2 * JOBS {
                if take() {
                    done += 1;
                    continue;
                }
                fake.flag.swap(0, Ordering::SeqCst);
                if take() {
                    done += 1;
                    fake.flag.store(1, Ordering::SeqCst);
                    continue;
                }
                fake.sleep(spin);
            }
        });
        assert_eq!(ready.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn the_record_is_read_as_the_title_lays_it_out() {
    #[repr(align(64))]
    struct Bytes([u8; 64]);
    let mut queue = Bytes([0; 64]);
    queue.0[off::QUEUE_ID] = 1;
    queue.0[off::QUEUE_RUNNING] = 1;
    let mut record = Bytes([0; 64]);
    record.0[off::QUEUE..off::QUEUE + 8].copy_from_slice(&(queue.0.as_ptr() as usize).to_le_bytes());
    record.0[off::EVENT] = 0x44;
    record.0[off::INDEX] = 7;
    record.0[off::FLAG] = 1;
    // SAFETY: a record and queue of the title's layout.
    let worker = unsafe { Worker::of(record.0.as_ptr()) };
    assert_eq!((worker.queue, worker.event, worker.flag.load(Ordering::Relaxed), worker.running.load(Ordering::Relaxed)), (1, 0x44, 1, 1));
    assert!(std::ptr::eq(worker.mark, &MARKS[WORKERS + 7].0));
}

#[test]
fn only_a_pc_with_a_core_per_worker_looks() {
    assert!(looks_on(16) && looks_on(32));
    assert!(!looks_on(12));
}

#[test]
fn a_worker_woken_earlier_never_looks_shorter() {
    assert!(LOOKS.windows(2).all(|pair| pair[0] >= pair[1]));
}

#[test]
fn the_rows_decode() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    assert_eq!((rows[0].form, rows[0].rva, rows[0].target_rva), (Form::Sleep, SLEEP_RVA, 0x17_84d0));
    assert_eq!((rows[1].form, rows[1].rva, rows[1].target_rva), (Form::Wake, WAKE_RVA, 0x5930));
}

#[test]
fn a_row_naming_another_thunk_or_form_is_refused() {
    for (key, value) in [("target_rva", Field::Int(0x5931)), ("form", Field::Str("wake".into()))] {
        let mut table = table();
        table.sites[0].fields.insert(key.into(), value);
        assert_eq!(decode(&table.sites[0]).err().map(|r| r.name()), Some("job-worker-wake-site-row"));
    }
}

struct FakeImage(usize);

impl FakeImage {
    fn new(table: &SiteTable) -> Self {
        // SAFETY: a fresh read-write allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 0x4db_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for site in &table.sites {
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(site.bytes.as_ptr(), (base + site.rva.unwrap() as usize) as *mut u8, site.bytes.len()) };
        }
        FakeImage(base)
    }

    fn at(&self, rva: usize, len: usize) -> &[u8] {
        // SAFETY: inside the allocation.
        unsafe { std::slice::from_raw_parts((self.0 + rva) as *const u8, len) }
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.0 as *mut _, 0, MEM_RELEASE) };
    }
}

#[test]
fn install_changes_the_argument_and_the_call_only() {
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.0, &table.image).expect("installed");
    let sleep = image.at(SLEEP_RVA, 9);
    assert_eq!(sleep[..5], [0x48, 0x89, 0xF1, 0x90, 0xE8]);
    assert_ne!(sleep[5..], table.sites[0].bytes[5..]);
    let wake = image.at(WAKE_RVA, 15);
    assert_eq!(wake[..11], [0x48, 0x8D, 0x44, 0x18, 0x00, 0x89, 0xD5, 0x48, 0x89, 0xC1, 0xE8]);
    assert_ne!(wake[11..], table.sites[1].bytes[11..]);
}

#[test]
fn another_image_or_other_bytes_are_refused_and_nothing_is_written() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.0, &other).unwrap_err().name(), "job-worker-wake-image-mismatch");
    // SAFETY: inside the allocation.
    unsafe { ((image.0 + WAKE_RVA) as *mut u8).write(0x49) };
    assert_eq!(install_table(&table, image.0, &table.image).unwrap_err().name(), "job-worker-wake-site-bytes");
    assert_eq!(image.at(SLEEP_RVA, 9), &table.sites[0].bytes[..]);
}
