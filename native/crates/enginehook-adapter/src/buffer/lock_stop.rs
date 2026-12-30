//! The stop of a refused CPU lock (seam `lock/buffer`): fixable from the log
//! alone.
//!
//! It names what the engine passed (the lock record: its engine record, the
//! `+0x38` subresource or offset word, the `+0x3C` mode byte), what that
//! record is (tag, flags, bind, the texture's shape when tag 0x980), what
//! EngineHook booked for its `+0x20` (book key, generation, purpose, mapped
//! pointer) and the title frames that asked. `resource` and `backing` are hex
//! fields: the memory report looks them up in the book and prints the entry
//! with its plan, state and the title frames that created it.
//!
//! Cold: it runs once, on the way to the stop. It reads only engine memory
//! the lock itself was allowed to read.

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_core::resources::purpose_name;
use enginehook_seam::stack::{describe, title_callers, title_chain_here};

use super::SEAM_LOCK;
use super::record::{Record, TAG_TEXTURE, lock_off, off};
use crate::device::DeviceOwner;

/// Title frames the stop lists (innermost first).
const FRAMES: usize = 8;

/// The lock byte's name (`lock.rs`, D3D11_MAP numbering).
pub const fn mode_name(byte: u8) -> &'static str {
    match byte {
        1 => "read",
        2 => "write",
        3 => "read-write",
        4 => "discard",
        5 => "no-overwrite",
        _ => "unknown",
    }
}

/// Stops with every fact of the refused lock.
///
/// # Safety
/// `lockrec` is null or readable for `lock_off::LEN` bytes, and its `+0x30`
/// is null or a readable engine record (through `+0x28`; a tag-0x980 record
/// through the texture record's read length), as the lock seam requires.
#[cold]
#[inline(never)]
pub unsafe fn stop_lock(owner: Option<&DeviceOwner>, refusal: Refusal, lockrec: *const u8) -> ! {
    let [call, above] = title_callers();
    let frame = |pc: usize| if pc == 0 { "-".to_owned() } else { describe(pc) };
    let (call, above) = (frame(call), frame(above));
    let chain = title_chain_here(FRAMES);
    if lockrec.is_null() {
        stop_with(
            SEAM_LOCK,
            refusal,
            &[
                ("lockrec", hex(0u64)),
                ("returns_to", Value::Show(&call)),
                ("caller", Value::Show(&above)),
                ("title_frames", Value::Show(&chain)),
            ],
        )
    }
    // SAFETY: by this function's contract.
    let (rec, word, mode) = unsafe {
        (
            lockrec.add(lock_off::RECORD).cast::<usize>().read_unaligned() as *const u8,
            lockrec.add(lock_off::OFFSET).cast::<u32>().read_unaligned(),
            lockrec.add(lock_off::MODE).read(),
        )
    };
    // SAFETY: as above (the record is readable through `+0x28`).
    let fields = (!rec.is_null()).then(|| unsafe {
        (
            Record::read(rec),
            rec.add(off::RECORD_OFFSET).cast::<u32>().read_unaligned(),
            rec.add(off::BACKING).cast::<u64>().read_unaligned(),
            rec.add(off::RESOURCE).cast::<u64>().read_unaligned(),
        )
    });
    let (record, record_offset, backing, resource) = match fields {
        Some((r, o, b, res)) => (Some(r), o, b, res),
        None => (None, 0, 0, 0),
    };
    let field = |f: fn(&Record) -> u64| hex(record.as_ref().map_or(0, f));
    let booked = owner.and_then(|o| o.keys().entry(resource as usize));
    let book = match booked {
        Some(e) => format!(
            "#{}.{} purpose={} mapped={:#x}",
            e.key.index,
            e.key.generation,
            e.purpose.map_or("texture", purpose_name),
            e.mapped
        ),
        None => "-".to_owned(),
    };
    // A readback buffer the title copies into: its latest copy and the
    // direct queue's completed value (`buffer-readback-copy-*`).
    let copy = match enginehook_d3d12::resource::readback_copy::state(resource as usize) {
        enginehook_d3d12::resource::readback_copy::CopyState::Unregistered => "-".to_owned(),
        state => {
            use enginehook_core::resources::Backend as _;
            let completed = owner.map_or([0; enginehook_core::resources::QUEUE_CLOCKS], |o| o.backend().queue_completed().0);
            format!("{state:?} completed={completed:?}")
        }
    };
    // The texture arm's shape (tag 0x980), read through the texture record.
    let texture = match record {
        Some(r) if r.tag() == TAG_TEXTURE => {
            // SAFETY: a tag-0x980 record is readable through the texture
            // record's read length (the texture lock reads the same).
            let t = unsafe { crate::texture::record::Record::read(rec) };
            format!(
                "kind={} format={} {}x{}x{} mips={} bind={:#x} class={}",
                t.kind,
                t.format,
                t.width,
                t.height,
                t.depth_or_array,
                t.mips,
                t.bind,
                t.alloc_class()
            )
        }
        _ => "-".to_owned(),
    };
    stop_with(
        SEAM_LOCK,
        refusal,
        &[
            ("lockrec", hex(lockrec as u64)),
            ("rec", hex(rec as u64)),
            ("mode", Value::Name(mode_name(mode))),
            ("mode_byte", hex(mode)),
            ("sub_or_offset", hex(word)),
            ("tag", field(|r| u64::from(r.tag()))),
            ("flags", field(|r| u64::from(r.flags))),
            ("bind", field(|r| u64::from(r.bind))),
            ("elem", field(|r| u64::from(r.elem_size))),
            ("count", field(|r| u64::from(r.count_word))),
            ("lock_size", field(|r| u64::from(r.lock_size()))),
            ("record_offset", hex(record_offset)),
            ("backing", hex(backing)),
            ("resource", hex(resource)),
            ("book", Value::Show(&book)),
            ("texture", Value::Show(&texture)),
            ("readback_copy", Value::Show(&copy)),
            ("returns_to", Value::Show(&call)),
            ("caller", Value::Show(&above)),
            ("title_frames", Value::Show(&chain)),
        ],
    )
}
