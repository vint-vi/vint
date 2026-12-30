//! The rows (decode, shape, refusals), the installed calls, and the sums of
//! a batch as the rows of a second give them.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::{FORMS, Row, decode, shape};
use super::sums::{Before, Book, KINDS, Own, RECORDERS};
use super::*;

const ROWS: &str = include_str!("../../sites/record-phases.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_decode_and_other_rows_are_refused() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let all: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    assert_eq!(shape(&all), Ok(()));
    let of = |form| all.iter().find(|r| r.form == form).map(|r| (r.rva, r.target_rva, r.kind_offset)).unwrap();
    assert_eq!(of(Form::RecorderStartWait), (0x43C_4219, 0x17_84D0, None));
    assert_eq!(of(Form::RecorderOwnWait), (0x43C_4337, 0x2A_1BE0, None));
    assert_eq!(of(Form::RecorderList), (0x43C_430F, 0x43C_4370, Some(0x1C)));
    assert_eq!(of(Form::RecorderDone), (0x43C_4346, 0x5930, None));
    assert_eq!(of(Form::RenderStart), (0x43C_407A, 0x5930, None));
    assert_eq!(of(Form::RenderListWait), (0x43C_3D58, 0x17_84D0, None));
    assert_eq!(of(Form::RenderRecorderWait), (0x43C_3DA0, 0x17_84D0, None));
    assert_eq!(of(Form::RenderSerialList), (0x43C_3F6E, 0x43C_3890, Some(0x1C)));
    assert_eq!(of(Form::RenderSerialClose), (0x43C_3FC3, 0x6_0780, None));
    let parts: Vec<Form> = all.iter().filter(|r| r.budget_offset == Some(0x28)).map(|r| r.form).collect();
    assert_eq!(parts, [Form::RecorderList], "only the recorders' list has a word of parts");
    for (index, (_, form, _)) in FORMS.iter().enumerate() {
        assert_eq!(*form as usize, index, "the forms are in the order of the title's functions");
    }
    for skip in 0..all.len() {
        let mut rest = all.clone();
        let row = rest.remove(skip);
        assert!(shape(&rest).is_err(), "row {skip} missing");
        rest.extend([row, row]);
        assert!(shape(&rest).is_err(), "row {skip} twice");
        let mut changed = table.clone();
        changed.sites[skip].bytes[4] ^= 1;
        assert!(decode(&changed.sites[skip]).is_err(), "row {skip} changed");
        let mut other = table.clone();
        let list = matches!(all[skip].form, Form::RecorderList | Form::RenderSerialList);
        if list {
            other.sites[skip].fields.remove("kind_offset");
        } else {
            other.sites[skip].fields.insert("kind_offset".into(), Field::Int(0x1C));
        }
        assert_eq!(decode(&other.sites[skip]).err().map(|r| r.name()), Some("record-phases-site-row"), "row {skip}: only a list has a kind");
    }
}

struct FakeImage(usize);

impl FakeImage {
    fn new(table: &SiteTable) -> Self {
        // SAFETY: a fresh read-write allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 0x43d_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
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

static SEEN: AtomicUsize = AtomicUsize::new(0);

extern "system" fn stand_in(a: usize, b: usize, c: usize, d: usize) -> usize {
    SEEN.store(a ^ b ^ c ^ d, Relaxed);
    0x1234_5678_9ABC_DEF0
}

/// One test for everything that writes the seam's statics.
#[test]
fn another_image_or_other_bytes_are_refused_then_every_call_is_redirected_and_passes_on() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.0, &other).unwrap_err().name(), "record-phases-image-mismatch");
    let last = table.sites.last().unwrap();
    let (rva, bytes) = (last.rva.unwrap() as usize, last.bytes.clone());
    // SAFETY: inside the allocation, here and below.
    unsafe { ((image.0 + rva + 2) as *mut u8).write(!bytes[2]) };
    assert_eq!(install_table(&table, image.0, &table.image).unwrap_err().name(), "record-phases-site-bytes");
    for site in &table.sites[..table.sites.len() - 1] {
        assert_eq!(image.at(site.rva.unwrap() as usize, 5), &site.bytes[..], "nothing written before every check");
    }
    unsafe { ((image.0 + rva + 2) as *mut u8).write(bytes[2]) };
    install_table(&table, image.0, &table.image).expect("installed");
    for site in &table.sites {
        let live = image.at(site.rva.unwrap() as usize, 5);
        assert_eq!(live[0], 0xE8);
        assert_ne!(live[1..], site.bytes[1..], "{}", site.name);
    }
    assert_eq!((KIND_AT.load(Relaxed), BUDGET_AT.load(Relaxed)), (0x1C, 0x28));
    // The timers hand the title's function its arguments and give its answer back.
    for slot in &TITLE {
        slot.store(stand_in as *const () as usize, Relaxed);
    }
    let mut record = [0u32; 16];
    record[0x1C / 4] = 21;
    let entry = [record.as_ptr() as usize];
    let run = |timer: Call, first: usize| {
        let answer = std::thread::spawn(move || timer(first, 2, 4, 8)).join().unwrap();
        assert_eq!(answer, 0x1234_5678_9ABC_DEF0);
        assert_eq!(SEEN.load(Relaxed), first ^ 2 ^ 4 ^ 8);
    };
    for (_, form, timer) in FORMS {
        let first = match form {
            Form::RecorderList => entry.as_ptr() as usize,
            Form::RenderSerialList => record.as_ptr() as usize,
            _ => 1,
        };
        run(timer, first);
    }
}

fn rows_of(book: &Book, before: &mut Before, frames: u64) -> Vec<String> {
    let mut out = String::new();
    // One tick is one microsecond.
    book.rows(7, frames, 1.0, before, &mut out);
    out.lines().map(str::to_owned).collect()
}

#[test]
fn a_batch_gives_its_lists_its_waits_and_what_no_order_could_save() {
    let book = Box::new(Book::new());
    let (a, b) = (Own::new(), Own::new());
    let mut before = Before::default();
    // Both recorders waited 100 for the batch; the render thread opened it at 1000.
    book.asked(1000, 5);
    book.asked(1001, 5);
    book.began(&a, 910, 1010);
    book.began(&b, 920, 1020);
    // A: a list of kind 3 for 300, then one of kind 5 for 50 after its own wait of 20.
    book.listed(&a, 3, 1010, 1310, 0, 0, 0);
    book.waited(&a, 1310, 1330);
    book.listed(&a, 5, 1330, 1380, 0, 0, 0);
    // B: one list of kind 3 for 40, then the ring until the batch ends.
    book.listed(&b, 3, 1020, 1060, 0, 0, 0);
    book.ended(&a, 1400);
    book.ended(&b, 1400);
    book.list_waited(1300, 1310);
    book.recorder_waited(1390, 1401);
    book.recorder_waited(1401, 1402);
    let rows = rows_of(&book, &mut before, 60);
    let has = |row: &str| assert!(rows.iter().any(|r| r == row), "{row:?} not in {rows:#?}");
    has("7\tframes\tpresented\t60\t0\t0");
    has("7\tlist\t3\t2\t340\t300");
    has("7\tlist\t5\t1\t50\t50");
    has("7\trecorder\t0 lists\t2\t350\t0");
    has("7\trecorder\t0 own-waits\t1\t20\t0");
    has("7\trecorder\t0 at-ring\t1\t20\t0");
    has("7\trecorder\t0 between-batches\t1\t100\t100");
    has("7\trecorder\t1 lists\t1\t40\t0");
    has("7\trecorder\t1 at-ring\t1\t340\t0");
    // Span 402; the longest list is 300, an even share 195: floor 300.
    has("7\tbatch\tspan\t1\t402\t402");
    has("7\tbatch\tlists\t3\t390\t300");
    has("7\tbatch\tfloor\t1\t300\t0");
    has("7\tbatch\tover-floor\t1\t102\t0");
    has("7\trender\twaits-list\t1\t10\t0");
    has("7\trender\twaits-recorder\t2\t12\t0");
    has("7\tbetween-batches-below-us\t128\t2\t0\t0");
    has("7\tbatch-span-below-us\t512\t1\t0\t0");
    // The next second has only what it added: the stretch between two batches.
    book.asked(1500, 5);
    let rows = rows_of(&book, &mut before, 60);
    assert_eq!(rows, ["7\trender\tbetween-batches\t1\t98\t0"]);
}

#[test]
fn a_recorder_without_lists_counts_for_the_even_share() {
    let book = Box::new(Book::new());
    let owns: [Own; 5] = std::array::from_fn(|_| Own::new());
    for own in &owns {
        book.asked(0, 5);
        book.began(own, 0, 0);
    }
    // Four lists of 100 on four recorders, the fifth has none.
    for own in &owns[..4] {
        book.listed(own, 1, 0, 100, 0, 0, 0);
    }
    for own in &owns {
        book.ended(own, 100);
        book.recorder_waited(100, 130);
    }
    let rows = rows_of(&book, &mut Before::default(), 0);
    assert!(rows.contains(&"7\tbatch\tfloor\t1\t100\t0".to_owned()), "{rows:#?}");
    assert!(rows.contains(&"7\tbatch\tover-floor\t1\t30\t0".to_owned()), "{rows:#?}");
}

#[test]
fn a_kind_or_a_recorder_past_the_room_is_counted_in_the_last_row() {
    let book = Box::new(Book::new());
    let owns: Vec<Own> = (0..RECORDERS + 2).map(|_| Own::new()).collect();
    for own in &owns {
        book.began(own, 0, 0);
        book.listed(own, 9000, 0, 10, 0, 0, 0);
        book.ended(own, 10);
    }
    let rows = rows_of(&book, &mut Before::default(), 0);
    assert!(rows.contains(&format!("7\tlist\t{}\t{}\t{}\t10", KINDS - 1, RECORDERS + 2, 10 * (RECORDERS + 2))), "{rows:#?}");
    assert!(rows.contains(&format!("7\trecorder\t{} lists\t3\t30\t0", RECORDERS - 1)), "{rows:#?}");
}

#[test]
fn a_traced_frame_is_written_list_by_list_and_no_other() {
    let book = Box::new(Book::new());
    let own = Own::new();
    let rows = |book: &Book, read: &mut [u64; trace::LANES]| {
        let mut out = String::new();
        book.trace.rows(read, |ticks| ticks as f64, |ticks| ticks as f64, &mut out);
        out.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let mut read = [0u64; trace::LANES];
    // Frame 5 is not traced: no line.
    book.asked(100, 5);
    book.began(&own, 90, 110);
    book.listed(&own, 3, 110, 150, 0x1000, 30, 0);
    book.ended(&own, 160);
    book.list_waited(120, 150);
    book.recorder_waited(160, 170);
    assert!(rows(&book, &mut read).is_empty());
    // Frame 64 is: the second batch, every line with its number.
    book.asked(1000, 64);
    book.began(&own, 900, 1010);
    book.waited(&own, 1010, 1030);
    book.listed(&own, 78, 1030, 1400, 0x1030, 300, 0);
    book.listed(&own, 1, 1400, 1500, 0x1060, 100, 0);
    book.ended(&own, 1510);
    book.list_waited(1020, 1405);
    book.handed(7, 0, 1405, 1410, 0);
    book.recorder_waited(1500, 1515);
    let got = rows(&book, &mut read);
    assert_eq!(
        got,
        [
            "2\trec0\tstart-wait\t0\t0\t0x0\t0.0\t900.0\t1010.0\t0.0",
            "2\trec0\tlist\t0\t78\t0x1030\t20.0\t1030.0\t1400.0\t300.0",
            "2\trec0\tlist\t0\t1\t0x1060\t0.0\t1400.0\t1500.0\t100.0",
            "2\trec0\tdone\t0\t0\t0x0\t0.0\t\t1510.0\t0.0",
            "2\trender\topen\t64\t0\t0x0\t0.0\t\t1000.0\t0.0",
            "2\trender\tlist-wait\t1\t0\t0x0\t0.0\t1020.0\t1405.0\t0.0",
            "2\trender\thand-on\t2\t7\t0x0\t0.0\t1405.0\t1410.0\t0.0",
            "2\trender\trecorder-wait\t0\t0\t0x0\t0.0\t1500.0\t1515.0\t0.0",
            "2\trender\tclose\t0\t0\t0x0\t0.0\t\t1515.0\t0.0",
        ]
    );
    // Read once: nothing is written twice.
    assert!(rows(&book, &mut read).is_empty());
    assert!(trace::traced(65) && !trace::traced(66) && trace::traced(128));
}

#[test]
fn the_lists_the_render_thread_records_itself_are_summed_by_kind() {
    let book = Box::new(Book::new());
    let mut before = Before::default();
    book.serial(40, 100, 400);
    book.serial_closed(400, 450);
    book.serial(40, 500, 600);
    book.serial_closed(600, 620);
    book.serial(7, 700, 710);
    let rows = rows_of(&book, &mut before, 1);
    for row in ["7\tserial\t40\t2\t400\t300", "7\tserial-close\t40\t2\t70\t0", "7\tserial\t7\t1\t10\t10"] {
        assert!(rows.iter().any(|r| r == row), "{row} in {rows:?}");
    }
    assert!(rows_of(&book, &mut before, 1).iter().all(|r| !r.contains("serial")), "nothing new, no row");
}
