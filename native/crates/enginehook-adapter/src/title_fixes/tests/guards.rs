//! The fixes that keep the title inside its own arrays and pointers.

use super::super::*;

#[test]
fn a_list_of_detail_points_fits_its_reader() {
    use super::super::detail::{COUNT, POINT, POINTS, ROOM, cut, most};
    // The object and every point, a distance for each camera: at least two.
    for cameras in 0..=6 {
        let each = (cameras + 1).max(2);
        assert!((most(cameras) + 1) * each <= ROOM && (most(cameras) + 2) * each > ROOM, "{cameras}");
    }
    assert_eq!((most(0), most(6), most(u32::MAX)), (127, 35, 0));
    for count in [0, 1, 34, 35, 36, 300] {
        let mut points: Vec<[u32; POINT / 4]> = (0..count).map(|n| [n; POINT / 4]).collect();
        let mut object = [0u64; (POINTS + 8) / 8];
        let at = object.as_mut_ptr() as usize;
        // SAFETY: an object and a list of our own.
        let left = unsafe {
            ((at + COUNT) as *mut u32).write(count);
            ((at + POINTS) as *mut usize).write(points.as_mut_ptr() as usize);
            assert_eq!(cut(at, 35), count > 35, "{count}");
            read::<u32>(at + COUNT)
        };
        assert_eq!(left, count.min(35));
        // The newest stay, in their order.
        let kept: Vec<u32> = points[..left as usize].iter().map(|point| point[7]).collect();
        assert_eq!(kept, (count - left..count).collect::<Vec<_>>());
    }
}

static CLOSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[test]
fn a_set_nobody_empties_loses_its_oldest_clips() {
    use super::super::record_sets::*;
    extern "system" fn drop_one(record: usize) {
        // SAFETY: a record of the test's set.
        unsafe { ((record + KIND) as *mut u8).write(0) };
    }
    extern "system" fn close(set: usize) {
        CLOSED.fetch_add(set, std::sync::atomic::Ordering::Relaxed);
    }
    let at = At { add: 0, drop: drop_one as *const () as usize, close: close as *const () as usize };
    /// The kinds of the records after `relieve`, newest first.
    fn run(at: &At, records: &[(u8, u8)], wrong: u16) -> (Vec<u8>, bool) {
        const BYTES: usize = 0x6000;
        let mut block = vec![0u8; BYTES];
        let used: usize = records.iter().map(|record| usize::from(record.1)).sum();
        let mut place = BYTES - used;
        let mut places = Vec::new();
        for &(kind, size) in records {
            block[place + SIZE] = size;
            block[place + KIND] = kind;
            places.push(place);
            place += usize::from(size);
        }
        let mut words = [0u64; 6];
        let set = words.as_mut_ptr() as usize;
        // SAFETY: a set and a block of our own.
        let any = unsafe {
            ((set + BLOCK) as *mut usize).write(block.as_mut_ptr() as usize);
            ((set + RECORDS) as *mut u16).write(records.len() as u16 + wrong);
            ((set + USED) as *mut u16).write(used as u16);
            ((set + CAPACITY) as *mut u16).write(BYTES as u16);
            relieve(at, set)
        };
        (places.iter().map(|place| block[place + KIND]).collect(), any)
    }
    // Below the limit nothing is looked at.
    let few = vec![(CLIP, 0x30); NEAR / 0x30];
    assert_eq!(run(&at, &few, 0), (vec![CLIP; few.len()], false));
    // At it the oldest clips go, down to what is kept; other kinds stay.
    let mut full = vec![(CLIP, 0x30); NEAR / 0x30 + 1];
    full[3] = (7, 0x40);
    *full.last_mut().unwrap() = (9, 0x20);
    let (kinds, any) = run(&at, &full, 0);
    assert!(any);
    assert_eq!((kinds[3], kinds[full.len() - 1]), (7, 9));
    let stay = kinds.iter().take_while(|kind| **kind != 0).count();
    assert!(kinds[stay..full.len() - 1].iter().all(|kind| *kind == 0), "only the oldest");
    let bytes: usize = full.iter().zip(&kinds).filter(|(_, kind)| **kind != 0).map(|(record, _)| usize::from(record.1)).sum();
    assert!(bytes <= KEEP && bytes + 0x30 > KEEP, "{bytes:#x}");
    assert_ne!(CLOSED.load(std::sync::atomic::Ordering::Relaxed), 0);
    // A set whose records do not end where it does is left alone.
    assert!(!run(&at, &full, 1).1);
    full[5].1 = 0;
    full.push((CLIP, 0x30));
    assert!(!run(&at, &full, 0).1);
}

#[test]
fn three_sets_put_together_stay_below_sixteen_bits() {
    use super::super::record_sets::NEAR;
    assert!(3 * (NEAR + 0x30) + 0x100 < 0x1_0000);
}

#[test]
fn only_a_bone_that_is_there_is_asked_for() {
    use super::super::broken_halves::*;
    let piece = |bones: u16| {
        let mut words = [0u16; BONES / 2 + 1];
        words[BONES / 2] = bones;
        words
    };
    let (first, second) = (piece(3), piece(2));
    let mut words = [0usize; 6];
    let skeleton = words.as_mut_ptr() as usize;
    // SAFETY: a skeleton of our own: two pieces, and an address left behind
    // them that leads nowhere.
    let has = |number: i32| unsafe { has(skeleton, number) };
    // SAFETY: as above.
    unsafe {
        ((skeleton + PIECES) as *mut i32).write(2);
        for (n, piece) in [first.as_ptr() as usize, second.as_ptr() as usize, 8].into_iter().enumerate() {
            ((skeleton + FIRST + 8 * n) as *mut usize).write(piece);
        }
    }
    assert!((0..5).all(has));
    assert!(![5, 6, i32::MAX, -1].into_iter().any(has));
    // SAFETY: as above, now without a piece.
    unsafe { ((skeleton + PIECES) as *mut i32).write(0) };
    assert!(!has(0));
    // SAFETY: null is answered without a look.
    assert!(!unsafe { super::super::broken_halves::has(0, 0) });
}

#[test]
fn a_part_is_asked_for_once_and_none_leaves_the_hit_out() {
    use super::super::missing_part::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    static ASKED: AtomicU32 = AtomicU32::new(0);
    const THERE: u32 = 1;
    const MADE: u32 = 2;
    const REFUSED: u32 = 3;
    extern "system" fn part(id: u32) -> usize {
        usize::from(id == THERE || (id == MADE && ASKED.load(Ordering::Relaxed) != 0))
    }
    #[allow(clippy::too_many_arguments)]
    extern "system" fn request(maker: usize, _: usize, kind: u32, part: u32, a: u8, b: u8, c: u8, d: u8, e: u32) {
        assert_eq!((maker, kind, part, [a, b, c, d], e), (0x77, 0xFFFE, 21, [1; 4], 5));
        ASKED.fetch_add(1, Ordering::Relaxed);
    }
    let maker = 0x77usize;
    let at = At {
        part: part as *const () as usize,
        request: request as *const () as usize,
        maker: &raw const maker as usize,
    };
    for (id, there, asked) in [(THERE, true, 0), (MADE, true, 1), (REFUSED, false, 1)] {
        ASKED.store(0, Ordering::Relaxed);
        let mut object = [0u32; KIND / 4 + 1];
        object[ID / 4] = id;
        object[KIND / 4] = 0xFFFE;
        // SAFETY: an object of our own, functions of those signatures.
        assert_eq!(unsafe { has_part(&at, object.as_ptr() as usize) }, there);
        assert_eq!(ASKED.load(Ordering::Relaxed), asked);
    }
}

#[test]
fn a_pass_is_made_again_only_from_what_is_there() {
    let (none, some) = (0usize, 0x10usize);
    let at = |pointer: &usize| pointer as *const usize as usize;
    for (target, effect, both) in [(&none, &none, false), (&some, &none, false), (&none, &some, false), (&some, &some, true)] {
        // SAFETY: two pointers of our own.
        assert_eq!(unsafe { reset_pass::both_there([at(target), at(effect)]) }, both);
    }
}

#[test]
fn the_last_collection_repeats_until_none_is_left() {
    use super::super::script_end::{MOST, until_none};
    for left in [0, 1, 5] {
        let mut objects = left;
        let ran = until_none(|| {
            let any = objects != 0;
            objects -= u32::from(any);
            any
        });
        assert_eq!((ran, objects), (left + 1, 0));
    }
    let mut ran = 0;
    let told = until_none(|| {
        ran += 1;
        true
    });
    assert_eq!((told, ran), (MOST, MOST), "objects that never end");
}

#[test]
fn an_entry_already_taken_out_walks_nothing() {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
    };
    // SAFETY: a page of our own, given back below.
    let page = unsafe { VirtualAlloc(std::ptr::null(), 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) } as usize;
    assert_ne!(page, 0);
    // As the title goes on: `je` past the walk, which answers the count here.
    let walk = [0x74, 0x04, 0x44, 0x89, 0xC0, 0xC3, 0xB8, 0, 1, 0, 0, 0xC3];
    let leave = [0xB8, 0, 2, 0, 0, 0xC3];
    for count_at in [0x24u8, 0x54] {
        let stub = unsubscribe::stub(count_at, page + 0x100, page + 0x200);
        let run = |entry_names: usize, count: u32| {
            let mut registry = [0u32; 0x20];
            registry[usize::from(count_at) / 4] = count;
            let entry = [0, if entry_names == 1 { registry.as_ptr() as usize } else { entry_names }];
            // SAFETY: the three pieces fit the page; the code reads the two
            // arguments and changes registers a function may.
            unsafe {
                for (at, code) in [(0, &stub[..]), (0x100, &walk), (0x200, &leave)] {
                    std::ptr::copy_nonoverlapping(code.as_ptr(), (page + at) as *mut u8, code.len());
                }
                let run: extern "system" fn(*const u32, *const usize) -> u32 = std::mem::transmute(page);
                run(registry.as_ptr(), entry.as_ptr())
            }
        };
        assert_eq!(run(1, 3), 3, "still in the registry: the title's walk");
        assert_eq!(run(1, 0), 0x100, "its flags are the title's");
        assert_eq!(run(0, 3), 0x200, "the registry has let it go");
        assert_eq!(run(0x1000, 3), 0x200, "it names another");
    }
    // SAFETY: the page made above.
    unsafe { VirtualFree(page as *mut std::ffi::c_void, 0, MEM_RELEASE) };
}

#[test]
fn a_request_whose_event_has_gone_is_looked_at_again() {
    use super::patched::Page;
    // `(request)` in `rdi`, `r12` kept: on, `rax` and `r12` as the title goes
    // on with them, here one number; again, 7.
    let enter = [0x57, 0x41, 0x54, 0x48, 0x89, 0xCF, 0xE9, 0xF5, 0, 0, 0]; // push rdi, r12; mov rdi, rcx; jmp 100h
    let on = [0x4C, 0x01, 0xE0, 0x41, 0x5C, 0x5F, 0xC3]; // add rax, r12; pop r12, rdi; ret
    let again = [0xB8, 7, 0, 0, 0, 0x41, 0x5C, 0x5F, 0xC3]; // mov eax, 7; pop r12, rdi; ret
    let page = Page::new(&[(0, &enter), (0x200, &on), (0x300, &again)]);
    let stub = empty_request::stub(page.0 + 0x200, page.0 + 0x300);
    assert_eq!(stub.len(), 48);
    let run = |event: u64| {
        let request = [0, 0, event];
        // SAFETY: the page's own code, which reads the request's event only.
        unsafe {
            std::ptr::copy_nonoverlapping(stub.as_ptr(), (page.0 + 0x100) as *mut u8, stub.len());
            std::mem::transmute::<usize, extern "system" fn(*const u64) -> u64>(page.0)(request.as_ptr())
        }
    };
    assert_eq!(run(0x1234), 0xFFFF_FFFF_0000_1234);
    assert_eq!(run(0), 7);
}

#[test]
fn an_object_without_a_model_is_not_known_to_the_loader() {
    use super::super::model_key::{known, names_a_model};
    // The upper four bits are not the model's.
    assert!(!names_a_model(0x0FFF_FFFF) && !names_a_model(u32::MAX) && !names_a_model(0x4FFF_FFFF));
    assert!(names_a_model(0) && names_a_model(1) && names_a_model(0xFFFF_FFFE) && names_a_model(0x3F_FFFF));
    // The title's function, not set here, is not asked.
    assert_eq!(known(u32::MAX), 0);
}

#[test]
fn reflections_as_large_as_the_picture_get_its_tiles_and_groups() {
    use super::super::full_reflections::{At, run, stub, tiles};
    use super::patched::Page;
    use std::cell::Cell;
    thread_local! {
        static HALVED: Cell<bool> = const { Cell::new(true) };
        static RUN: Cell<(usize, usize, u32)> = const { Cell::new((0, 0, 0)) };
    }
    extern "system" fn halved() -> bool {
        HALVED.get()
    }
    extern "system" fn groups(context: usize, arguments: usize, offset: u32) {
        RUN.set((context, arguments, offset));
    }
    static LISTS: [usize; 4] = [11, 12, 21, 22];
    fn place() -> At {
        let list = |n: usize| &raw const LISTS[n] as usize;
        At {
            halved: halved as *const () as usize,
            half: [list(0), list(1)],
            full: [list(2), list(3)],
            groups: groups as *const () as usize,
        }
    }
    let entry = |offset: u32| {
        // SAFETY: functions of our own.
        unsafe { run(&place(), 5, 6, offset) };
        let (context, arguments, offset) = RUN.get();
        assert_eq!((context, arguments), (5, 6));
        offset
    };
    // SAFETY: lists of our own.
    let lists = || [0, 1].map(|turn| unsafe { tiles(&place(), turn) });
    // The filters name 0 and 32, the resolve on water 64.
    assert_eq!((lists(), [0, 32, 64].map(entry)), ([11, 12], [0, 32, 64]));
    HALVED.set(false);
    assert_eq!((lists(), [0, 32, 64].map(entry)), ([21, 22], [64, 96, 0]));

    /// Changes what a call may change, and answers by the turn.
    extern "system" fn list(turn: usize) -> usize {
        // SAFETY: registers a call may change.
        unsafe { std::arch::asm!("xor edx, edx", "xor r8d, r8d", out("rdx") _, out("r8") _, out("r9") _, out("r10") _, out("r11") _) };
        0x1_0000_0000 + turn
    }
    // push r14; push r15; sub rsp, 28h; mov r14, rcx; call the stub;
    // add rax, rdx; add rax, r15; add rsp, 28h; pop r15; pop r14; ret
    let mut code = vec![0x41, 0x56, 0x41, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x49, 0x89, 0xCE, 0xE8];
    code.extend_from_slice(&(0x100i32 - 16).to_le_bytes());
    code.extend_from_slice(&[0x48, 0x01, 0xD0, 0x4C, 0x01, 0xF8, 0x48, 0x83, 0xC4, 0x28, 0x41, 0x5F, 0x41, 0x5E, 0xC3]);
    let page = Page::new(&[(0, &code), (0x100, &stub(list as *const () as usize))]);
    // SAFETY: the page's own code, which keeps what a function keeps.
    let filter = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize) -> usize>(page.0) };
    // The slot (`edx`) is there after it, in `r15` too.
    assert_eq!([filter(0, 0x200), filter(1, 0x200)], [0x1_0000_0400, 0x1_0000_0401]);
}

#[test]
fn at_speed_only_what_is_large_and_ahead_keeps_its_level() {
    use super::super::road_detail::{level, rising};
    #[repr(align(16))]
    struct Block([u8; 0x100]);
    impl Block {
        fn put(&mut self, at: usize, value: f32) {
            self.0[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    let run = |speed: f32, driving: u8, turned: u8, size: Option<f32>, new: u8| {
        let (mut motion, mut record) = (Block([0; 0x100]), Block([0; 0x100]));
        motion.put(0x10, speed);
        motion.put(0x30, 28.0);
        (motion.0[0x1D], motion.0[0x20]) = (driving, turned);
        record.put(0xC8, size.unwrap_or_default());
        let record = size.map_or(0, |_| record.0.as_ptr() as usize);
        // SAFETY: both blocks live through the call and hold every field.
        unsafe { rising(motion.0.as_ptr() as usize, new, record) }
    };
    for new in 1..=3 {
        let asked = u32::from(new);
        assert_eq!(run(28.0, 1, 0, Some(7.0), new), asked, "large and ahead");
        assert_eq!(run(40.0, 1, 1, Some(40.0), new), 1, "the camera is turned");
        for small in [None, Some(6.99), Some(f32::NAN)] {
            assert_eq!(run(40.0, 1, 0, small, new), 0);
            assert_eq!(run(40.0, 1, 1, small, new), 0);
            // Slow, no speed, on foot or in the air: the rule does not apply.
            for (speed, driving) in [(27.9, 1), (f32::NAN, 1), (40.0, 0), (40.0, 2)] {
                assert_eq!(run(speed, driving, 1, small, new), asked);
            }
        }
    }
    // What does not rise is passed on; the motion state, not set here, is not read.
    assert_eq!((level(1, 3, 0), level(2, 2, 0)), (1, 2));
}
