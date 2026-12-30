use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::{CALL_OP, COUNT_OP, EVENT_OP, Form, decode};
use super::threads::Waiting;
use super::*;

const ROWS: &str = include_str!("../../sites/pipeline-jobs.toml");
/// The record that ends a test's thread.
const END: usize = usize::MAX;

#[test]
fn creates_run_in_the_order_asked() {
    let waiting = Waiting::new();
    for record in [5, 3, 9] {
        waiting.post(record);
    }
    assert_eq!([waiting.next(), waiting.next(), waiting.next()], [5, 3, 9]);
}

/// Twenty creates asked for in one frame while none of them ends: every post
/// returns, eight run, and the rest follow when they end.
#[test]
fn a_post_never_waits_for_a_create() {
    let waiting = Waiting::new();
    let (started, starts) = channel();
    let (go, gate) = channel::<()>();
    let gate = Mutex::new(gate);
    std::thread::scope(|s| {
        for _ in 0..8 {
            let started = started.clone();
            let (waiting, gate) = (&waiting, &gate);
            s.spawn(move || {
                loop {
                    let record = waiting.next();
                    if record == END {
                        return;
                    }
                    started.send(record).unwrap();
                    gate.lock().unwrap().recv().unwrap();
                }
            });
        }
        (0..20).for_each(|record| waiting.post(record));
        let first: HashSet<_> = (0..8).map(|_| starts.recv().unwrap()).collect();
        assert_eq!(first, (0..8).collect(), "the oldest eight");
        assert!(starts.try_recv().is_err(), "the others wait");
        (0..20).for_each(|_| go.send(()).unwrap());
        assert_eq!((0..12).map(|_| starts.recv().unwrap()).collect::<HashSet<_>>(), (8..20).collect());
        (0..8).for_each(|_| waiting.post(END));
    });
}

/// Creates that end while others are posted, from several recorders: each one
/// runs once.
#[test]
fn no_create_is_lost_between_posts_and_ends() {
    for round in 0..200usize {
        let waiting = Waiting::new();
        let runs: Vec<_> = (0..64).map(|_| AtomicUsize::new(0)).collect();
        std::thread::scope(|s| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        loop {
                            match waiting.next() {
                                END => return,
                                record => runs[record].fetch_add(1, Ordering::Relaxed),
                            };
                        }
                    })
                })
                .collect();
            let posters: Vec<_> = (0..4)
                .map(|poster| {
                    let waiting = &waiting;
                    s.spawn(move || {
                        for n in 0..16 {
                            waiting.post(poster * 16 + n);
                            (0..(round * 7 + n * 31) % 200).for_each(|_| std::hint::spin_loop());
                        }
                    })
                })
                .collect();
            posters.into_iter().for_each(|p| p.join().unwrap());
            threads.iter().for_each(|_| waiting.post(END));
        });
        assert!(runs.iter().all(|r| r.load(Ordering::Relaxed) == 1));
    }
}

#[test]
fn a_record_of_ours_comes_back_and_the_titles_is_left_to_it() {
    let mut records = records::Records::default();
    let taken: Vec<_> = (0..40).map(|_| records.take()).collect();
    assert_eq!(taken.iter().collect::<HashSet<_>>().len(), 40, "more than the title's 32, none waited for");
    let mut title = [0u64; 8];
    assert!(!records.has(title.as_mut_ptr().cast()) && records.has(taken[7]));
    assert!(!records.give(title.as_mut_ptr().cast()));
    assert!(taken.iter().all(|r| records.give(*r)));
    assert!(!records.give(taken[0]), "given once");
    assert!(taken.contains(&records.take()), "used again");
}

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_decode() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    let forms = [Form::Take { thread_call: THREAD_AT }, Form::Post, Form::Give { count: COUNT_AT, event: EVENT_AT }];
    assert_eq!(rows.iter().map(|r| r.form).collect::<Vec<_>>(), forms);
    assert_eq!(rows.iter().map(|r| r.target).collect::<Vec<_>>(), [0xf9_fbd0, 0xf9_fbc0, 0x69_9390]);
}

#[test]
fn a_row_naming_another_function_or_form_is_refused() {
    for (row, key, value) in [(1, "target_rva", Field::Int(0x10)), (0, "form", Field::Str("give".into())), (2, "form", Field::Str("weigh".into()))] {
        let mut table = table();
        table.sites[row].fields.insert(key.into(), value);
        assert_eq!(decode(&table.sites[row]).err().map(|r| r.name()), Some("pipeline-jobs-site-row"));
    }
}

/// The title's own uses of its thread function, the count and the event.
const THREAD_AT: usize = 0x1ad_0e7e;
const COUNT_AT: usize = 0x69_93a9;
const EVENT_AT: usize = 0x69_93bd;

struct FakeImage(usize);

impl FakeImage {
    fn new(table: &SiteTable) -> Self {
        // SAFETY: a fresh read-write allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 0x248_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for site in &table.sites {
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(site.bytes.as_ptr(), (base + site.rva.unwrap() as usize) as *mut u8, site.bytes.len()) };
        }
        for (at, op) in [(THREAD_AT, &CALL_OP[..]), (COUNT_AT, &COUNT_OP[..]), (EVENT_AT, &EVENT_OP[..])] {
            // SAFETY: inside the allocation; the operand stays 0.
            unsafe { std::ptr::copy_nonoverlapping(op.as_ptr(), (base + at) as *mut u8, op.len()) };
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
fn install_changes_the_calls_only() {
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.0, &table.image).expect("installed");
    for site in &table.sites {
        let now = image.at(site.rva.unwrap() as usize, 5);
        assert_eq!(now[0], 0xE8);
        assert_ne!(now, &site.bytes[..]);
    }
    assert_eq!(image.at(COUNT_AT, 4), COUNT_OP);
    let slots = [&threads::CREATE, &records::COUNT, &records::EVENT].map(|s| s.load(Ordering::Relaxed) - image.0);
    assert_eq!(slots, [THREAD_AT + 5, COUNT_AT + 8, EVENT_AT + 7], "the operands, read from the title's own code");
}

#[test]
fn another_image_or_other_bytes_are_refused_and_nothing_is_written() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.0, &other).unwrap_err().name(), "pipeline-jobs-image-mismatch");
    // SAFETY: inside the allocation.
    unsafe { ((image.0 + COUNT_AT) as *mut u8).write(0x49) };
    assert_eq!(install_table(&table, image.0, &table.image).unwrap_err().name(), "pipeline-jobs-site-bytes");
    assert!(table.sites.iter().all(|s| image.at(s.rva.unwrap() as usize, 5) == &s.bytes[..]));
}
