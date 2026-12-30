use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::{Form, ROWS as TABLE, decode};
use super::rows::{End, Rows, Want};
use super::*;

/// The title's own call of its create, and the create.
const CALL_AT: usize = 0xb5_ac2b;
const CREATE_AT: usize = 0x247_9760;
const MISSING_AT: usize = 0x3_2781;
const LOOP_AT: usize = 0x3_268c;

fn table() -> SiteTable {
    SiteTable::parse(TABLE).expect("the rows parse")
}

#[test]
fn the_rows_decode() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    let missing = Form::Missing { bind: 0x3_2786, skip: 0x3_27bc, applied_entry: 0x1_23b0, entry_pipeline: 0x38, context_pipeline: 0x3_2148 };
    let wait = Form::PortraitWait { resume: 0x3_2695, requested_entry: 0x1_2330, create_call: CALL_AT };
    assert_eq!(rows.iter().map(|r| (r.rva, r.form)).collect::<Vec<_>>(), [(MISSING_AT, missing), (LOOP_AT, wait)]);
}

#[test]
fn a_row_its_instructions_deny_is_refused() {
    let wrong = [
        (0, "bind_rva", Field::Int(0x3_2787)),
        (0, "skip_rva", Field::Int(0x3_27bd)),
        (0, "form", Field::Str("portrait-wait".into())),
        (1, "resume_rva", Field::Int(0x3_2697)),
        (1, "portrait_flag", Field::Int(0x1_26e3)),
        (1, "form", Field::Str("wait".into())),
    ];
    for (row, key, value) in wrong {
        let mut table = table();
        table.sites[row].fields.insert(key.into(), value);
        assert_eq!(decode(&table.sites[row]).err(), Some(BAD_ROW), "{key}");
    }
}

struct FakeImage(usize);

impl FakeImage {
    fn new(table: &SiteTable) -> Self {
        // SAFETY: a fresh read-write allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 0x248_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let mut call = vec![0xE8];
        call.extend_from_slice(&((CREATE_AT - CALL_AT - 5) as i32).to_le_bytes());
        let sites = table.sites.iter().map(|s| (s.rva.unwrap() as usize, &s.bytes[..]));
        for (at, bytes) in sites.chain([(CALL_AT, &call[..])]) {
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (base + at) as *mut u8, bytes.len()) };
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

/// The one test that installs: the facts are the process's.
#[test]
fn install_writes_the_two_jumps_and_the_facts() {
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.0, &table.image).expect("installed");
    assert_eq!((image.at(MISSING_AT, 1), image.at(LOOP_AT, 1), image.at(LOOP_AT + 5, 4)), (&[0xE9][..], &[0xE9][..], &[0x90; 4][..]));
    let facts = hooks::FACTS.get().expect("stored");
    assert_eq!(facts.create, image.0 + CREATE_AT, "the operand of the title's own call");
    assert_eq!((facts.applied_entry, facts.requested_entry), (0x1_23b0, 0x1_2330));
    assert_eq!((facts.entry_pipeline, facts.context_pipeline, facts.portrait), (0x38, 0x3_2148, 0x1_26e2));
}

#[test]
fn another_image_or_other_bytes_are_refused_and_nothing_is_written() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.0, &other), Err(BAD_IMAGE));
    // SAFETY: inside the allocation.
    unsafe { ((image.0 + CALL_AT) as *mut u8).write(0xE9) };
    assert_eq!(install_table(&table, image.0, &table.image), Err(BAD_BYTES));
    assert!(table.sites.iter().all(|s| image.at(s.rva.unwrap() as usize, s.bytes.len()) == &s.bytes[..]));
}

/// Where the relative jump whose operand ends at `end` goes, from `at`.
fn target(code: &[u8], at: usize, end: usize) -> usize {
    let rel = i32::from_le_bytes(code[end - 4..end].try_into().unwrap());
    (at as i64 + end as i64 + i64::from(rel)) as usize
}

#[test]
fn the_code_goes_on_where_the_title_would() {
    let (at, hook, bind, skip) = (0x1_5000_0000, 0x7FF0_1234_5678, 0x1_4003_2786, 0x1_4003_27BC);
    let code = stub::missing(at, hook, bind, skip).unwrap();
    // A pipeline jumps to `bind`; without one the `jz` lands on the call.
    assert_eq!(code[..6], [0x48, 0x85, 0xD2, 0x74, 5, 0xE9]);
    assert_eq!(target(&code, at, 10), bind);
    assert_eq!(code[10..21], [0x48, 0x89, 0xF9, 0xFF, 0x15, 2, 0, 0, 0, 0xEB, 8]);
    assert_eq!(code[21..29], (hook as u64).to_le_bytes(), "read at the call's end + 2");
    assert_eq!(code[29..37], [0x48, 0x89, 0xC2, 0x48, 0x85, 0xD2, 0x0F, 0x85]);
    assert_eq!((target(&code, at, 41), code[41], target(&code, at, 46), code.len()), (bind, 0xE9, skip, 46));

    let compare = [0x80, 0xBF, 0xE2, 0x26, 1, 0, 0];
    let code = stub::portrait_wait(at, hook, &compare, bind).unwrap();
    assert_eq!((&code[19..26], code[26]), (&compare[..], 0xE9), "the flags the title reads next");
    assert_eq!((target(&code, at, 31), code.len()), (bind, 31));
    assert!(stub::missing(at, hook, at + (1 << 32), skip).is_none(), "out of reach");
}

/// The portrait's thread comes while a job runs the create: it waits for that
/// one, and the create runs once.
#[test]
fn a_second_create_joins_the_first() {
    let (rows, runs, entered) = (Rows::default(), AtomicUsize::new(0), AtomicBool::new(false));
    rows.posted(1).unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            assert_eq!(rows.begin(1), Some(true));
            entered.store(true, Ordering::Release);
            std::thread::yield_now();
            runs.fetch_add(1, Ordering::Release);
            assert_eq!(rows.end(1, false), Ok(End::Over));
        });
        while !entered.load(Ordering::Acquire) {
            std::hint::spin_loop();
        }
        assert_eq!(rows.begin(1), None);
        assert_eq!(runs.load(Ordering::Acquire), 1, "ended before the join did");
    });
}

/// What the title draws once, on several recorders at a time, with a pipeline
/// that was put off: every one of these draws finds it, and it is made once.
#[test]
fn a_draw_with_a_put_off_pipeline_is_never_left_out() {
    for _ in 0..200 {
        let (rows, runs) = (Rows::default(), AtomicUsize::new(0));
        rows.posted(1).unwrap();
        assert_eq!((rows.begin(1), rows.end(1, true)), (Some(true), Ok(End::Over)), "put off by its job");
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    match rows.want(1, 1).unwrap() {
                        Want::Coming => panic!("left out"),
                        Want::Done => {}
                        Want::Make => {
                            if let Some(may_wait) = rows.begin(1) {
                                assert!(!may_wait);
                                runs.fetch_add(1, Ordering::Release);
                                assert_eq!(rows.end(1, false), Ok(End::Over));
                            }
                        }
                    }
                    assert_eq!(runs.load(Ordering::Acquire), 1);
                });
            }
        });
    }
}
