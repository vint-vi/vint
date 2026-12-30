//! Seam `create/interface-requests`: the interface's builder requests no
//! pipeline that no draw of the title can select.
//!
//! At its start the title asks for every prepared interface program in every
//! blend, depth and target state. Its own code can never draw with more than
//! half of them. The hooks sit in that builder: one notes the program's number,
//! one answers each request. A request no draw can select ([`rule`]) is not
//! passed on. If the title ever asks for such a pipeline to draw with it, the
//! proof is wrong: one error line names the program ([`check`]), and the title
//! creates the pipeline as it does any it did not request at its start.
//!
//! Cost: a few thousand requests at the start, one map lookup for each create,
//! nothing on the draw path.

mod install;
mod numbers;
mod rule;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError, RwLock};

use enginehook_contract::refusal::{Refusal, hex, stop, stop_with};
use enginehook_telemetry::count;

pub use install::{audit, install};
use rule::{BLENDS, DEPTHS, Interface, States};

/// Seam name.
pub const SEAM: &str = "create/interface-requests";

enginehook_telemetry::counters! {
    // Requests of the builder that were not passed on.
    pub LEFT_OUT = "create/interface-requests/left-out";
    // Requests passed on.
    pub ASKED = "create/interface-requests/asked";
    // Left-out pipelines the title asked for after all: none by the proof.
    pub ASKED_AFTER_ALL = "create/interface-requests/asked-after-all";
}

/// One program object has two numbers.
const SHARED_PROGRAM: Refusal = Refusal::new("interface-program-two-numbers");
/// A hook ran before its original was stored.
const NOT_INSTALLED: Refusal = Refusal::new("interface-requests-not-installed");

/// The program table within the renderer, and the renderer's state handles.
const PROGRAMS: usize = 0x1250;
const BLEND_HANDLES: usize = 0x9F12;
const DEPTH_HANDLES: usize = 0x9F64;

/// The pipeline key: program, blend and depth handles, targets.
const KEY_BLEND: usize = 0x10;
const KEY_DEPTH: usize = 0x12;
const KEY_TARGETS: usize = 0x17;
/// The key within the title's pipeline record.
const RECORD_KEY: usize = 0x08;

/// The title's functions (absolute), set by `install`.
static NUMBER: AtomicUsize = AtomicUsize::new(0);
static PROGRAM: AtomicUsize = AtomicUsize::new(0);
static REQUEST: AtomicUsize = AtomicUsize::new(0);
static BUILD: AtomicUsize = AtomicUsize::new(0);

static INTERFACE: LazyLock<RwLock<Interface>> = LazyLock::new(|| RwLock::new(Interface::new()));

/// The fields that tell one left-out pipeline from another.
type LeftOut = (usize, u16, u16, [u8; 9]);

/// What the builder asked for since the last report.
#[derive(Default)]
struct Asked {
    passed: usize,
    left_out: HashSet<LeftOut>,
}

/// The programs [`check`] has named, by number.
static NAMED: LazyLock<Mutex<HashSet<u32>>> = LazyLock::new(Mutex::default);

static BUILT: LazyLock<Mutex<Asked>> = LazyLock::new(Mutex::default);

/// What a left-out request is answered with. The builder only tests each
/// answer for zero, which would mean the interface cannot start.
const DONE: u64 = 1;

fn original(function: &AtomicUsize) -> usize {
    match function.load(Ordering::Acquire) {
        0 => stop(SEAM, NOT_INSTALLED),
        address => address,
    }
}

/// The program, blend and depth of a key.
///
/// # Safety
/// `key` is a pipeline key of the title.
unsafe fn states_of(key: *const u8) -> (usize, u16, u16) {
    // SAFETY: by contract; the title fills the same fields before it asks.
    unsafe {
        (
            key.cast::<usize>().read_unaligned(),
            key.add(KEY_BLEND).cast::<u16>().read_unaligned(),
            key.add(KEY_DEPTH).cast::<u16>().read_unaligned(),
        )
    }
}

/// The hook at the builder's call that finds the program of one slot.
extern "system" fn program(table: usize, slot: u32) -> usize {
    // SAFETY: `install` stored the verified calls' targets, which have these
    // signatures: the slot's program object, and the slot's number.
    let (find, number) = unsafe {
        (
            std::mem::transmute::<usize, extern "system" fn(usize, u32) -> usize>(original(&PROGRAM)),
            std::mem::transmute::<usize, extern "system" fn(u32) -> u32>(original(&NUMBER)),
        )
    };
    let object = find(table, slot);
    // The builder skips a slot without a program.
    if object != 0 {
        let renderer = table - PROGRAMS;
        // SAFETY: the builder passes the table inside the live renderer, and
        // reads its keys' handles from these same two arrays.
        let states = unsafe {
            States {
                blend: ((renderer + BLEND_HANDLES) as *const [u16; BLENDS]).read_unaligned(),
                depth: ((renderer + DEPTH_HANDLES) as *const [u16; DEPTHS]).read_unaligned(),
            }
        };
        let number = number(slot);
        let noted = INTERFACE.write().unwrap_or_else(PoisonError::into_inner).note(object, number, states);
        if let Err(shared) = noted {
            stop_with(SEAM, SHARED_PROGRAM, &[("number", hex(number)), ("had", hex(shared.had))]);
        }
    }
    object
}

/// The hook at each request of the builder.
extern "system" fn request(key: *const u8) -> u64 {
    // SAFETY: the key the builder just filled.
    let (object, blend, depth) = unsafe { states_of(key) };
    let left_out = INTERFACE.read().unwrap_or_else(PoisonError::into_inner).left_out(object, blend, depth);
    if left_out.is_some() {
        count!(LEFT_OUT);
        // SAFETY: as above; eight colour formats and the depth format.
        let targets = unsafe { key.add(KEY_TARGETS).cast::<[u8; 9]>().read() };
        built().left_out.insert((object, blend, depth, targets));
        return DONE;
    }
    count!(ASKED);
    built().passed += 1;
    // SAFETY: `install` stored the verified call's target; it takes the key.
    let ask = unsafe { std::mem::transmute::<usize, extern "system" fn(*const u8) -> u64>(original(&REQUEST)) };
    ask(key)
}

fn built() -> std::sync::MutexGuard<'static, Asked> {
    BUILT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The hook at the builder's last pass: says what the whole build left out.
extern "system" fn last_pass(renderer: usize, targets: *const u8, with_depth: u8) -> u8 {
    // SAFETY: `install` stored the verified call's target, of this signature.
    let build = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize, *const u8, u8) -> u8>(original(&BUILD))
    };
    let answer = build(renderer, targets, with_depth);
    let asked = std::mem::take(&mut *built());
    tracing::info!(
        left_out = asked.left_out.len(),
        requested = asked.passed,
        "interface: pipelines no draw can select are not created"
    );
    answer
}

/// Says so, once for each program, when the pipeline of `record`, about to be
/// created, is one the rule leaves out: a draw asked for it, and the rule is
/// wrong for it. The title's own create of exactly that pipeline goes on.
/// Called at the title's one graphics pipeline decision.
///
/// # Safety
/// `record` is the title's pipeline record.
pub(crate) unsafe fn check(record: *const u8) {
    // SAFETY: by contract; the record holds its key.
    let (object, blend, depth) = unsafe { states_of(record.add(RECORD_KEY)) };
    let left_out = INTERFACE.read().unwrap_or_else(PoisonError::into_inner).left_out(object, blend, depth);
    let Some(number) = left_out else { return };
    count!(ASKED_AFTER_ALL);
    if NAMED.lock().unwrap_or_else(PoisonError::into_inner).insert(number) {
        tracing::error!(
            program = format_args!("{number:#x}"),
            blend,
            depth,
            "interface-pipeline-left-out: a draw asked for a pipeline the rule on the interface left out; \
             the title creates it now, and leaves its draws out until it is ready"
        );
    }
}
