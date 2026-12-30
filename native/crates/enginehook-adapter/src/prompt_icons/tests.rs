use std::sync::Mutex;

use enginehook_seam::sitetable::{ImageIdentity, SiteTable};

use super::install::{Form, decode};
use super::*;

const ROWS: &str = include_str!("../../sites/prompt-icons.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the row parses")
}

#[test]
fn the_rows_are_the_entry_of_the_lookup_and_the_calls_of_the_text() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|row| decode(row).unwrap()).collect();
    let found: Vec<_> = rows.iter().map(|row| (row.rva, row.bytes.len(), row.form)).collect();
    assert_eq!(
        found,
        [
            (0x58f_2b90, 14, Form::Lookup),
            (0x2a5_2fbc, 5, Form::Text(0x59_ab40)),
            (0x1be_3e06, 5, Form::Mark(0x5b6_c900)),
        ]
    );
}

#[test]
fn other_bytes_another_image_and_another_set_of_rows_are_refused() {
    let name = |refused: Result<(), Refusal>| refused.unwrap_err().name();
    let mut changed = table();
    changed.sites[0].bytes[3] ^= 1;
    assert_eq!(decode(&changed.sites[0]).err().map(|r| r.name()), Some("prompt-icons-site-row"));
    let table = table();
    let other = ImageIdentity { blake3: "0".repeat(64), ..table.image.clone() };
    assert_eq!(name(install_table(&table, 0, &other)), "prompt-icons-image-mismatch");
    let mut none = SiteTable::parse(ROWS).unwrap();
    none.sites.clear();
    assert_eq!(name(install_table(&none, 0, &table.image)), "prompt-icons-site-row");
    let mut one = SiteTable::parse(ROWS).unwrap();
    one.sites.pop();
    assert_eq!(name(install_table(&one, 0, &table.image)), "prompt-icons-site-row");
    let mut turned = SiteTable::parse(ROWS).unwrap();
    turned.sites.swap(1, 2);
    assert_eq!(name(install_table(&turned, 0, &table.image)), "prompt-icons-site-row");
    for at in [1, 2] {
        let mut moved = SiteTable::parse(ROWS).unwrap();
        moved.sites[at].rva = moved.sites[at].rva.map(|rva| rva + 1);
        assert_eq!(decode(&moved.sites[at]).err().map(|r| r.name()), Some("prompt-icons-site-row"), "a call of another function");
    }
}

static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Has every class but `missing.Icon`.
unsafe extern "system" fn titles_lookup(vm: usize, domain: usize, out: *mut Value, name: *const u8, len: u32) {
    assert_eq!((vm, domain), (1, 2));
    // SAFETY: called by the hook with its caller's or the answer's name.
    let name = std::str::from_utf8(unsafe { std::slice::from_raw_parts(name, len as usize) }).unwrap();
    let object = if name == "missing.Icon" { 0 } else { name.len() };
    // SAFETY: the test's own value.
    unsafe { out.write(Value { kind: 0x20C, more: [0; 3], object }) };
    ASKED.lock().unwrap().push(name.to_owned());
}

fn ask(name: &str) -> (usize, Vec<String>) {
    let mut out = Value { kind: 0, more: [0; 3], object: 0 };
    // SAFETY: the stand-in above takes these.
    unsafe { class_lookup(1, 2, &raw mut out, name.as_ptr(), name.len() as u32) };
    (out.object, std::mem::take(&mut *ASKED.lock().unwrap()))
}

static MADE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Makes every class but `missing.Icon`; only the low byte says so.
unsafe extern "system" fn titles_create(parent: usize, out: usize, name: *const c_char, instance: usize, flags: i32, count: i32, arguments: usize) -> u32 {
    assert_eq!((parent, out, instance, flags, count, arguments), (1, 2, 3, 1, 0, 0));
    // SAFETY: called by the hook with its caller's or the answer's name.
    let name = unsafe { CStr::from_ptr(name) }.to_str().unwrap().to_owned();
    let made = if name == "missing.Icon" { 0x100 } else { 0x101 };
    MADE.lock().unwrap().push(name);
    made
}

/// Says that every text is a mark, in the low byte only.
unsafe extern "system" fn titles_read(reader: usize, mark: *const c_char, out: usize) -> u32 {
    assert_eq!((reader, out), (1, 3));
    if mark.is_null() { 0x100 } else { 0x101 }
}

#[test]
fn the_pictures_of_a_mark_are_for_the_control_it_names() {
    READ.store(titles_read as *const () as usize, Ordering::Release);
    // SAFETY: the stand-in above takes these.
    let read = |mark: *const c_char| (unsafe { text_mark(1, mark, 3) }, MARKED.get());
    for (mark, meant) in [
        (c"~INPUT_VEH_FLY_THROTTLE_UP~", Meant::Flying),
        (c"~INPUT_VEH_PLANE_THROTTLE_DOWN~ to descend, and so on", Meant::Flying),
        (c"INPUTGROUP_FLY", Meant::Flying),
        (c"~INPUT_VEH_HANDBRAKE|UrgentPulse~", Meant::Riding),
        (c"~INPUT_DIVE_ASCEND~", Meant::OnFoot),
        (c"~INPUT_DIVE~ to dive", Meant::Dive),
        (c"~INPUT_SHOW_SWITCH_CHARACTER~", Meant::SwitchCharacter),
        (c"~INPUT_SPECIAL_ABILITY|UrgentPulse~", Meant::SpecialAbility),
        (c"~INPUT_FRONTEND_ACCEPT~", Meant::Now),
        (c"~BLIP_1~", Meant::Now),
        (c"", Meant::Now),
    ] {
        assert_eq!(read(mark.as_ptr()), (0x101, meant), "{mark:?}");
    }
    read(c"~INPUT_VEH_HORN~".as_ptr());
    assert_eq!(read(std::ptr::null()), (0x100, Meant::Now));
}

fn make(name: &CStr) -> (u32, Vec<String>) {
    // SAFETY: the stand-in above takes these.
    let made = unsafe { text_picture(1, 2, name.as_ptr(), 3, 1, 0, 0) };
    (made, std::mem::take(&mut *MADE.lock().unwrap()))
}

#[test]
fn another_class_is_looked_up_first_and_the_titles_when_there_is_none() {
    LOOKUP.store(titles_lookup as *const () as usize, Ordering::Release);
    assert_eq!(ask("a.Icon"), (6, vec!["a.Icon".to_owned()]), "nobody answers yet");
    let answer: Answer = |name, meant| match name {
        b"a.Icon" if meant == Meant::Flying => Some(b"ours.Flying"),
        b"a.Icon" => Some(b"ours.Live"),
        b"b.Icon" => Some(b"missing.Icon"),
        _ => None,
    };
    CREATE.store(titles_create as *const () as usize, Ordering::Release);
    assert_eq!(make(c"a.Icon"), (0x101, vec!["a.Icon".to_owned()]), "nobody answers yet");
    assert!(answer_with(answer) && !answer_with(answer));
    assert_eq!(ask("a.Icon"), (9, vec!["ours.Live".to_owned()]));
    assert_eq!(ask("b.Icon"), (6, vec!["missing.Icon".to_owned(), "b.Icon".to_owned()]));
    assert_eq!(ask("c.Other"), (7, vec!["c.Other".to_owned()]));
    // The same names for a picture in a line of text.
    assert_eq!(make(c"a.Icon"), (0x101, vec!["ours.Live".to_owned()]));
    assert_eq!(make(c"b.Icon"), (0x101, vec!["missing.Icon".to_owned(), "b.Icon".to_owned()]));
    assert_eq!(make(c"c.Other"), (0x101, vec!["c.Other".to_owned()]));
    MARKED.set(Meant::Flying);
    assert_eq!(make(c"a.Icon"), (0x101, vec!["ours.Flying".to_owned()]));
    assert_eq!(ask("a.Icon").1, ["ours.Live"], "a prompt has no mark");
    // Two sticks on the pad, one key: the second picture knows it is that.
    MARKED.set(Meant::SpecialAbility);
    make(c"a.Icon");
    assert_eq!(MARKED.get(), Meant::SpecialAbilityToo);
    make(c"a.Icon");
    assert_eq!(MARKED.get(), Meant::SpecialAbilityToo);
}
