//! The R8 masks the GPU renders and the CPU reads in the same call.
//!
//! - [`staged_create`] runs the engine's own create with class 0 instead: the class bits
//!   are read on this object's path only by the engine, which then gives the target the
//!   engine's own readback staging (class 2, bind 0x100); the console allocator and lock
//!   that also read it are replaced by the native create and lock, and the release reads
//!   `+0x10 & 3` and bit 6, not the class.
//! - **Pairing**: [`staged_pairing`] arms the latest-readback statement (`super::latest`)
//!   so the staging create decodes as a latest-completed READBACK child of itself, then
//!   requires the entry's staging (`entry + staging`) to be one.
//! - **Copy**: the engine's own.
//! - **Read**: the engine's own lock of the staging right after (mode 1): the newest
//!   completed target; before the first copy completed, the engine's own lock failure
//!   (256x256: null pointer, its readers answer "not visible"). Never zero-filled bytes.

use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::latest::{self, STAGING_MISSING, STAGING_NESTED};
use super::record::Record;
use super::{DEVICE_MISSING, NOT_INSTALLED};
use crate::device;

enginehook_telemetry::counters! {
    pub STAGED_CREATES = "create/texture/staged-readback-creates";
    pub STAGED_PAIRINGS = "create/texture/staged-readback-pairings";
}

/// The create's arguments are not the stated ones (class, bind, no request),
/// or the created texture is not a one-mip single-slice target of the class
/// the hook asked for.
pub const SHAPE: Refusal = Refusal::new("texture-staged-readback-shape");
/// The record handed to the pairing is not class 0: the engine would not
/// make its staging.
pub const CLASS: Refusal = Refusal::new("texture-staged-readback-class");

/// The rows' build facts (`sites/texture.toml`, forms
/// `staged-readback-create` and `staged-readback-pairing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StagedFacts {
    pub create: usize,
    pub pairing: usize,
    /// The class and bind the caller states.
    pub class: u8,
    pub bind: u32,
    /// The class the hook passes instead.
    pub staged_class: u8,
    /// The staging record's offset in a pairing entry.
    pub staging: usize,
}

static FACTS: OnceLock<StagedFacts> = OnceLock::new();

/// Publishes the facts before the rows are patched.
pub(super) fn set_facts(facts: StagedFacts) {
    let _ = FACTS.set(facts);
}

/// The caller states the row's class and bind and passes no request. Pure.
pub fn args_ok(facts: &StagedFacts, request: u64, class: u64, bind: u64) -> bool {
    request == 0 && class as u8 == facts.class && bind as u32 == facts.bind
}

/// The created record took the class the hook asked for and is a one-mip
/// single-slice texture. Pure.
pub fn created_ok(facts: &StagedFacts, record: &Record, mips: u16, depth: u16) -> bool {
    record.alloc_class() == u16::from(facts.staged_class) && mips == 1 && depth == 1
}

type Create = extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

/// Replaces a mask creator's call: the engine's own create with the row's
/// class (0), so the engine's pairing makes the readback staging.
#[allow(clippy::too_many_arguments)]
pub extern "system" fn staged_create(
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    request: u64,
    class: u64,
    a8: u64,
    bind: u64,
) -> u64 {
    let args = [
        ("request", Value::Hex(request)),
        ("class", Value::U(class & 0xFF)),
        ("bind", Value::Hex(bind & 0xFFFF_FFFF)),
    ];
    let Some(facts) = FACTS.get().filter(|f| f.create != 0) else { super::call_sites::stop_located(NOT_INSTALLED, &args) };
    if !args_ok(facts, request, class, bind) {
        super::call_sites::stop_located(SHAPE, &args);
    }
    // SAFETY: the engine's function, verified against the rows' rel32.
    let engine: Create = unsafe { std::mem::transmute::<usize, Create>(facts.create) };
    let holder = engine(a1, a2, a3, a4, a5, request, u64::from(facts.staged_class), a8, bind) as usize;
    let fields = [args[1], ("holder", Value::Hex(holder as u64))];
    // SAFETY: the holder the engine just returned: `+8` its texture record,
    // the record's `+0x20` the native texture the create seam published.
    let created = (holder != 0).then(|| unsafe { ((holder + 8) as *const usize).read() }).filter(|&r| r != 0).map(|rec| {
        // SAFETY: as above.
        let (record, resource) = unsafe { (Record::read(rec as *const u8), ((rec + 0x20) as *const usize).read()) };
        (record, resource)
    });
    let Some((record, resource)) = created.filter(|(_, resource)| *resource != 0) else {
        super::call_sites::stop_located(SHAPE, &fields)
    };
    let raw = resource as *mut std::ffi::c_void;
    // SAFETY: the native texture the create seam published.
    let Some(texture) = (unsafe { ID3D12Resource::from_raw_borrowed(&raw) }) else {
        super::call_sites::stop_located(SHAPE, &fields)
    };
    // SAFETY: a live resource.
    let d = unsafe { texture.GetDesc() };
    if !created_ok(facts, &record, d.MipLevels, d.DepthOrArraySize) {
        super::call_sites::stop_located(SHAPE, &fields);
    }
    enginehook_telemetry::count!(STAGED_CREATES);
    holder as u64
}

type Pairing = extern "system" fn(usize, usize);

/// Replaces a mask creator's call: the engine's own pairing under the
/// latest-readback statement, then the entry's staging must be a
/// latest-completed child.
pub extern "system" fn staged_pairing(entry: usize, record: usize) {
    let fields = [("entry", Value::Hex(entry as u64)), ("record", Value::Hex(record as u64))];
    let Some(facts) = FACTS.get().filter(|f| f.pairing != 0) else { super::call_sites::stop_located(NOT_INSTALLED, &fields) };
    if device::owner().is_none() {
        super::call_sites::stop_located(DEVICE_MISSING, &fields);
    }
    // SAFETY: the texture record `staged_create`'s holder carries.
    let class = (record != 0).then(|| unsafe { Record::read(record as *const u8) }.alloc_class());
    if class != Some(u16::from(facts.staged_class)) {
        super::call_sites::stop_located(CLASS, &fields);
    }
    if !latest::arm() {
        super::call_sites::stop_located(STAGING_NESTED, &fields);
    }
    // SAFETY: the engine's function, verified against the rows' rel32; same two
    // arguments, no return value.
    let engine: Pairing = unsafe { std::mem::transmute::<usize, Pairing>(facts.pairing) };
    engine(entry, record);
    latest::disarm();
    // SAFETY: the entry the engine just filled; the staging record's `+0x20`
    // is the native resource the create seam published.
    let staging = unsafe { ((entry + facts.staging) as *const usize).read() };
    // SAFETY: `staging` is not null here: the staging record, readable at +0x20.
    let resource = (staging != 0).then(|| unsafe { ((staging + 0x20) as *const usize).read() }).unwrap_or(0);
    if resource == 0 || !enginehook_d3d12::texture::readback::is_latest(resource as *mut _) {
        super::call_sites::stop_located(STAGING_MISSING, &[fields[0], ("staging", Value::Hex(staging as u64))]);
    }
    enginehook_telemetry::count!(STAGED_PAIRINGS);
}
