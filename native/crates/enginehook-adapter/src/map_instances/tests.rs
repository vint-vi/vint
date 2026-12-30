//! The rows, the marks and the list a fire draw sends. No device.

use std::cell::Cell;

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, ROWS, Row, decode, shape};
use super::*;

const STRIDE: usize = 0x200;

/// Two objects in a pool, with one list data, buffer record and list each.
struct Title {
    objects: Vec<u64>,
    lists: Vec<Vec<u64>>,
    _held: Vec<Vec<u64>>,
}

impl Title {
    fn new(count: u16, held: u16) -> Self {
        let mut t = Self { objects: vec![0; 2 * STRIDE / 8], lists: Vec::new(), _held: Vec::new() };
        for i in 0..2u64 {
            let instances = vec![i + 1; usize::from(count) * INSTANCE / 8];
            let mut record = vec![0u64; 8];
            record[1] = INSTANCE as u64 | u64::from(held) << 32;
            record[4] = 0x9000 + i;
            let holder = vec![record.as_ptr() as u64];
            let mut list = vec![0u64; 0x160 / 8];
            list[LIST_INSTANCES / 8] = instances.as_ptr() as u64;
            list[LIST_COUNT / 8] = u64::from(count);
            list[LIST_BUFFER / 8] = holder.as_ptr() as u64;
            t.objects[(i as usize * STRIDE + OBJECT_LIST) / 8] = list.as_ptr() as u64;
            t.lists.push(list);
            t._held.extend([instances, record, holder]);
        }
        t
    }

    fn object(&self, i: usize) -> usize {
        self.objects.as_ptr() as usize + i * STRIDE
    }

    /// Object 0 stands for instances of object 1, one per part: `places`.
    fn hang(&mut self, places: &'static [i16]) {
        self.objects[OBJECT_PARENT / 8] = self.object(1) as u64;
        self.lists[0][LIST_PLACES / 8] = places.as_ptr() as u64;
        self.lists[0][LIST_PARTS / 8] = places.len() as u64;
        self.byte(0, OBJECT_FLAGS, FLAG_STANDS);
        self.byte(1, OBJECT_FLAGS, FLAG_STOOD_FOR);
        self.byte(0, OBJECT_KIND, 0x0C);
        self.byte(1, OBJECT_KIND, 0x0C);
    }

    fn byte(&mut self, i: usize, at: usize, value: u8) {
        let word = &mut self.objects[(i * STRIDE + at) / 8];
        let mut bytes = word.to_le_bytes();
        bytes[at % 8] = value;
        *word = u64::from_le_bytes(bytes);
    }

    /// The object whose list the shift of part `part` of object 0 changes.
    fn shifted(&self, part: u32) -> Option<usize> {
        // SAFETY: a live object of this fixture.
        unsafe { shifted(self.object(0), part) }
    }

    fn pool(&self) -> Pool {
        Pool { first: self.object(0), stride: STRIDE }
    }

    /// One fire draw of object `i`: the resources sent.
    fn fire(&self, marks: &Marks, i: usize) -> Result<Vec<(usize, usize)>, Refusal> {
        let mut sent = Vec::new();
        // SAFETY: a live object of this fixture.
        unsafe { refresh(marks, self.pool(), self.object(i), |p| { sent.push((p.resource, p.len)); Ok(()) }) }?;
        Ok(sent)
    }
}

#[test]
fn a_changed_list_is_sent_once_and_only_for_its_object() {
    let (t, marks) = (Title::new(3, 3), Marks::new());
    assert_eq!(t.fire(&marks, 0), Ok(vec![]), "nothing changed");
    marks.set(t.pool().number(t.object(1)).unwrap());
    marks.set(1);
    assert_eq!(t.fire(&marks, 0), Ok(vec![]), "another object's change");
    assert_eq!(t.fire(&marks, 1), Ok(vec![(0x9001, 3 * INSTANCE)]), "two changes, one copy");
    assert_eq!(t.fire(&marks, 1), Ok(vec![]), "no copy without a new change");
}

#[test]
fn a_change_while_the_list_is_sent_is_sent_by_the_next_draw() {
    let (t, marks, sends) = (Title::new(1, 1), Marks::new(), Cell::new(0));
    marks.set(0);
    for _ in 0..2 {
        // SAFETY: a live object of this fixture.
        unsafe {
            refresh(&marks, t.pool(), t.object(0), |_| {
                if sends.replace(sends.get() + 1) == 0 {
                    marks.set(0);
                }
                Ok(())
            })
        }
        .unwrap();
    }
    assert_eq!(sends.get(), 2);
}

#[test]
fn a_list_of_another_length_than_its_buffer_is_refused() {
    for (count, held) in [(4, 3), (3, 4), (0, 0)] {
        let (t, marks) = (Title::new(count, held), Marks::new());
        marks.set(0);
        assert_eq!(t.fire(&marks, 0), Err(LENGTH), "{count} instances, {held} in the buffer");
    }
}

#[test]
fn an_object_without_a_buffer_sends_nothing() {
    let (mut t, marks) = (Title::new(2, 2), Marks::new());
    marks.set(0);
    t.lists[0][LIST_BUFFER / 8] = 0;
    assert_eq!(t.fire(&marks, 0), Ok(vec![]));
    t.objects[OBJECT_LIST / 8] = 0;
    assert_eq!(t.fire(&marks, 0), Ok(vec![]));
}

#[test]
fn a_shift_changes_the_parent_s_list_only_under_the_title_s_conditions() {
    let mut t = Title::new(2, 2);
    assert_eq!(t.shifted(0), None, "no parent");
    t.hang(&[1, -1]);
    assert_eq!(t.shifted(0), Some(t.object(1)));
    assert_eq!(t.shifted(1), None, "the part has no instance");
    assert_eq!(t.shifted(2), None, "no such part");
    assert_eq!(t.shifted(u32::MAX), None, "no such part");
    // The other bits of both flags say nothing.
    t.byte(0, OBJECT_FLAGS, !FLAG_STANDS);
    assert_eq!(t.shifted(0), None, "the object's flag");
    t.byte(0, OBJECT_FLAGS, FLAG_STANDS);
    t.byte(1, OBJECT_FLAGS, !FLAG_STOOD_FOR);
    assert_eq!(t.shifted(0), None, "the parent's flag");
}

#[test]
fn a_parent_of_another_kind_is_not_marked_and_would_be_refused_by_its_kind() {
    let mut t = Title::new(2, 2);
    t.hang(&[0]);
    // An entity of kind 4 in memory of its own: no list, the flag is clear.
    let mut other = vec![0u64; STRIDE / 8];
    other[OBJECT_KIND / 8] = 4;
    let other = other.as_ptr() as usize;
    t.objects[OBJECT_PARENT / 8] = other as u64;
    assert_eq!(t.shifted(0), None);
    let marks = Marks::new();
    // SAFETY: live memory of this test.
    let fields = unsafe { changed(&marks, t.pool(), other) }.unwrap_err();
    let line = enginehook_contract::refusal::line(SEAM, OUTSIDE_POOL, &fields, std::panic::Location::caller());
    assert!(line.contains(&format!("map-instances-object-outside-pool object={other:#x} kind=0x4 at=")), "{line}");
    assert!((0..OBJECTS).all(|n| !marks.is_set(n)));
}

#[test]
fn the_shift_hook_marks_a_real_change_after_the_title_s_write() {
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    extern "system" fn title(object: usize, part: usize, down: usize) -> usize {
        assert!(!MARKS_SET.is_set(1), "marked before the write");
        WRITES.fetch_add(1, Ordering::Relaxed);
        object + part + down
    }
    let mut t = Title::new(2, 2);
    t.hang(&[0, -1]);
    // The pool as the title holds it: the address of its first element and
    // the element's size, behind a pointer.
    let pool = [t.object(0) as u64, STRIDE as u64];
    let pointer = pool.as_ptr() as usize;
    POOL.store(&raw const pointer as usize, Ordering::Release);
    SHIFT.store(title as *const () as usize, Ordering::Release);
    assert_eq!(shift(t.object(0), 1, 7), t.object(0) + 8, "the title's own answer");
    assert!(!MARKS_SET.is_set(1), "nothing was written");
    assert_eq!(shift(t.object(0), 0, 7), t.object(0) + 7);
    assert!(MARKS_SET.is_set(1) && !MARKS_SET.is_set(0));
    assert_eq!(WRITES.load(Ordering::Relaxed), 2);
    assert_eq!(t.fire(&MARKS_SET, 1), Ok(vec![(0x9001, 2 * INSTANCE)]), "the fire draw sends it");
}

#[test]
fn only_whole_elements_of_the_pool_have_a_number() {
    let pool = Pool { first: 0x1_0000, stride: STRIDE };
    assert_eq!(pool.number(0x1_0000 + 7 * STRIDE), Some(7));
    assert_eq!(pool.number(0x1_0000 + (OBJECTS - 1) * STRIDE), Some(OBJECTS - 1));
    for outside in [0x1_0000 - STRIDE, 0x1_0008, 0x1_0000 + OBJECTS * STRIDE] {
        assert_eq!(pool.number(outside), None);
    }
    assert_eq!(Pool { first: 0, stride: 0 }.number(0x1000), None);
}

#[test]
fn the_rows_decode_and_other_rows_are_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    assert!(table.verify_sites().is_empty());
    let all: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    assert_eq!(shape(&all), Ok(()));
    let of = |form| all.iter().find(|r| r.form == form).map(|r| (r.rva, r.target)).unwrap();
    assert_eq!(of(Form::Mark), (0x4FC_BA90, 0xA9E_C948));
    assert_eq!(of(Form::Shift), (0xA1_24E0, 0));
    assert_eq!(of(Form::Conditions), (0xA1_24F0, 0));
    assert_eq!(of(Form::Draw), (0xDD_8445, 0xDD_A4F0));
    assert_eq!(of(Form::Object), (0xDD_A51C, 0x50F_B340));
    for skip in 0..all.len() {
        let mut rest = all.clone();
        let row = rest.remove(skip);
        assert!(shape(&rest).is_err(), "row {skip} missing");
        rest.extend([row, row]);
        assert!(shape(&rest).is_err(), "row {skip} twice");
        let mut changed = table.clone();
        changed.sites[skip].bytes[4] ^= 1;
        assert!(decode(&changed.sites[skip]).is_err(), "row {skip} changed");
    }
}
