use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, GetThreadPriority, SetThreadPriority};

use super::install::decode;
use super::*;

const ROWS: &str = include_str!("../../sites/recorder-priority.toml");
const RECORDER_RVA: usize = 0x43C_397F;
const RENDER_RVA: usize = 0x23C_EF1A;
const BOTH: Raise = Raise { recorders: true, render: true };

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the row parses")
}

#[test]
fn the_row_decodes_and_a_row_naming_other_facts_is_refused() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|site| decode(site).expect("decodes")).collect();
    let facts: Vec<_> = rows.iter().map(|row| (row.thread, row.rva, row.target_rva, row.priority)).collect();
    assert_eq!(facts, [(Thread::Recorder, RECORDER_RVA, 0x1AD_0FD0, 2), (Thread::Render, RENDER_RVA, 0x1AD_0EF0, 2)]);
    let refused = |site: &_| decode(site).err().map(|r| r.name());
    for site in &table.sites {
        for (key, value) in [
            ("target_rva", Field::Int(0x1AD_0FD1)),
            ("priority", Field::Int(0)),
            ("priority", Field::Int(3)),
            ("priority", Field::Int(15)),
            ("form", Field::Str("start".into())),
            ("thread", Field::Str("submit".into())),
        ] {
            let mut site = site.clone();
            site.fields.insert(key.into(), value);
            assert_eq!(refused(&site), Some("recorder-priority-site-row"), "{key}");
        }
        for key in ["target_rva", "priority", "form", "thread"] {
            let mut site = site.clone();
            site.fields.remove(key);
            assert_eq!(refused(&site), Some("recorder-priority-site-row"), "no {key}");
        }
    }
}

#[test]
fn a_table_without_one_row_of_each_kind_is_refused() {
    let whole = table();
    let mut one = whole.clone();
    one.sites.pop();
    let mut twice = whole.clone();
    twice.sites[1].fields.insert("thread".into(), Field::Str("recorder".into()));
    for table in [one, twice] {
        // Refused before the image is looked at: there is none at 0.
        assert_eq!(install_table(&table, 0, &whole.image, BOTH).unwrap_err().name(), "recorder-priority-site-row");
    }
}

#[test]
fn with_both_settings_off_the_image_is_not_looked_at() {
    assert!(install(0, &table().image, Raise::default()).is_ok());
}

#[test]
fn a_thread_gets_the_rows_value_only_when_it_is_higher_than_its_own() {
    assert_eq!(given(0, 2), Some(2));
    assert_eq!(given(1, 2), Some(2));
    assert_eq!(given(2, 2), None, "already there");
    assert_eq!(given(15, 2), None, "never lowered");
    assert_eq!(given(0x7FFF_FFFF, 2), None, "the priority could not be read");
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
static ANSWER: AtomicUsize = AtomicUsize::new(0);

/// The title's helper: remembers its arguments and answers the test's handle.
extern "system" fn title_create(function: usize, argument: usize, stack: u32, priority: i32, mask: u32, name: u32, last: u32) -> isize {
    SEEN.store(function ^ argument ^ stack as usize ^ priority as usize ^ mask as usize ^ name as usize ^ last as usize, Relaxed);
    ANSWER.load(Relaxed) as isize
}

/// One test for everything that writes the seam's statics.
#[test]
fn refusals_write_nothing_then_each_call_is_redirected_by_its_own_setting_and_the_made_thread_is_raised() {
    let table = table();
    let image = FakeImage::new(&table);
    let untouched = |at: usize| image.at(table.sites[at].rva.unwrap() as usize, 5) == &table.sites[at].bytes[..];
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.0, &other, BOTH).unwrap_err().name(), "recorder-priority-image-mismatch");
    // A byte of the second row that differs: the first is not written either.
    let byte = (image.0 + RENDER_RVA + 2) as *mut u8;
    // SAFETY: inside the allocation, here and below.
    unsafe { byte.write(0x00) };
    assert_eq!(install_table(&table, image.0, &table.image, BOTH).unwrap_err().name(), "recorder-priority-site-bytes");
    assert!(untouched(0));
    unsafe { byte.write(table.sites[1].bytes[2]) };
    install_table(&table, image.0, &table.image, Raise { render: true, ..Raise::default() }).expect("installed");
    assert!(untouched(0), "the recorders' setting is off");
    assert_eq!(image.at(RENDER_RVA, 1), [0xE8]);
    assert!(!untouched(1));
    unsafe { std::ptr::copy_nonoverlapping(table.sites[1].bytes.as_ptr(), (image.0 + RENDER_RVA) as *mut u8, 5) };
    install_table(&table, image.0, &table.image, Raise { recorders: true, ..Raise::default() }).expect("installed");
    assert_eq!(image.at(RECORDER_RVA, 1), [0xE8]);
    assert!(!untouched(0));
    assert!(untouched(1), "the render thread's setting is off");
    for kind in [Thread::Recorder, Thread::Render] {
        assert_eq!(PRIORITY[kind as usize].load(Relaxed), 2);
    }
    assert_eq!(CREATE[Thread::Recorder as usize].load(Relaxed), image.0 + 0x1AD_0FD0);
    assert_eq!(CREATE[Thread::Render as usize].load(Relaxed), image.0 + 0x1AD_0EF0);

    // The hooks over a stand-in for the title's helpers, each on a thread of
    // the test's.
    for helper in &CREATE {
        helper.store(title_create as *const () as usize, Relaxed);
    }
    std::thread::spawn(|| raises(create::<{ Thread::Recorder as usize }>, 0)).join().unwrap();
    // The render thread's: the create asks -1, the title's table gave it 1.
    std::thread::spawn(|| raises(create::<{ Thread::Render as usize }>, 1)).join().unwrap();
}

/// `hook` over a create that answers the calling thread, standing at `own`.
fn raises(hook: Create, own: i32) {
    // SAFETY: the calling thread, here and below.
    let now = || unsafe { GetThreadPriority(GetCurrentThread()) };
    let set = |to| assert_ne!(unsafe { SetThreadPriority(GetCurrentThread(), to) }, 0);
    let call = || hook(1, 2, 0x57800, -1, 0x1F00, 9, 0);
    let mut thread = 0isize;
    // SAFETY: a real handle of this thread; it lives as long as the process.
    let made = unsafe {
        windows_sys::Win32::Foundation::DuplicateHandle(GetCurrentProcess(), GetCurrentThread(), GetCurrentProcess(), (&raw mut thread).cast(), 0, 0, 2)
    };
    assert_ne!(made, 0);
    set(own);
    // The title's create failed: its answer is passed on, nothing is set.
    ANSWER.store(usize::MAX, Relaxed);
    assert_eq!(call(), -1);
    assert_eq!(SEEN.load(Relaxed), 1 ^ 2 ^ 0x57800 ^ usize::MAX ^ 0x1F00 ^ 9);
    assert_eq!(now(), own);
    // It made the thread: at 2 afterwards, whatever the call had asked.
    ANSWER.store(thread as usize, Relaxed);
    assert_eq!(call(), thread);
    assert_eq!(now(), 2);
    // A thread the title put above stays there.
    set(15);
    assert_eq!(call(), thread);
    assert_eq!(now(), 15);
}
