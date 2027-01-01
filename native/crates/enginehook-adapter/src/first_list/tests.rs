use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};

use super::install::{Row, decode, shape};
use super::ring::{Batch, QUEUE as SHAPE, Step, TWICE, step};
use super::*;

const ROWS: &str = include_str!("../../sites/first-list.toml");
const KIND: u32 = 0x4e;
const LOCK: usize = 0x4e9_b640;
const SPAN: usize = 0x9c3_e000;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

/// A queue of 128 places on its own. An entry is its number; `wanted` are
/// those of the kind.
struct Fake {
    places: [usize; 128],
    read: u32,
    write: u32,
    count: u32,
    batch: Batch,
    wanted: Vec<usize>,
}

impl Fake {
    /// An empty queue whose last take was at `read`.
    fn at(read: u32) -> Fake {
        Fake { places: [0; 128], read, write: read, count: 0, batch: Batch::NEW, wanted: Vec::new() }
    }

    fn put(&mut self, entries: impl IntoIterator<Item = usize>) {
        for entry in entries {
            self.write = (self.write + 1) % 128;
            self.places[self.write as usize] = entry;
            self.count += 1;
        }
    }

    /// The hook and then the title's own take.
    fn take(&mut self, may_move: bool) -> Result<(Step, usize), Refusal> {
        let kind = |entry: usize| if self.wanted.contains(&entry) { KIND } else { 1 };
        let done = step(&mut self.places, self.read, self.count, &mut self.batch, KIND, kind, || may_move)?;
        self.read = (self.read + 1) % 128;
        self.count -= 1;
        Ok((done, self.places[self.read as usize]))
    }

    fn all(&mut self, may_move: bool) -> Vec<usize> {
        (0..self.count).map(|_| self.take(may_move).unwrap().1).collect()
    }
}

#[test]
fn the_list_goes_first_and_the_others_keep_their_order_from_every_place() {
    for read in 0..128 {
        for behind in 0..8 {
            let mut queue = Fake::at(read);
            queue.put(1..=8);
            queue.put([0; 5]);
            queue.wanted = vec![behind + 1];
            let mut wanted = vec![behind + 1];
            wanted.extend((1..=8).filter(|entry| *entry != behind + 1));
            wanted.extend([0; 5]);
            assert_eq!(queue.all(true), wanted, "last take at {read}, {behind} behind");
            assert_eq!(queue.batch, Batch::NEW, "the empty entries end the batch");
        }
    }
}

#[test]
fn a_whole_ring_is_moved_and_nothing_else_is_touched() {
    let mut queue = Fake::at(77);
    queue.put(1..=128);
    queue.wanted = vec![128];
    assert_eq!(queue.take(true), Ok((Step::First(127), 128)));
    assert_eq!(queue.all(true), (1..=127).collect::<Vec<_>>());
}

#[test]
fn already_next_is_a_move_of_nothing() {
    let mut queue = Fake::at(3);
    queue.put([7, 8, 0]);
    queue.wanted = vec![7];
    let before = queue.places;
    assert_eq!(queue.take(true), Ok((Step::First(0), 7)));
    assert_eq!(queue.places, before);
}

#[test]
fn a_batch_without_it_is_left_alone() {
    let mut queue = Fake::at(126);
    queue.put([1, 2, 3, 0, 0]);
    assert_eq!(queue.all(true), [1, 2, 3, 0, 0]);
}

#[test]
fn it_is_found_when_the_render_thread_puts_it_later() {
    let mut queue = Fake::at(0);
    queue.wanted = vec![5];
    queue.put([1, 2, 3]);
    assert_eq!(queue.take(true), Ok((Step::Nothing, 1)));
    queue.put([4, 5, 6]);
    assert_eq!(queue.take(true), Ok((Step::First(3), 5)));
    assert_eq!(queue.all(true), [2, 3, 4, 6]);
    // The workers had emptied the queue before it came.
    let mut queue = Fake::at(0);
    queue.wanted = vec![5];
    queue.put([1]);
    assert_eq!(queue.take(true), Ok((Step::Nothing, 1)));
    queue.put([5]);
    assert_eq!(queue.take(true), Ok((Step::First(0), 5)));
}

#[test]
fn it_never_passes_the_empty_entries_of_the_batch_before() {
    let mut queue = Fake::at(0);
    queue.wanted = vec![9, 19];
    queue.put([1, 9, 0, 0, 11, 19, 12]);
    assert_eq!(queue.all(true), [9, 1, 0, 0, 19, 11, 12]);
}

#[test]
fn two_of_the_kind_in_a_batch_are_refused() {
    let mut queue = Fake::at(0);
    queue.wanted = vec![2, 4];
    queue.put([1, 2, 3, 4]);
    assert_eq!(queue.take(true), Err(TWICE));
    // The second put after the first was taken.
    let mut queue = Fake::at(0);
    queue.wanted = vec![2, 4];
    queue.put([2]);
    assert_eq!(queue.take(true), Ok((Step::First(0), 2)));
    queue.put([4]);
    assert_eq!(queue.take(true), Err(TWICE));
}

#[test]
fn it_is_asked_once_a_batch_whether_it_may_move() {
    let mut queue = Fake::at(0);
    queue.wanted = vec![3];
    queue.put([1, 2, 3, 0]);
    assert_eq!(queue.take(false), Ok((Step::Stays(2), 1)));
    assert_eq!(queue.take(true), Ok((Step::Nothing, 2)), "not asked again");
    assert_eq!(queue.all(true), [3, 0], "its own take is no second one");
    // Left in its place and another behind it, or before it.
    for (wanted, takes) in [([3, 4], 3), ([3, 2], 1)] {
        let mut queue = Fake::at(0);
        queue.wanted = vec![3];
        queue.put([1, 2, 3, 4]);
        assert_eq!(queue.take(false), Ok((Step::Stays(2), 1)));
        queue.wanted = wanted.to_vec();
        for _ in 1..takes {
            assert!(queue.take(false).is_ok());
        }
        assert_eq!(queue.take(false), Err(TWICE));
    }
}

#[test]
fn words_that_are_no_queue_are_refused() {
    let mut places = [1usize; 128];
    let mut asked = |read, count| {
        let mut batch = Batch::NEW;
        step(&mut places, read, count, &mut batch, KIND, |_| 1, || true)
    };
    assert_eq!(asked(128, 1), Err(SHAPE));
    assert_eq!(asked(0, 0), Err(SHAPE), "a take with nothing in the queue");
    assert_eq!(asked(0, 129), Err(SHAPE));
    assert_eq!(asked(127, 128), Ok(Step::Nothing));
}

#[test]
fn the_rows_decode_and_rows_that_name_other_addresses_are_refused() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<Row<'_>> = table.sites.iter().map(|site| decode(site).expect("decodes")).collect();
    assert_eq!(shape(&rows), Ok(()));
    let refused = |site: &_| decode(site).err().map(|refusal| refusal.name());
    for (at, site) in table.sites.iter().enumerate() {
        let mut changed = site.clone();
        *changed.bytes.last_mut().unwrap() ^= 1;
        assert_eq!(refused(&changed), Some("first-list-site-row"), "{} changed", site.name);
        for key in ["lock_rva", "places_rva", "target_rva", "read_rva", "count_rva", "places"] {
            if let Some(Field::Int(value)) = site.fields.get(key) {
                let mut other = site.clone();
                other.fields.insert(key.into(), Field::Int(value + 8));
                assert_eq!(refused(&other), Some("first-list-site-row"), "{} {key}", site.name);
            }
        }
        for key in site.fields.keys() {
            let mut other = site.clone();
            other.fields.remove(key);
            assert_eq!(refused(&other), Some("first-list-site-row"), "{} without {key}", site.name);
        }
        let mut rest = rows.clone();
        let row = rest.remove(at);
        assert!(shape(&rest).is_err(), "{} missing", site.name);
        rest.extend([row, row]);
        assert!(shape(&rest).is_err(), "{} twice", site.name);
    }
}

/// Memory in the shape of the title's image, with its queue. Never freed.
struct FakeImage(usize);

impl FakeImage {
    fn new(table: &SiteTable) -> Self {
        // SAFETY: a fresh read-write allocation; its pages cost only when touched.
        let base = unsafe { VirtualAlloc(std::ptr::null(), SPAN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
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

static LOCKED: AtomicUsize = AtomicUsize::new(0);

extern "system" fn title_lock(lock: usize) -> usize {
    LOCKED.store(lock, Relaxed);
    0x55
}

/// One test for everything that writes the seam's statics.
#[test]
fn refusals_write_nothing_and_the_installed_take_locks_first_and_moves_only_when_told() {
    let table = table();
    // Kept to the process's end: the seam's facts name it, and the tests of the
    // recorders' timers call into the seam.
    let image = FakeImage::new(&table);
    let take_at = table.sites.iter().find(|site| site.name == "take").unwrap();
    let untouched = || image.at(take_at.rva.unwrap() as usize, 5) == &take_at.bytes[..];
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.0, &other).unwrap_err().name(), "first-list-image-mismatch");
    let wrap = (image.0 + 0x43c_4322) as *mut u8;
    // SAFETY: inside the allocation, here and below.
    unsafe { wrap.write(0) };
    assert_eq!(install_table(&table, image.0, &table.image).unwrap_err().name(), "first-list-site-bytes");
    assert!(untouched());
    unsafe { wrap.write(0xc7) };
    install_table(&table, image.0, &table.image).expect("installed");
    assert!(!untouched());
    assert_eq!(image.at(0x43c_42ac, 1), [0xe8]);
    let queue = *QUEUE.get().unwrap();
    let wanted = Queue {
        lock: image.0 + LOCK,
        places: image.0 + 0x9c3_ba30,
        len: 128,
        read: image.0 + 0x9c3_be4c,
        count: image.0 + 0x9c3_be50,
        recorders: image.0 + 0x9c3_d660,
        kind_at: 8,
        kind: KIND,
    };
    assert_eq!(queue, wanted);

    // The title's lock function: a jump to the test's.
    #[cfg(target_arch = "x86_64")]
    {
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
        let code: Vec<u8> = [&[0x48, 0xb8][..], &(title_lock as *const () as usize).to_le_bytes(), &[0xff, 0xe0]].concat();
        let mut old = 0;
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), queue.lock as *mut u8, code.len());
            assert_ne!(VirtualProtect(queue.lock as *const _, code.len(), PAGE_EXECUTE_READWRITE, &mut old), 0);
        }
        let entries = [[0u32, 0, 1, 0], [0, 0, KIND, 0]];
        let word = |at: usize| unsafe { &*(at as *const AtomicU32) };
        word(queue.count).store(3, Relaxed);
        word(queue.recorders).store(5, Relaxed);
        let places = unsafe { std::slice::from_raw_parts_mut(queue.places as *mut usize, 4) };
        places[1..3].copy_from_slice(&[entries[0].as_ptr() as usize, entries[1].as_ptr() as usize]);
        let before = places.to_vec();
        assert_eq!(take(0x1234), 0x55, "the lock's own answer");
        assert_eq!(LOCKED.load(Relaxed), 0x1234);
        let moved = vec![before[0], before[2], before[1], before[3]];
        assert_eq!(places, if ON { moved } else { before });
    }
}

#[cfg(feature = "telemetry")]
#[test]
fn a_changed_word_is_named_by_its_offset_with_its_first_pair() {
    use super::inputs::{Differences, What, differ};
    let mut found = Differences::default();
    let (old, mut now) = ([0u8; 16], [0u8; 16]);
    differ(&mut found, (What::Entity, 6), 16, &old, &now);
    assert!(found.rows.is_empty());
    now[9] = 1;
    differ(&mut found, (What::Entity, 6), 16, &old, &now);
    now[9] = 2;
    differ(&mut found, (What::Entity, 6), 16, &old, &now);
    assert_eq!(found.rows.into_iter().collect::<Vec<_>>(), [((What::Entity, 6, 8), (2, 0, 0x100))]);
}

#[cfg(feature = "telemetry")]
#[test]
fn a_changed_word_of_an_array_is_named_by_its_offset_in_a_record() {
    use super::inputs::{Differences, What, differ};
    let mut found = Differences::default();
    let (old, mut now) = ([0u8; 192], [0u8; 192]);
    now[76] = 1;
    now[140] = 2;
    differ(&mut found, (What::BodyMatrices, 6), 64, &old, &now);
    assert_eq!(found.rows.into_iter().collect::<Vec<_>>(), [((What::BodyMatrices, 6, 12), (2, 0, 1))]);
}
