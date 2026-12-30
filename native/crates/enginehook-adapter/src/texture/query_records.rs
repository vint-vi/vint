//! The GPU→CPU readback of the engine's query records.
//!
//! The engine builds 32 records (656 B) whose texture (DXGI 50 R8G8_UINT,
//! `w x w`, one mip, linear, class 3) a compute Dispatch writes (state 1) and
//! the CPU reads two frames later (state 3) through its CPU address and the XG
//! computer's `CopyFromSubresource`. Three rows:
//!
//! - **Create** ([`query_record_create`]): the engine's own create runs, then
//!   the texture's `Purpose::Readback` child is booked at the footprint pitch
//!   (`host::Rows::Footprint`) and marked copied at the write end.
//! - **Write end** ([`write_end_entry`], right after the Dispatch; no write to
//!   `rsi` until the call): the copy is recorded on the context's current
//!   console list (`[[ctx+8]+0x127C8]`), then the engine's own function runs.
//!   A device context of kind 1 or 2, whose current list is at `+0x127C8`.
//! - **Reader** ([`query_record_reader`]): the reader's pitch (the computer
//!   wrapper `+0x10`, `MipLayout.PitchBytes`, read by slot 9 as the source row
//!   stride) must be the child's footprint pitch; the copy's fence is waited
//!   (bounded); the answer is the child's mapped pointer.
//!
//! Every failure is a `STRICT STOP` naming the record, texture and values.

use std::sync::OnceLock;

use enginehook_contract::refusal::{Field, Refusal, Value};
use enginehook_d3d12::texture::readback as host;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::readback::{NotReady, attach, object_resource, ready};
use super::{DEVICE_MISSING, NOT_INSTALLED};
use crate::device;

/// The create's arguments or the created texture are not the decoded shape
/// (format, `w x w`, one mip, no array).
pub const SHAPE: Refusal = Refusal::new("texture-query-record-shape");
/// The engine context or its current console list is null at the write end.
pub const NO_LIST: Refusal = Refusal::new("texture-query-record-list");
/// The record's computer wrapper is null at the read.
pub const NO_COMPUTER: Refusal = Refusal::new("texture-query-record-computer");
/// The reader's row pitch (computer `+0x10`) is not the child's footprint
/// pitch: slot 9 would read the wrong rows.
pub const PITCH: Refusal = Refusal::new("texture-query-record-pitch");
/// The reader asked a texture with no write-end readback child.
pub const NO_CHILD: Refusal = Refusal::new("texture-query-record-no-child");

/// The rows' build facts (image RVAs and offsets, `sites/texture.toml`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct QueryFacts {
    /// The create the create row runs.
    pub create: usize,
    /// The DXGI format the create row's `dl` must be.
    pub format: u32,
    /// The state write the write-end row runs.
    pub write_end: usize,
    /// Record offsets: the state pair (`rcx` of the write-end call) and the
    /// texture object.
    pub state: usize,
    pub texture: usize,
    /// Engine context: the device context at `ctx + context_device`, its
    /// current console list at `+ context_list`.
    pub context_device: usize,
    pub context_list: usize,
    /// The computer wrapper pointer (image RVA) and its pitch field.
    pub computer: usize,
    pub computer_pitch: usize,
}

static FACTS: OnceLock<QueryFacts> = OnceLock::new();

/// Publishes the facts with absolute addresses before the rows are patched.
pub(super) fn set_facts(image_base: usize, facts: QueryFacts) {
    let _ = FACTS.set(QueryFacts {
        create: image_base + facts.create,
        write_end: image_base + facts.write_end,
        computer: image_base + facts.computer,
        ..facts
    });
}

/// The create's arguments are the decoded shape: `format`, one mip, no array,
/// class 3. Pure.
pub(super) fn create_args_ok(facts: &QueryFacts, format: u32, a4: u64, a5: u32) -> bool {
    format & 0xFF == facts.format && a4 == 0 && a5 == 0
}

/// The created texture is `width x width` of the decoded format. Pure.
pub(super) fn texture_ok(facts: &QueryFacts, width: u32, desc: (u64, u32, u16, u16, u32)) -> bool {
    let (w, h, depth, mips, format) = desc;
    w == u64::from(width) && h == width && depth == 1 && mips == 1 && format == facts.format
}

/// The reader's pitch equals the child's. Pure.
pub(super) fn pitch_ok(computer_pitch: u32, child_pitch: u32) -> bool {
    computer_pitch != 0 && computer_pitch == child_pitch
}

#[cold]
#[inline(never)]
fn stop(refusal: Refusal, fields: &[Field<'_>]) -> ! {
    super::call_sites::stop_located(refusal, fields)
}

type Create = extern "system" fn(usize, u32, u32, u64, u32) -> u64;

/// Replaces the engine's call: the engine's own create, then the texture's
/// write-end readback child.
pub extern "system" fn query_record_create(object: usize, format: u32, width: u32, a4: u64, a5: u32) -> u64 {
    let Some(facts) = FACTS.get() else { stop(NOT_INSTALLED, &[("object", Value::Hex(object as u64))]) };
    let width = width & 0xFFFF;
    let args = [
        ("object", Value::Hex(object as u64)),
        ("format", Value::U(u64::from(format & 0xFF))),
        ("width", Value::U(u64::from(width))),
        ("a4", Value::Hex(a4)),
        ("a5", Value::Hex(u64::from(a5))),
    ];
    if !create_args_ok(facts, format, a4, a5) {
        stop(SHAPE, &args);
    }
    // SAFETY: the engine's function, verified against the row's rel32.
    let engine: Create = unsafe { std::mem::transmute::<usize, Create>(facts.create) };
    let answer = engine(object, format, width, a4, a5);
    let Some(owner) = device::owner() else { stop(DEVICE_MISSING, &args) };
    // SAFETY: the record's texture object the engine just filled.
    let resource = unsafe { object_resource(object) }.unwrap_or_else(|refusal| stop(refusal, &args));
    let raw = resource as *mut std::ffi::c_void;
    // SAFETY: the native texture the create seam published at `+0x20`.
    let Some(texture) = (unsafe { ID3D12Resource::from_raw_borrowed(&raw) }) else { stop(SHAPE, &args) };
    // SAFETY: a live resource.
    let d = unsafe { texture.GetDesc() };
    if !texture_ok(facts, width, (d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0 as u32)) {
        stop(SHAPE, &[("resource", Value::Hex(resource as u64)), ("host_width", Value::U(d.Width)), ("host_format", Value::U(d.Format.0 as u64))]);
    }
    if let Err(refusal) = attach(owner, resource, host::Rows::Footprint, true) {
        stop(refusal, &[("resource", Value::Hex(resource as u64)), ("object", Value::Hex(object as u64))]);
    }
    answer
}

type WriteEnd = extern "system" fn(usize, usize, usize) -> u64;

/// The write-end row's target: `rsi` (the engine context) becomes the
/// fourth argument of [`query_record_write_end`].
#[unsafe(naked)]
pub extern "system" fn write_end_entry() {
    core::arch::naked_asm!("mov r9, rsi", "jmp {hook}", hook = sym query_record_write_end)
}

/// Replaces a call after the Dispatch: records the copy of the record's
/// texture on the context's list, then the engine's own state write.
extern "system" fn query_record_write_end(state: usize, a2: usize, a3: usize, context: usize) -> u64 {
    let Some(facts) = FACTS.get() else { stop(NOT_INSTALLED, &[("state", Value::Hex(state as u64))]) };
    let record = state.wrapping_sub(facts.state);
    let base = [("record", Value::Hex(record as u64)), ("context", Value::Hex(context as u64))];
    // SAFETY: the record's texture object (engine static records).
    let resource = unsafe { object_resource(record + facts.texture) }.unwrap_or_else(|refusal| stop(refusal, &base));
    // SAFETY: `rsi` is the live engine context of the Dispatch just recorded;
    // each pointer is checked before it is followed.
    let list = unsafe {
        let device = if context == 0 { 0 } else { ((context + facts.context_device) as *const usize).read() };
        if device == 0 { 0 } else { ((device + facts.context_list) as *const usize).read() }
    };
    if list == 0 {
        stop(NO_LIST, &[base[0], base[1], ("resource", Value::Hex(resource as u64))]);
    }
    // SAFETY: the context's current list (checked against the console table
    // inside) and the record's live texture.
    if let Err(refusal) = unsafe { enginehook_d3d12::console::list::record_write_end_copy(list as *mut _, resource as *mut _) } {
        stop(refusal, &[base[0], base[1], ("resource", Value::Hex(resource as u64)), ("list", Value::Hex(list as u64))]);
    }
    // SAFETY: the engine's function, verified against the row's rel32.
    let engine: WriteEnd = unsafe { std::mem::transmute::<usize, WriteEnd>(facts.write_end) };
    engine(state, a2, a3)
}

/// Replaces a call in state 3: the child's mapped pointer once the copy's
/// fence completed.
pub extern "system" fn query_record_reader(source: u64, resource: u64) -> u64 {
    let fields = [("resource", Value::Hex(resource)), ("source", Value::Hex(source))];
    let Some(facts) = FACTS.get() else { stop(NOT_INSTALLED, &fields) };
    let Some(owner) = device::owner() else { stop(DEVICE_MISSING, &fields) };
    let Some((_, child)) = host::at_write_end(resource as *mut _) else { stop(NO_CHILD, &fields) };
    // SAFETY: the engine static the row names; checked before it is followed.
    let wrapper = unsafe { (facts.computer as *const usize).read() };
    if wrapper == 0 {
        stop(NO_COMPUTER, &fields);
    }
    // SAFETY: the live computer wrapper the engine built.
    let pitch = unsafe { ((wrapper + facts.computer_pitch) as *const u32).read() };
    if !pitch_ok(pitch, child.row_pitch) {
        stop(PITCH, &[fields[0], ("computer_pitch", Value::U(u64::from(pitch))), ("child_pitch", Value::U(u64::from(child.row_pitch)))]);
    }
    if let Err(not_ready) = ready(owner, resource as usize) {
        report(&not_ready, source);
    }
    let mapped = owner
        .keys()
        .get(resource as usize)
        .and_then(|parent| owner.book().readback().of(parent))
        .map(|tie| tie.mapped);
    match mapped {
        Some(mapped) if mapped != 0 => mapped as u64,
        _ => stop(NO_CHILD, &fields),
    }
}

#[cold]
#[inline(never)]
fn report(not_ready: &NotReady, source: u64) -> ! {
    not_ready.stop(&[("source", Value::Hex(source))])
}
