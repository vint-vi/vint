//! A texture slot's construct (seam `content/texture-stream`).
//!
//! [`slot_view`] redirects the construct's call. It checks the slot's plan against the stream layout
//! (the create decode of the record the construct just filled: tag 19, bind SRV, alloc class 0,
//! `descriptor_init(rec, desc, 1, 8, 0, 2)`) and books **nothing**: a slot holds no texture before its
//! first residency (`residency`). It publishes `+0x18 = 0`, `+0x20 = 0` and runs the engine's own
//! update, whose view is then the null descriptor.


use enginehook_contract::plan::{Decode, Dimension, InitialLayout};
use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_telemetry::count;

use super::engine::{SLOT_MISMATCH, SLOT_REQUEST, facts};
use super::sites::SEAM_STREAM;
use super::stream::{self, LayoutRecord, RECORD_BYTES};
use crate::texture::record::{Record, off};

/// The slot construct's view request: `+0x00..+0x10` the constant
/// `{2 (default mapping), 0, 15, 0}`, `+0x10 = 0xFFF`, `+0x14..+0x1C = 0`. Its
/// 2D arm builds `TEXTURE2D {MostDetailedMip = +0x04, MipLevels = +0x08}`.
pub(super) const REQUEST_BYTES: usize = 0x1C;
pub(super) const REQUEST_FIRST_MIP: usize = 0x04;
pub(super) const REQUEST_MIP_LEVELS: usize = 0x08;
/// The console's "every mip" count (`D3D12_REQ_MIP_LEVELS`): a desktop
/// runtime rejects it on a shorter chain and removes the device.
pub(super) const CONSOLE_EVERY_MIP: u32 = 15;

/// The request the engine's update gets: the construct's own, with the
/// console's "every mip" count as the slot texture's booked chain.
#[repr(C, align(16))]
pub(super) struct Request(pub(super) [u8; 0x20]);

impl Request {
    pub(super) fn word(&self, at: usize) -> u32 {
        u32::from_le_bytes([self.0[at], self.0[at + 1], self.0[at + 2], self.0[at + 3]])
    }
}

/// The construct's request with `MipLevels` set to the slot texture's `mips`.
///
/// # Safety
/// `request` is readable for [`REQUEST_BYTES`].
pub(super) unsafe fn slot_request(request: usize, mips: u16) -> Result<Request, Refusal> {
    let mut out = Request([0; 0x20]);
    // SAFETY: by this function's contract.
    unsafe { std::ptr::copy_nonoverlapping(request as *const u8, out.0.as_mut_ptr(), REQUEST_BYTES) };
    if out.word(REQUEST_FIRST_MIP) != 0 || out.word(REQUEST_MIP_LEVELS) != CONSOLE_EVERY_MIP || mips == 0 {
        return Err(SLOT_REQUEST);
    }
    out.0[REQUEST_MIP_LEVELS..REQUEST_MIP_LEVELS + 4].copy_from_slice(&u32::from(mips).to_le_bytes());
    Ok(out)
}

/// Redirect of the slot construct's call.
pub extern "system" fn slot_view(view: usize, rec: *mut u8, desc: usize) -> u8 {
    count!(super::STREAM_SLOTS);
    // SAFETY: the construct's record, filled by `descriptor_init` and
    // writable through `+0x46`.
    let mips = unsafe { check_slot(rec) }.unwrap_or_else(|refusal| refuse_slot(rec, refusal));
    // SAFETY: `desc` is the construct's request on its stack, 0x1C bytes.
    let request = unsafe { slot_request(desc, mips) }.unwrap_or_else(|refusal| refuse_slot(rec, refusal));
    let update = facts().texture_update;
    // SAFETY: the engine function decoded from the verified call, same ABI.
    let update = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, *mut u8, usize) -> u8>(update) };
    update(view, rec, request.0.as_ptr() as usize)
}

/// Redirect of the slot addref's `call construct(key, desc)` (its only call):
/// the engine's own construct, then the ask for the texture the slot's first
/// residency will want ([`super::ahead`]). `desc` is `+0x08` of the page
/// record's layout record. A shape the block does not port asks for nothing:
/// the block stops on it by name.
pub extern "system" fn slot_construct(key: usize, desc: usize) -> usize {
    // SAFETY: the engine function decoded from the verified call, same ABI.
    let construct = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize) -> usize>(facts().slot_construct) };
    let rec = construct(key, desc);
    if rec != 0 {
        // SAFETY: `desc` lies inside a layout record of the engine's table.
        let raw = unsafe { &*((desc - DESC_AT) as *const [u8; RECORD_BYTES]) };
        let record = LayoutRecord::from_bytes(raw);
        // SAFETY: `rec` is the record the construct just made.
        let whole = unsafe { super::residency::full_plan(rec as *const u8, &record) };
        if let Ok((plan, bytes)) = whole.and_then(|whole| super::ahead::first_texture(&record, &whole)) {
            super::ahead::ask(plan, bytes);
        }
    }
    rec
}

/// The descriptor's offset in the layout record ([`LayoutRecord::desc`]).
pub(super) const DESC_AT: usize = 0x08;

/// The slot stop with the record the construct filled, the stream
/// descriptor's shape and the title frames above the call: the shape is
/// named in the log alone. Cold: read again only on the failure path.
#[cold]
#[inline(never)]
pub(super) fn refuse_slot(rec: *mut u8, refusal: Refusal) -> ! {
    use enginehook_seam::stack::{describe, title_callers};
    count!(super::STREAM_REFUSED);
    let [call, above] = title_callers();
    let show = |pc: usize| if pc == 0 { "-".to_owned() } else { describe(pc) };
    let (call, above) = (show(call), show(above));
    // SAFETY: `slot_view`'s record, readable through `+0x4B` in the call.
    let r = unsafe { Record::read(rec) };
    let mut desc = [0u8; 14];
    // SAFETY: as above; `+0x38..+0x46` is the layout record's descriptor.
    unsafe { std::ptr::copy_nonoverlapping(rec.add(off::WIDTH), desc.as_mut_ptr(), 14) };
    let layout = slot_diagnosis(&r, &desc);
    stop_with(
        SEAM_STREAM,
        refusal,
        &[
            ("rec", Value::Hex(rec as u64)),
            ("format", Value::U(u64::from(r.format))),
            ("view_format", Value::U(u64::from(r.view_format))),
            ("kind", Value::U(u64::from(r.kind))),
            ("width", Value::U(u64::from(r.width))),
            ("height", Value::U(u64::from(r.height))),
            ("depth_or_array", Value::U(u64::from(r.depth_or_array))),
            ("mips", Value::U(u64::from(r.mips))),
            ("msaa", Value::U(u64::from(r.msaa))),
            ("selector", Value::Hex(u64::from(r.selector))),
            ("bind", Value::Hex(u64::from(r.bind))),
            ("flags", Value::Hex(u64::from(r.flags))),
            ("layout", Value::Show(&layout)),
            ("returns_to", Value::Show(&call)),
            ("caller", Value::Show(&above)),
        ],
    )
}

/// Checks the slot's plan against the stream layout and publishes no
/// texture (`+0x18 = 0`, `+0x20 = 0`: the first residency books it); answers
/// the chain's mip count, the construct's view request then names (a null
/// descriptor's mip range is the record's whole chain).
///
/// # Safety
/// `rec` is readable through `+0x4B` and writable through `+0x28`.
pub(crate) unsafe fn check_slot(rec: *mut u8) -> Result<u16, Refusal> {
    // SAFETY: by this function's contract.
    let record = unsafe { Record::read(rec) };
    let mut desc = [0u8; 14];
    // SAFETY: as above; `+0x38..+0x46` is the layout record's descriptor.
    unsafe { std::ptr::copy_nonoverlapping(rec.add(off::WIDTH), desc.as_mut_ptr(), 14) };
    let plan = slot_plan(&record, &desc)?;
    // SAFETY: by this function's contract.
    unsafe {
        rec.add(off::BACKING).cast::<u64>().write_unaligned(0);
        rec.add(off::RESOURCE).cast::<u64>().write_unaligned(0);
    }
    Ok(plan.shape.mips)
}

/// The slot texture's plan: the shell the construct builds, landing as the
/// stream's console layout.
///
/// The construct is not the create seam (no backing, no device object, no
/// arm): `descriptor_init(rec, desc, 1, 8, 0, 2)` fixes tag 19, bind SRV and
/// alloc class 0, so the plan is the record's shape and format, GPU-only,
/// SRV-only, no content at create. The XG branch's descriptor byte 12 bit 4
/// (arm C's bit there) is the layout builder's XG branch, not a placement.
///
/// The construct declares no view format. The byte there is unwritten memory,
/// not an engine fact (live: `texture-view-cast-unported` from this call): the
/// plan has no view cast.
pub fn slot_plan(record: &Record, desc: &[u8; 14]) -> Result<enginehook_contract::plan::TexturePlan, Refusal> {
    let (plan, host, rounded) = slot_layouts(record, desc)?;
    if layout_diff(&plan, &host, &rounded).is_some() {
        return Err(SLOT_MISMATCH);
    }
    Ok(plan)
}

pub(super) type ConsoleLayout = enginehook_contract::texture::Layout;

/// The slot's plan, its host console layout and the stream's layout under
/// the rounded extent.
pub(super) fn slot_layouts(record: &Record, desc: &[u8; 14]) -> Result<(enginehook_contract::plan::TexturePlan, ConsoleLayout, ConsoleLayout), Refusal> {
    let (shape, layout) = stream::desc_shape(desc)?;
    let plan = shell_plan(record, shape.swizzle)?;
    let host = enginehook_d3d12::texture::console_layout(&plan).map_err(|_| SLOT_MISMATCH)?;
    // The create decode rounds a block format's top mip up to its block edge
    // (`decode::shape`); the stream desc carries the raw extent. Both name
    // the same bytes when every other layout field (mips, offsets, tail,
    // pattern, size) is equal: compare the stream's layout under the rounded
    // extent.
    let rounded = stream_layout_rounded(layout, shape.block.max(1));
    Ok((plan, host, rounded))
}

/// The construct's shell (see [`slot_plan`]). DirectStorage writes only
/// subresources in `COMMON`; the slot
/// texture is only sampled, and `COMMON` allows shader-resource access on
/// the direct and compute queues.
pub(super) fn shell_plan(record: &Record, swizzle: enginehook_contract::texture::Swizzle) -> Result<enginehook_contract::plan::TexturePlan, Refusal> {
    use crate::texture::decode::{bind, shape};
    if record.tag() != crate::texture::record::TAG_TEXTURE {
        return Err(crate::texture::RECORD_TAG);
    }
    if record.alloc_class() != 0 || record.bind != bind::SRV {
        return Err(SLOT_MISMATCH);
    }
    let format = enginehook_contract::texture::host_format(u32::from(record.format)).ok_or(SLOT_MISMATCH)?;
    Ok(enginehook_contract::plan::TexturePlan {
        shape: shape(record)?,
        format,
        flags: enginehook_contract::plan::TextureFlags::default(),
        purpose: enginehook_contract::plan::Purpose::GpuOnly,
        decode: Decode::Detile { swizzle },
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    })
}

/// The first field where the slot plan and the stream layout disagree:
/// `(field, plan/host value, stream value)`.
pub(super) fn layout_diff(plan: &enginehook_contract::plan::TexturePlan, host: &ConsoleLayout, stream: &ConsoleLayout) -> Option<(&'static str, u64, u64)> {
    let fields = [
        ("dimension", plan.shape.dimension as u64, host_dimension(stream.desc.dimension) as u64),
        ("width", u64::from(plan.shape.width), u64::from(stream.desc.width)),
        ("height", u64::from(plan.shape.height), u64::from(stream.desc.height)),
        ("depth_or_array", u64::from(plan.shape.depth_or_array), u64::from(stream.desc.depth)),
        ("mips", u64::from(plan.shape.mips), u64::from(stream.desc.mips)),
        ("swizzle", u64::from(host.desc.swizzle.0), u64::from(stream.desc.swizzle.0)),
        ("element_bytes", u64::from(host.desc.element_bytes), u64::from(stream.desc.element_bytes)),
        ("size", host.size, stream.size),
        ("slice_size", host.slice_size, stream.slice_size),
        ("alignment", host.alignment, stream.alignment),
        ("first_tail_mip", u64::from(host.first_tail_mip), u64::from(stream.first_tail_mip)),
    ];
    if let Some(&bad) = fields.iter().find(|(_, a, b)| a != b) {
        return Some(bad);
    }
    if let Some(m) = (0..host.mips.len().min(stream.mips.len())).find(|&m| host.mips[m] != stream.mips[m]) {
        return Some(("mip_offset", host.mips[m].offset, stream.mips[m].offset));
    }
    (host != stream).then_some(("layout", 0, 0))
}

/// The plan dimension a stream layout's console dimension books as.
pub(super) fn host_dimension(dimension: enginehook_contract::texture::Dimension) -> Dimension {
    match dimension {
        enginehook_contract::texture::Dimension::Tex1d => Dimension::Texture1D,
        enginehook_contract::texture::Dimension::Tex2d => Dimension::Texture2D,
        enginehook_contract::texture::Dimension::Tex3d => Dimension::Texture3D,
    }
}

/// The slot stop's layout fields: the descriptor's branch and mode bytes,
/// and the first field the slot plan and the stream layout disagree on.
/// Cold: the failure path only.
#[cold]
pub(super) fn slot_diagnosis(record: &Record, desc: &[u8; 14]) -> String {
    let head = format!(
        "selector={} branch_flags={:#x} xg={} layout_word={}",
        desc[8],
        desc[12],
        stream::xg_branch(desc),
        stream::desc_swizzle(desc).map_or_else(|r| r.name().to_owned(), |s| format!("{:#x}", 0x100 | s.0)),
    );
    match slot_layouts(record, desc) {
        Err(refusal) => format!("{head} decode={}", refusal.name()),
        Ok((plan, host, rounded)) => match layout_diff(&plan, &host, &rounded) {
            Some((field, slot, stream)) => format!("{head} differs={field} slot={slot:#x} stream={stream:#x}"),
            None => format!("{head} layouts=equal size={:#x} slice={:#x} tail_mip={}", host.size, host.slice_size, host.first_tail_mip),
        },
    }
}

/// The stream's console layout with its top-mip extent rounded to `edge`.
pub(super) fn stream_layout_rounded(mut layout: enginehook_contract::texture::Layout, edge: u32) -> enginehook_contract::texture::Layout {
    layout.desc.width = layout.desc.width.next_multiple_of(edge);
    layout.desc.height = layout.desc.height.next_multiple_of(edge);
    layout
}
