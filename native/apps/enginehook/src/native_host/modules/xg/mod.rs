//! Native `xg_xs.dll`: the two console texture-library exports the title imports
//! (`XGCreateTextureComputer`, `XGSuggestSwizzleMode`).
//!
//! The library is pure layout math, so the host answers it from
//! `enginehook-contract`'s console layout: the computer is a thin COM-shaped
//! object whose whole answer ([`Computed`]) is built once at create; its
//! methods only copy that answer out or run the contract's one-time tile
//! walk. The slots the title calls are AddRef/Release (0/1),
//! `GetResourceLayout` (2), `GetTexelElementOffsetBytes` (6) and
//! `GetResourceTiling` (10); slots
//! 3 and 4 are not called and answer the layout's size and alignment. `CopyFromSubresource` (9) copies the
//! rows of a linear layout out once per readback item (`copy_from`).
//! `CopyIntoSubresource` (8) is a named refusal (a tile/detile round trip; its
//! callers are answered above it). Every other slot, and every description
//! outside the measured families, is a named refusal (`STRICT STOP`); each
//! stop names the title frames that called the library.

mod copy_from;
mod layout;
mod tiling;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_copy_from;

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use enginehook_contract::refusal::{Field, Refusal, Value, hex, stop_with};

use layout::{Computed, XgPackedMipDesc, XgResourceDesc, XgResourceLayout, XgSubresourceTiling};

/// The seam name every refusal of this module stops with.
const SEAM: &str = "xg-texture-computer";

/// The one DLL this module serves.
pub const DLL: &str = "xg_xs.dll";

const S_OK: i32 = 0;
const E_FAIL: i32 = 0x8000_4005_u32 as i32;

/// Whether `dll` names the library this module serves.
pub fn serves(dll: &str) -> bool {
    dll.eq_ignore_ascii_case(DLL)
}

/// The host address of export `name`, when `dll` is the served library.
pub fn export(dll: &str, name: &str) -> Option<usize> {
    if !serves(dll) {
        return None;
    }
    match name {
        "XGCreateTextureComputer" => Some(xg_create_texture_computer as *const () as usize),
        "XGSuggestSwizzleMode" => Some(xg_suggest_swizzle_mode as *const () as usize),
        _ => None,
    }
}

/// `XGTextureAddressComputer`: the vtable pointer first, as the title reads it.
#[repr(C)]
struct Computer {
    vtable: &'static Vtable,
    refs: AtomicU32,
    computed: Computed,
}

/// The fourteen slots of `XGTextureAddressComputer`, in order.
#[repr(C)]
struct Vtable {
    add_ref: unsafe extern "system" fn(*mut Computer) -> u32,
    release: unsafe extern "system" fn(*mut Computer) -> u32,
    get_resource_layout: unsafe extern "system" fn(*mut Computer, *mut XgResourceLayout) -> i32,
    slot_3: unsafe extern "system" fn(*mut Computer) -> u64,
    slot_4: unsafe extern "system" fn(*mut Computer) -> u64,
    slot_5: unsafe extern "system" fn(*mut Computer) -> u64,
    get_texel_element_offset_bytes:
        unsafe extern "system" fn(*mut Computer, u32, u32, u64, u32, u32, u32, *mut u32) -> u64,
    slot_7: unsafe extern "system" fn(*mut Computer) -> i32,
    copy_into_subresource:
        unsafe extern "system" fn(*mut Computer, *mut u8, u32, u32, *const u8, u32, u32) -> i32,
    copy_from_subresource:
        unsafe extern "system" fn(*mut Computer, *mut u8, u32, u32, u32, *const u8, u32, u32) -> i32,
    get_resource_tiling: unsafe extern "system" fn(
        *mut Computer,
        *mut u32,
        *mut XgPackedMipDesc,
        *mut [u32; 3],
        *mut u32,
        u32,
        *mut XgSubresourceTiling,
    ) -> i32,
    slot_11: unsafe extern "system" fn(*mut Computer) -> i32,
    slot_12: unsafe extern "system" fn(*mut Computer) -> bool,
    slot_13: unsafe extern "system" fn(*mut Computer) -> i32,
}

static VTABLE: Vtable = Vtable {
    add_ref,
    release,
    get_resource_layout,
    slot_3,
    slot_4,
    slot_5: unported_u64::<5>,
    get_texel_element_offset_bytes,
    slot_7: unported_hr::<7>,
    copy_into_subresource,
    copy_from_subresource,
    get_resource_tiling,
    slot_11: unported_hr::<11>,
    slot_12: unported_bool::<12>,
    slot_13: unported_hr::<13>,
};

/// The descriptor fields every refusal that has a description logs, so the
/// stop is diagnosable from the line alone.
fn desc_fields(d: &XgResourceDesc) -> [Field<'static>; 10] {
    [
        ("dimension", d.dimension.into()),
        ("width", d.width.into()),
        ("height", d.height.into()),
        ("depth_or_array", u32::from(d.depth_or_array_size).into()),
        ("mips", u32::from(d.mip_levels).into()),
        ("format", d.format.into()),
        ("layout", hex(d.layout)),
        ("misc_flags", hex(d.misc_flags)),
        ("samples", d.sample_count.into()),
        ("alignment", hex(d.alignment)),
    ]
}

/// A refusal of a computer method or create, with its description's fields.
#[cold]
#[track_caller]
fn refuse_desc(why: Refusal, d: &XgResourceDesc) -> ! {
    stop_located(why, desc_fields(d).to_vec())
}

/// Stops with `fields` plus the title frames that called the library: the
/// slots are entered straight from title code, so the stop names its chain
/// from the unwinder (`title_chain`) and from a scan of the stack above this
/// frame (`title_returns`, for frames the unwinder cannot cross).
#[cold]
#[inline(never)]
#[track_caller]
fn stop_located(why: Refusal, fields: Vec<Field<'_>>) -> ! {
    let marker = 0usize;
    let slot = std::hint::black_box(std::ptr::addr_of!(marker)) as usize;
    let chain = enginehook_seam::stack::title_chain_here(8);
    let returns = enginehook_seam::stack::title_returns_above(slot, 8);
    let mut all = fields;
    let frames: [Field<'_>; 2] = [("title_chain", Value::Show(&chain)), ("title_returns", Value::Show(&returns))];
    all.extend(frames);
    stop_with(SEAM, why, &all)
}

/// `HRESULT XGCreateTextureComputer(const XG_RESOURCE_DESC*, XGTextureAddressComputer**)`.
unsafe extern "system" fn xg_create_texture_computer(
    desc: *const XgResourceDesc,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() || out.is_null() {
        stop_located(
            Refusal::new("xg-create-null-argument"),
            vec![("desc_null", desc.is_null().into()), ("out_null", out.is_null().into())],
        );
    }
    // SAFETY: the title passes its 0x38-byte descriptor record and an out slot.
    let desc = unsafe { desc.read_unaligned() };
    let computed = Computed::new(&desc).unwrap_or_else(|why| refuse_desc(why.refusal(), &desc));
    let computer = Box::new(Computer { vtable: &VTABLE, refs: AtomicU32::new(1), computed });
    // SAFETY: `out` is the title's writable slot.
    unsafe { out.write(Box::into_raw(computer).cast()) };
    S_OK
}

/// `HRESULT XGSuggestSwizzleMode(const XG_RESOURCE_DESC*, XG_SUGGEST_SWIZZLE_MODE_FLAGS, XG_TEXTURE_LAYOUT*)`.
unsafe extern "system" fn xg_suggest_swizzle_mode(
    desc: *const XgResourceDesc,
    flags: u32,
    out: *mut u32,
) -> i32 {
    if desc.is_null() || out.is_null() {
        stop_located(
            Refusal::new("xg-suggest-null-argument"),
            vec![("desc_null", desc.is_null().into()), ("out_null", out.is_null().into()), ("flags", hex(flags))],
        );
    }
    // SAFETY: as above; `out` is the descriptor's own layout word.
    let desc = unsafe { desc.read_unaligned() };
    let word = layout::suggest(&desc, flags).unwrap_or_else(|why| {
        let mut fields = desc_fields(&desc).to_vec();
        fields.push(("suggest_flags", hex(flags)));
        stop_located(why.refusal(), fields)
    });
    unsafe { out.write_unaligned(word) };
    S_OK
}

fn computer<'a>(this: *mut Computer) -> &'a Computer {
    // SAFETY: the title calls a slot only through a pointer this module
    // created and has not released to zero.
    unsafe { &*this }
}

unsafe extern "system" fn add_ref(this: *mut Computer) -> u32 {
    computer(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn release(this: *mut Computer) -> u32 {
    let left = computer(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference: the box was made by `into_raw` at create.
        drop(unsafe { Box::from_raw(this) });
    }
    left
}

unsafe extern "system" fn get_resource_layout(this: *mut Computer, out: *mut XgResourceLayout) -> i32 {
    if out.is_null() {
        refuse_desc(Refusal::new("xg-layout-null-argument"), &computer(this).computed.desc);
    }
    // SAFETY: the title's `XG_RESOURCE_LAYOUT` buffer (stack, 7 KB).
    unsafe { out.write_unaligned(computer(this).computed.xg) };
    S_OK
}

/// Not called by the title: answers the layout's size.
unsafe extern "system" fn slot_3(this: *mut Computer) -> u64 {
    computer(this).computed.layout.size
}

/// Not called by the title: answers the layout's alignment.
unsafe extern "system" fn slot_4(this: *mut Computer) -> u64 {
    computer(this).computed.layout.alignment
}

/// `CopyIntoSubresource(base, plane, subresource, linear, row pitch, slice pitch)`:
/// a named refusal. The title reaches it through the computer wrapper's slot 4
/// (`call [rsi+40h]`), to tile a picture it decoded on the CPU (the phone gallery's
/// saved photos, the pictures of an address) before the create. Its four calls are
/// answered at the create with the linear picture
/// (`enginehook_adapter::texture::linear_image`), so this names a caller nobody has
/// seen.
unsafe extern "system" fn copy_into_subresource(
    this: *mut Computer,
    _base: *mut u8,
    plane: u32,
    subresource: u32,
    _linear: *const u8,
    row_pitch: u32,
    slice_pitch: u32,
) -> i32 {
    let mut fields = desc_fields(&computer(this).computed.desc).to_vec();
    fields.extend([("plane", plane.into()), ("subresource", subresource.into())]);
    fields.extend([("row_pitch", row_pitch.into()), ("slice_pitch", slice_pitch.into())]);
    stop_located(Refusal::new(COPY_INTO_SUBRESOURCE_UNPORTED), fields)
}

/// `GetTexelElementOffsetBytes(plane, mip, x, y, z or slice, sample, bit offset)`: the byte offset of
/// element `(x, y, z)` of `mip` in the layout the computer describes (contract `Layout::offset`). The
/// title calls it from its CPU texel fetch (through the wrapper slot) with plane 0, sample 0 and no
/// bit offset, coordinates already clamped inside the mip. Any other plane, sample, a bit-offset
/// request (sub-byte formats only) or a coordinate the layout cannot address is a named refusal.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn get_texel_element_offset_bytes(
    this: *mut Computer,
    plane: u32,
    mip: u32,
    x: u64,
    y: u32,
    z: u32,
    sample: u32,
    bit_offset: *mut u32,
) -> u64 {
    let c = &computer(this).computed;
    let refuse = |why: &'static str| -> ! {
        let mut fields = desc_fields(&c.desc).to_vec();
        fields.extend([("plane", plane.into()), ("mip", mip.into()), ("x", x.into())]);
        fields.extend([("y", y.into()), ("z", z.into()), ("sample", sample.into())]);
        fields.extend([("bit_offset_null", bit_offset.is_null().into()), ("swizzle", hex(c.layout.desc.swizzle.0))]);
        stop_located(Refusal::new(why), fields)
    };
    if plane != 0 || sample != 0 || !bit_offset.is_null() {
        refuse("xg-texel-offset-shape");
    }
    let Ok(x) = u32::try_from(x) else { refuse("xg-texel-offset-coordinate") };
    match c.layout.offset(mip, x, y, z) {
        Ok(offset) => offset,
        Err(enginehook_contract::texture::Error::Invalid) => refuse("xg-texel-offset-coordinate"),
        Err(_) => refuse("xg-texel-offset-unaddressable"),
    }
}

/// `CopyFromSubresource(linear, plane, subresource, sample, source, row
/// pitch, slice pitch)`: the rows of subresource 0 of a linear layout copied
/// out once (`copy_from`). The
/// slice pitch is unused for the one 2D subresource the slot answers.
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn copy_from_subresource(
    this: *mut Computer,
    linear: *mut u8,
    plane: u32,
    subresource: u32,
    sample: u32,
    source: *const u8,
    row_pitch: u32,
    slice_pitch: u32,
) -> i32 {
    let c = &computer(this).computed;
    let refuse = |why: &'static str| -> ! {
        let mut fields = desc_fields(&c.desc).to_vec();
        fields.extend([("plane", plane.into()), ("subresource", subresource.into()), ("sample", sample.into())]);
        fields.extend([("linear", hex(linear as u64)), ("source", hex(source as u64))]);
        fields.extend([("row_pitch", row_pitch.into()), ("slice_pitch", slice_pitch.into())]);
        fields.push(("swizzle", hex(c.layout.desc.swizzle.0)));
        stop_located(Refusal::new(why), fields)
    };
    if linear.is_null() || source.is_null() {
        refuse(copy_from::NULL_ARGUMENT);
    }
    let rows = copy_from::rows(&c.layout, plane, subresource, sample, row_pitch, slice_pitch).unwrap_or_else(|why| refuse(why));
    // SAFETY: the title's source holds the subresource's rows (natively the
    // texture's linear readback copy, `texture::cpu_source`) and its
    // destination the rows at `row_pitch` (the wrapper sized it from the
    // same layout); distinct allocations.
    unsafe { copy_from::copy(&rows, source, linear, row_pitch as usize, slice_pitch as usize) };
    S_OK
}

/// The refusal of slot 8.
const COPY_INTO_SUBRESOURCE_UNPORTED: &str = "xg-copy-into-subresource-unported";

/// `GetResourceTiling(&total, &packed, &shape, &count, first, tilings)`.
unsafe extern "system" fn get_resource_tiling(
    this: *mut Computer,
    total: *mut u32,
    packed: *mut XgPackedMipDesc,
    shape: *mut [u32; 3],
    count: *mut u32,
    first: u32,
    tilings: *mut XgSubresourceTiling,
) -> i32 {
    let c = &computer(this).computed;
    let requested = if count.is_null() { 0 } else { unsafe { count.read_unaligned() } };
    let head = match c.tiling(first, requested) {
        Ok(Some(head)) => head,
        Ok(None) => return E_FAIL,
        Err(why) => {
            let mut fields = desc_fields(&c.desc).to_vec();
            fields.extend([("first", first.into()), ("requested", requested.into())]);
            fields.push(("swizzle", hex(c.layout.desc.swizzle.0)));
            stop_located(Refusal::new(why.name()), fields)
        }
    };
    // SAFETY: every out pointer is optional (`_Out_opt_`); `tilings` holds
    // `*count` entries.
    unsafe {
        if !total.is_null() {
            total.write_unaligned(head.total_tiles);
        }
        if !packed.is_null() {
            packed.write_unaligned(head.packed);
        }
        if !shape.is_null() {
            shape.write_unaligned(head.shape);
        }
        if !count.is_null() {
            count.write_unaligned(head.count);
        }
        if head.count != 0 && tilings.is_null() {
            let mut fields = desc_fields(&c.desc).to_vec();
            fields.extend([("first", first.into()), ("requested", requested.into()), ("count", head.count.into())]);
            stop_located(Refusal::new("xg-tiling-null-argument"), fields);
        }
        for (position, tiling) in c.subresource_tilings(first, requested) {
            tilings.add(position as usize).write_unaligned(tiling);
        }
    }
    S_OK
}

/// The slot numbers the title never calls (census in the contract): each stops
/// with its own name.
const fn unported(slot: u32) -> &'static str {
    match slot {
        5 => "xg-slot-5",
        7 => "xg-slot-7",
        11 => "xg-slot-11",
        12 => "xg-slot-12",
        _ => "xg-slot-13",
    }
}

unsafe extern "system" fn unported_u64<const SLOT: u32>(this: *mut Computer) -> u64 {
    refuse_desc(Refusal::new(unported(SLOT)), &computer(this).computed.desc)
}

unsafe extern "system" fn unported_hr<const SLOT: u32>(this: *mut Computer) -> i32 {
    refuse_desc(Refusal::new(unported(SLOT)), &computer(this).computed.desc)
}

unsafe extern "system" fn unported_bool<const SLOT: u32>(this: *mut Computer) -> bool {
    refuse_desc(Refusal::new(unported(SLOT)), &computer(this).computed.desc)
}
