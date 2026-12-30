use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use enginehook_seam::sitetable::SiteTable;
use enginehook_settings::fixes::Fix;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::clock::{Clock, Rule};
use super::rows::{BAD_ROWS, parse};
use super::time::{self, BAD_BYTES, NEXT_OF_3, NEXT_OF_6, OTHER_CODES, SLOTS, Slot, fill, load_of_3, load_of_6, used};
use super::*;

/// The slots and the ways on are the process's: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

fn after(rate: f64, frames: usize) -> Clock {
    let mut clock = Clock::new();
    (0..frames).for_each(|_| clock.add((1.0 / rate) as f32));
    clock
}

fn float(rule: Rule, constant: f32, clock: &Clock) -> f32 {
    f32::from_bits(rule.bits(constant, 0, clock))
}

#[test]
fn at_30_frames_a_second_every_shipped_slot_is_the_scripts_own_constant() {
    let (_, slots) = parse(ROWS).unwrap();
    // As the title's limiter keeps it: a little more than the exact step.
    for rate in [30.0, 29.95] {
        for frames in [0, 1, 7, 600, 20_000] {
            let clock = after(rate, frames);
            for Slot { number, rule, constant } in &slots {
                let plain = rule.plain(*constant);
                assert_eq!(rule.bits(*constant, plain, &clock), plain, "slot {number} at {rate} after {frames}");
            }
        }
    }
}

#[test]
fn a_count_lasts_as_long_at_every_rate() {
    for (rate, ten, hundred) in [(15.0, 5, 50), (30.0, 10, 100), (60.0, 20, 200), (120.0, 40, 400), (240.0, 80, 800)] {
        let clock = after(rate, 9000);
        assert_eq!((Rule::Count.bits(10.0, 0, &clock), Rule::Count.bits(100.0, 0, &clock)), (ten, hundred), "{rate}");
    }
}

#[test]
fn one_long_frame_is_one_long_frame_of_the_wait() {
    // At 120 a second, a frame of 1/15 s in the last third of a second: the
    // wait has 33 frames, not five.
    let mut clock = after(120.0, 1000);
    clock.add(1.0 / 15.0);
    (0..10).for_each(|_| clock.add(1.0 / 120.0));
    assert_eq!(Rule::Count.bits(10.0, 0, &clock), 33);
    (0..40).for_each(|_| clock.add(1.0 / 120.0));
    assert_eq!(Rule::Count.bits(10.0, 0, &clock), 40);
}

#[test]
fn a_mark_stands_still_while_the_rate_wavers() {
    let clock = after(120.0, 1000);
    assert_eq!(Rule::Mark.bits(20.0, 20, &clock), 80);
    assert_eq!(Rule::Mark.bits(20.0, 76, &clock), 76);
    assert_eq!(Rule::Mark.bits(20.0, 72, &clock), 72);
    assert_eq!(Rule::Mark.bits(20.0, 71, &clock), 80);
}

#[test]
fn steps_shares_and_factors_add_up_to_the_same_in_a_second() {
    for rate in [20.0f64, 60.0, 120.0, 240.0] {
        let clock = after(rate, 10);
        let (mut sum, mut left, mut speed) = (0.0f64, 1.0f64, 1.0f64);
        for _ in 0..rate as usize {
            sum += f64::from(float(Rule::Step, 0.03, &clock));
            left *= 1.0 - f64::from(float(Rule::Share, 0.125, &clock));
            speed *= f64::from(float(Rule::Power, 0.8, &clock));
        }
        assert!((sum - 0.9).abs() < 1e-4, "{rate}: {sum}");
        assert!((left / 0.875f64.powi(30) - 1.0).abs() < 1e-3, "{rate}: {left}");
        assert!((speed / 0.8f64.powi(30) - 1.0).abs() < 1e-3, "{rate}: {speed}");
    }
}

#[test]
fn what_is_no_step_is_left_out() {
    let mut clock = after(120.0, 1000);
    for step in [0.0, -1.0, f32::NAN, f32::INFINITY, 1.0] {
        clock.add(step);
    }
    assert_eq!(Rule::Count.bits(10.0, 0, &clock), 40);
}

#[test]
fn only_the_slots_of_loaded_scripts_are_worked_out() {
    let _one = ONE.lock().unwrap();
    let slots = [Slot { number: 200, rule: Rule::Count, constant: 10.0 }, Slot { number: 201, rule: Rule::Count, constant: 10.0 }];
    slots.iter().for_each(|slot| SLOTS[usize::from(slot.number)].store(10, Ordering::Relaxed));
    used(201);
    fill(&slots, &after(120.0, 1000));
    assert_eq!((SLOTS[200].load(Ordering::Relaxed), SLOTS[201].load(Ordering::Relaxed)), (10, 40));
}

/// Runs one of our instructions as the interpreter does: a jump, the operand
/// at `[rsp+30h]`, `r13` on the pointer to the stack's end. The way on comes
/// back here.
#[unsafe(naked)]
extern "system" fn interpret(_code: usize, _operand: u64, _end: *mut *mut u64) {
    core::arch::naked_asm!(
        "push r13",
        "sub rsp, 0x40",
        "mov qword ptr [rsp + 0x30], rdx",
        "mov r13, r8",
        "lea rax, [rip + 2f]",
        "mov qword ptr [rip + {three}], rax",
        "mov qword ptr [rip + {six}], rax",
        "jmp rcx",
        "2:",
        "add rsp, 0x40",
        "pop r13",
        "ret",
        three = sym NEXT_OF_3,
        six = sym NEXT_OF_6,
    )
}

#[test]
fn the_two_instructions_put_their_slot_on_the_stack() {
    let _one = ONE.lock().unwrap();
    const FULL: u64 = 0xAAAA_AAAA_AAAA_AAAA;
    SLOTS[250].store(0x8123_4567, Ordering::Relaxed);
    let run = |code: extern "system" fn()| {
        let mut stack = [FULL; 4];
        let start = &raw mut stack[1];
        let mut end = start;
        // The bytes after the operand are those of the next instructions.
        interpret(code as *const () as usize, 0xFFFF_FFFF_FFFF_FF00 | 250, &mut end);
        // SAFETY: both point into `stack`.
        (stack, unsafe { end.offset_from(start) })
    };
    assert_eq!(run(load_of_3), ([FULL, 0x8123_4567, FULL, FULL], 1), "64 bits, and the stack grows");
    assert_eq!(run(load_of_6), ([FULL, 0xAAAA_AAAA_8123_4567, FULL, FULL], 0), "32 bits; the title's code moves the end");
}

#[test]
fn a_slot_and_its_edits_belong_together() {
    let row = |edits: &str| format!("[[row]]\nfix = \"fix_script_time\"\nscript = 1\ncode_len = 64\nfunction = 0\nfunction_len = 64\nblake3 = \"{}\"\nedits = [{edits}]\n", "0".repeat(64));
    let slot = |number: u8, rule: &str, constant: &str| format!("[[slot]]\nnumber = {number}\nrule = \"{rule}\"\nconstant = {constant}\n");
    let three = "{ at = 0, from = \"b93e77\", to = \"e85e85\", slot = 0 }";
    let good = [slot(0, "count", "10.0"), row(three)].concat();
    let (rows, slots) = parse(&good).expect("a slot and its edit");
    assert_eq!((rows[0].slots().collect::<Vec<_>>(), slots), (vec![0], vec![Slot { number: 0, rule: Rule::Count, constant: 10.0 }]));
    let two = |second: &str| [slot(0, "count", "10.0"), slot(1, "share", "0.5"), row(&format!("{three}, {second}"))].concat();
    assert!(parse(&two("{ at = 8, from = \"f6c200000000\", to = \"ef4d84000000\", slot = 1 }")).is_ok());
    for (what, text) in [
        ("no slot", row(three)),
        ("a slot no edit reads", [slot(0, "count", "10.0"), slot(1, "count", "2.0"), row(three)].concat()),
        ("the same number twice", [slot(0, "count", "10.0"), slot(0, "count", "10.0"), row(three)].concat()),
        ("no rule", good.replace("count", "guess")),
        ("half an update", good.replace("10.0", "10.5")),
        ("too long for the clock", good.replace("10.0", "501.0")),
        ("a share of all", [slot(0, "share", "1.0"), row(three)].concat()),
        ("a step of nothing", [slot(0, "step", "0.0"), row(three)].concat()),
        ("another instruction", good.replace("e85e85", "b93e85")),
        ("ours without its slot", [slot(0, "count", "10.0"), row(&three.replace(", slot = 0", ""))].concat()),
        ("another length", good.replace("b93e77", "b93e7700").replace("e85e85", "e85e8500")),
        ("one operand for two slots", two("{ at = 8, from = \"f6c200000000\", to = \"ef4d85000000\", slot = 1 }")),
        ("two operands for one slot", two("{ at = 8, from = \"b93e00\", to = \"e85e84\", slot = 0 }, { at = 16, from = \"b93e00\", to = \"e85e83\", slot = 1 }")),
    ] {
        assert_eq!(parse(&text).err(), Some(BAD_ROWS), "{what}");
    }
}

/// Every address the rows of the clock name lies below this one.
const IMAGE: usize = 0xA95_0000;

#[test]
fn the_clock_goes_in_whole_or_not_at_all() {
    let _one = ONE.lock().unwrap();
    let table = SiteTable::parse(include_str!("../../sites/script-time.toml")).unwrap();
    let program = SiteTable::parse(SITES).unwrap();
    let observed = table.image.clone();
    // SAFETY: a fresh allocation; its pages are zero.
    let base = unsafe { VirtualAlloc(std::ptr::null(), IMAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
    assert_ne!(base, 0);
    let write = |rva: usize, bytes: &[u8]| {
        assert!(rva + bytes.len() <= IMAGE);
        // SAFETY: inside the allocation.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (base + rva) as *mut u8, bytes.len()) }
    };
    let read = |rva: usize| {
        // SAFETY: inside the allocation.
        unsafe { ((base + rva) as *const usize).read_unaligned() }
    };
    let fixes = Fixes::NONE.with(Fix::ScriptTime);
    write(program.sites[0].rva.unwrap() as usize, &program.sites[0].bytes);
    assert_eq!(install(base, &observed, fixes).err(), Some(BAD_BYTES), "an image without the code");
    for site in &table.sites {
        write(site.rva.unwrap() as usize, &site.bytes);
    }
    let entries: Vec<(usize, usize)> = table
        .sites
        .iter()
        .filter_map(|site| Some((0x655_3900 + 8 * site.fields.get("code")?.as_int()? as usize, site.rva? as usize)))
        .collect();
    assert_eq!(entries.len(), 2);
    let call = table.entry("script_update").unwrap().rva.unwrap() as usize;
    let before = (read(call), read(0x299_4ACF));
    assert_eq!(install(base, &observed, fixes).err(), Some(OTHER_CODES), "a table with other pointers");
    assert_eq!((read(call), read(0x299_4ACF), read(entries[0].0)), (before.0, before.1, 0), "nothing was written");
    for (at, code) in &entries {
        write(*at, &(base + code).to_le_bytes());
    }
    time::check(base, &observed).map(drop).expect("the whole image is as read");
    let (_, slots) = parse(ROWS).unwrap();
    time::check(base, &observed).unwrap().install(slots.clone()).expect("installed");
    assert_eq!(read(entries[0].0), load_of_3 as *const () as usize);
    assert_eq!(read(entries[1].0), load_of_6 as *const () as usize);
    assert_ne!(read(call), before.0);
    assert_eq!(NEXT_OF_3.load(Ordering::Relaxed), base + 0x3DE_263C);
    assert_eq!(NEXT_OF_6.load(Ordering::Relaxed), base + 0x3DE_6FB7);
    for slot in &slots {
        assert_eq!(SLOTS[usize::from(slot.number)].load(Ordering::Relaxed), slot.rule.plain(slot.constant));
    }
    // SAFETY: the allocation made above; nothing runs the call in it.
    unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) };
}
