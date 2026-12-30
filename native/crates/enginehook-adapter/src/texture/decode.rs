//! The create decode: engine record + request -> [`Decoded`], once.
//!
//! Arms D and F differ only in where the engine would have put the backing
//! (its window or its own allocation); natively both are one placed DEFAULT
//! texture whose content comes from the same request fields, so the decode
//! does not read the state slot that separates them.
//!
//! No default arm: a shape not in the contract's Object table is a named
//! refusal.

use enginehook_contract::plan::{
    Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape, UavCompanion,
};
use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::{
    self as console, Builder, Desc, Layout, Suggest, Swizzle, builder_layout, format, host_format,
    layout_swizzle,
};
use enginehook_d3d12::target_format;
use enginehook_telemetry::count;

use super::record::{Record, Request, TAG_TEXTURE, WindowRole};
use super::{
    ALIAS_UNPORTED, BACKING_SHAPE, ALLOC_CLASS_UNKNOWN, CPU_WRITE_UNPORTED, CPU_WRITE_ENGINE_MEMORY, DEPTH_STENCIL_CONTENT,
    DETILE_SOURCE_SIZE, DETILE_UNADDRESSABLE, DETILE_XOR_CONTENT, PLACED_WITHOUT_WINDOW,
    READBACK_UNPORTED, READBACK_WITH_CONTENT, RECORD_TAG, SHAPE, SOURCE_BLOCK_UNPORTED, SOURCE_MSAA,
    SOURCE_SIZE, SWIZZLE_UNKNOWN, TARGET_WITH_CONTENT, UNKNOWN_FORMAT, VIEW_CAST_INCOMPATIBLE,
    DEPTH_UAV_UNPORTED, PLANE_SHAPE, CPU_WRITTEN_SHAPE, STAND_IN_SHAPE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    /// A: the request aliases an existing address.
    Alias,
    /// B: CPU-access texture backed by a buffer (class 1 upload, 2 readback).
    CpuAccess,
    /// C: placed at the engine's window.
    PlacedAtWindow,
    /// E: display target.
    Display,
    /// D or F: an ordinary placed texture.
    Placed,
}

/// `+0x0E` bind bits.
pub mod bind {
    pub const SRV: u16 = 0x08;
    pub const RT: u16 = 0x20;
    pub const DS: u16 = 0x40;
    pub const UAV: u16 = 0x80;
}

/// The layout the engine starts a texture's subresource table in. Bit order is
/// the engine's: `4`, `2`, `1`, `0x10` (states 7..11, 6: `COMMON`), then UAV
/// `0x80` (5), SRV `0x08` (1), RT `0x20` (14), DS `0x40` (15), else state 0
/// (`COMMON`).
pub fn initial_layout(bind: u16) -> InitialLayout {
    let b = bind as u8;
    if b & (0x04 | 0x02 | 0x01 | 0x10) != 0 {
        InitialLayout::Common
    } else if b & bind::UAV as u8 != 0 {
        InitialLayout::UnorderedAccess
    } else if b & bind::SRV as u8 != 0 {
        InitialLayout::ShaderResource
    } else if b & bind::RT as u8 != 0 {
        InitialLayout::RenderTarget
    } else if b & bind::DS as u8 != 0 {
        InitialLayout::DepthStencilWrite
    } else {
        InitialLayout::Common
    }
}

/// The engine's sample table (samples `1 << t[idx-1]`).
pub const SAMPLE_LOG2: [u8; 17] = [1, 2, 3, 4, 0, 0, 1, 1, 2, 0, 1, 2, 3, 1, 2, 3, 4];

/// The arm the engine takes, in its order.
pub fn decide_arm(record: &Record, request: Option<&Request>) -> Arm {
    if request.is_some_and(|r| r.alias != 0) {
        return Arm::Alias;
    }
    let cpu_bind = record.bind == 0x100 || record.bind & 0x200 != 0;
    if cpu_bind && matches!(record.alloc_class(), 1 | 2) {
        return Arm::CpuAccess;
    }
    if record.placed_at_window() {
        return Arm::PlacedAtWindow;
    }
    // Arm D (no state slot, bind & 8, request, class 0) is tested before E by
    // the engine; natively D and F decode the same, and E never carries a
    // request with content (refused below), so only the display bit decides.
    if record.display() {
        return Arm::Display;
    }
    Arm::Placed
}

/// The purpose of the engine's alloc class (contract Object table): class 0 is
/// GPU memory; class 1 is CPU-written (arm B class 1 and the holder textures,
/// bind 8 class 1); class 2 is readback only on arm B (the engine's READBACK
/// heap select). Class 2 outside arm B has no proven meaning and stays
/// refused.
///
/// A placed (arm F) render/depth/UAV target of class 1 is GPU-produced: the UI
/// texture class asks bind `0x108` and class 1 for every texture and its Map
/// refuses a target without map use (`(use & 0x4F0) == 0x400`), so nothing of
/// the engine's CPU-writes it. It is a DEFAULT target; a lock that still
/// reaches it stops as `lock-on-gpu-only`.
pub const fn purpose(class: u16, arm: Arm, target: bool) -> Result<Purpose, Refusal> {
    match (class, arm) {
        (0, _) => Ok(Purpose::GpuOnly),
        (1, Arm::Placed) if target => Ok(Purpose::GpuOnly),
        // The lock's pointer lives from lock to unlock (`persistent_map:
        // false`); a Bink plane's (`WindowRole::PlaneMemory`) for its whole
        // life, set in `plane_memory`.
        (1, _) => Ok(Purpose::Upload { persistent_map: false }),
        (2, Arm::CpuAccess) => Ok(Purpose::Readback),
        // No heap meaning. A placed class-2 texture is GPU memory (seen: the 1x1
        // R32G32B32A32_FLOAT RT pair with a 16-byte initial texel, bind 0x128).
        (2, Arm::Placed) => Ok(Purpose::GpuOnly),
        // Class 3 is the engine's `3 * (memory == 0)`: the engine gives no backing of
        // its own; in the allocator bit 0 is only the 128-byte rounding. A placed
        // render/depth/UAV target of it is GPU-produced (bind 0xa8). The CPU address
        // its sibling then asks is a separate decision, stopped by name at its call
        // (`texture-cpu-address-unported`).
        (3, Arm::Placed) if target => Ok(Purpose::GpuOnly),
        (2, _) => Err(READBACK_UNPORTED),
        _ => Err(ALLOC_CLASS_UNKNOWN),
    }
}

/// The host castable format of a declared view format, 0 for none.
///
/// The pair goes through the one cast rule of the generated DXGI family table
/// (`enginehook_contract::texture::cast`): another member of the resource format's
/// family, or (relaxed format casting) an uncompressed colour format of the same element
/// size. The first pair seen at its engine caller and accepted by the device
/// (`CreatePlacedResource2` with the view format castable, an SRV of it with the debug
/// layer clean) is R32_UINT written as UAV, read as R9G9B9E5_SHAREDEXP. A pair the D3D12
/// rules do not admit (block, planar, depth outside its family, another size) is
/// `texture-view-cast-incompatible`.
pub fn view_cast(record: &Record) -> Result<u32, Refusal> {
    if record.view_format == 0 {
        return Ok(0);
    }
    let resource = host_format(u32::from(record.format)).ok_or(UNKNOWN_FORMAT)?;
    let view = host_format(u32::from(record.view_format)).ok_or(UNKNOWN_FORMAT)?;
    match enginehook_contract::texture::cast(resource, view) {
        // The resource's own format: views read it without a castable list.
        Ok(enginehook_contract::texture::Cast::Same) => Ok(0),
        Ok(_) => Ok(view),
        Err(_) => Err(VIEW_CAST_INCOMPATIBLE),
    }
}

/// The CPU-access shapes the lock answers: single-sample 1D/2D/array textures
/// of one plane. Every other CPU-access shape is refused by name: a
/// render/depth/UAV or display target, a window, MSAA, a volume (no writer or
/// reader traced), the two-plane depth formats, and a block format outside the
/// placed CPU-written arm, whose one writer (the UI texture class) strides
/// block rows by the lock's pitch.
///
/// Under a caller's CPU-written statement ([`cpu_written_purpose`]) the UAV
/// bind and the volume are the stated shape: the CPU fills the whole texture
/// through the lock, the GPU reads it (and may write it between fills).
fn cpu_access_shape(
    record: &Record,
    purpose: Purpose,
    arm: Arm,
    shape: &TextureShape,
    cpu_written: bool,
) -> Result<(), Refusal> {
    let refusal = match purpose {
        Purpose::Upload { .. } => CPU_WRITE_UNPORTED,
        Purpose::Readback => READBACK_UNPORTED,
        _ => return Ok(()),
    };
    let targets = if cpu_written { bind::RT | bind::DS } else { bind::RT | bind::DS | bind::UAV };
    let target = record.bind & targets != 0;
    if target
        || matches!(arm, Arm::Display | Arm::PlacedAtWindow)
        || shape.samples != 1
        || (shape.dimension == Dimension::Texture3D && !cpu_written)
        || matches!(record.format, 20 | 118)
        || (is_block(record.format) && !(arm == Arm::Placed && matches!(purpose, Purpose::Upload { .. })))
    {
        return Err(refusal);
    }
    Ok(())
}

/// Block-compressed families the builder rounds to 4 (70..84, 94..99;
/// 121..124 have no host row and are refused earlier).
pub const fn is_block(fmt: u8) -> bool {
    matches!(fmt, 70..=84 | 94..=99)
}

/// The engine's typeless twin for a depth format read as SRV (`bind & 8`:
/// 55 -> 53, 20 -> 19, 40 -> 39). The console D16S8 (118) is host D32S8
/// (`host_format`), so its typeless twin is 19 as well.
pub const fn srv_twin(fmt: u8) -> u8 {
    match fmt {
        55 => 53,
        20 | 118 => 19,
        40 => 39,
        other => other,
    }
}

/// The sample count of an MSAA index, or `None` outside the table.
pub fn samples(index: u8) -> Option<u32> {
    match index {
        0 => Some(1),
        i => SAMPLE_LOG2.get(usize::from(i) - 1).map(|&l| 1u32 << l),
    }
}

/// The host shape of the compact descriptor.
pub fn shape(record: &Record) -> Result<TextureShape, Refusal> {
    let dimension = match record.kind {
        0 => Dimension::Texture1D,
        1 | 2 => Dimension::Texture2D,
        3 => Dimension::Texture3D,
        _ => return Err(SHAPE),
    };
    let samples = samples(record.msaa).ok_or(SHAPE)?;
    let (mut width, mut height) = (u32::from(record.width), u32::from(record.height));
    if record.kind == 0 && height != 1 {
        return Err(SHAPE);
    }
    if width == 0 || height == 0 || record.depth_or_array == 0 {
        return Err(SHAPE);
    }
    if record.mips == 0 || record.mips > 16 {
        return Err(SHAPE);
    }
    if is_block(record.format) {
        width = width.next_multiple_of(4);
        height = height.next_multiple_of(4);
    }
    Ok(TextureShape {
        dimension,
        width,
        height,
        depth_or_array: record.depth_or_array,
        mips: u16::from(record.mips),
        samples,
    })
}

/// The content the create carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// A GPU-produced texture: no upload, never zero-filled.
    None,
    /// A linear source, slice-major and mip-minor, tightly packed: `len` bytes at
    /// the request's `+0x00`, uploaded once as `Decode::None`.
    Linear { src: u64, len: u64 },
    /// A console image already in memory at the request's window `+0x10`
    /// (resource-file textures): `len` bytes, exactly the console layout's whole
    /// size, decoded once at upload (`Decode::Detile`).
    Window { src: u64, len: u64 },
}

/// The complete answer of the decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub plan: TexturePlan,
    pub content: Content,
}

/// The tight engine size of a linear source: per mip `max(1, w >> m) * bytes` per row times `max(1, h >> m)`
/// rows, times `max(1, depth >> m)` contiguous slices for a volume; the chain repeats per array slice,
/// slice-major. A volume is one array slice, so the order matches the host subresources (mip-major, depth inside
/// each mip).
///
/// A block-compressed format (`block` 4) counts blocks: the engine rounds each mip edge up to 4 (`+3 & ~3` for
/// formats 70..84) and multiplies by its bits per texel, which is `ceil(w / 4) * ceil(h / 4)` blocks of `bytes`
/// each: the DDS payload layout and the host copy footprint rows.
pub fn linear_size(shape: &TextureShape, element_bytes: u32, block: u32) -> Option<u64> {
    let volume = shape.dimension == Dimension::Texture3D;
    let block = u64::from(block.max(1));
    let mut chain = 0u64;
    for mip in 0..u32::from(shape.mips) {
        let w = u64::from((shape.width >> mip).max(1)).div_ceil(block);
        let h = u64::from((shape.height >> mip).max(1)).div_ceil(block);
        let d = if volume { u64::from((u32::from(shape.depth_or_array) >> mip).max(1)) } else { 1 };
        let mip_size = w.checked_mul(h)?.checked_mul(d)?.checked_mul(u64::from(element_bytes))?;
        chain = chain.checked_add(mip_size)?;
    }
    let slices = if volume { 1 } else { u64::from(shape.depth_or_array) };
    chain.checked_mul(slices)
}

/// The console mode of a window's image, decided once from the engine's own
/// builder inputs: compact `+0x40` selector, compact `+0x3E` kind, bind
/// `+0x0E`, compact `+0x44`, and the builder's gate, which is set only on arm
/// C and clear on arms D and F. A gate-clear or selector-0xFF word resolves to
/// the driver's suggestion (`suggest_swizzle`).
pub fn window_swizzle(record: &Record, arm: Arm, shape: &TextureShape, block: u32, element_bytes: u32) -> Result<Swizzle, Refusal> {
    let word = builder_layout(&Builder {
        selector: record.selector,
        gate: arm == Arm::PlacedAtWindow,
        kind: record.kind,
        bind: record.bind,
        compact_flags: record.flags_c,
    });
    let suggest = Suggest {
        dimension: console_dimension(shape.dimension),
        width: shape.width,
        height: shape.height,
        block,
        element_bytes,
        samples: shape.samples,
        // Resource flags = `(bind >> 5) & 7`.
        flags: u32::from((record.bind >> 5) & 7),
    };
    let swizzle = layout_swizzle(word, &suggest).ok_or(SWIZZLE_UNKNOWN)?;
    if swizzle.xor() {
        return Err(DETILE_XOR_CONTENT);
    }
    Ok(swizzle)
}

const fn console_dimension(d: Dimension) -> console::Dimension {
    match d {
        Dimension::Texture1D => console::Dimension::Tex1d,
        Dimension::Texture2D => console::Dimension::Tex2d,
        Dimension::Texture3D => console::Dimension::Tex3d,
    }
}

/// A window's content: the mode and the console image size, from the
/// layout the mode names. The window must hold the whole image.
fn window_content(
    record: &Record,
    request: &Request,
    arm: Arm,
    shape: &TextureShape,
) -> Result<(Content, Swizzle), Refusal> {
    if matches!(record.format, 20 | 118) {
        return Err(DEPTH_STENCIL_CONTENT);
    }
    if shape.samples != 1 {
        return Err(SOURCE_MSAA);
    }
    let element = format(u32::from(record.format)).ok_or(UNKNOWN_FORMAT)?;
    let swizzle = window_swizzle(record, arm, shape, element.block, element.bytes)?;
    let layout = Layout::new(&Desc {
        dimension: console_dimension(shape.dimension),
        width: shape.width,
        height: shape.height,
        depth: u32::from(shape.depth_or_array),
        mips: u32::from(shape.mips),
        element_bytes: element.bytes,
        block: element.block,
        samples: 1,
        swizzle,
    })
    .map_err(|_| DETILE_UNADDRESSABLE)?;
    if !layout.addressable() {
        return Err(DETILE_UNADDRESSABLE);
    }
    if request.window_len < layout.size {
        return Err(DETILE_SOURCE_SIZE);
    }
    Ok((Content::Window { src: request.window, len: layout.size }, swizzle))
}

/// Whether the engine's block rows (`ceil(max(1, edge >> m) / 4)` of the
/// record's own edges) equal the host footprint's (the same of the shape's
/// edges, mip 0 rounded up to 4) at every mip.
fn block_rows_agree(record: &Record, shape: &TextureShape) -> bool {
    let blocks = |edge: u32, mip: u32| (edge >> mip).max(1).div_ceil(4);
    (0..u32::from(shape.mips)).all(|m| {
        blocks(u32::from(record.width), m) == blocks(shape.width, m)
            && blocks(u32::from(record.height), m) == blocks(shape.height, m)
    })
}

/// The content and the decode that lands it.
fn content(
    record: &Record,
    request: Option<&Request>,
    arm: Arm,
    shape: &TextureShape,
    flags: &TextureFlags,
) -> Result<(Content, Decode), Refusal> {
    let (src, window) = request.map_or((0, 0), |r| (r.src, r.window));
    if arm == Arm::PlacedAtWindow && window == 0 {
        return Err(PLACED_WITHOUT_WINDOW);
    }
    if src == 0 && window == 0 {
        return Ok((Content::None, Decode::None));
    }
    // A UAV or render target may come with initial content from a linear source:
    // copied once at create over the whole texture, which also initialises a
    // placed RT, then written by the GPU. Depth targets, display targets and a
    // target with a console window stay refused.
    let gpu_written = flags.render_target || flags.unordered_access;
    if flags.depth_stencil || arm == Arm::Display || (gpu_written && window != 0) {
        return Err(TARGET_WITH_CONTENT);
    }
    if let Some(request) = request.filter(|_| window != 0) {
        let (content, swizzle) = window_content(record, request, arm, shape)?;
        return Ok((content, Decode::Detile { swizzle }));
    }
    if matches!(record.format, 20 | 118) {
        return Err(DEPTH_STENCIL_CONTENT);
    }
    if shape.samples != 1 {
        return Err(SOURCE_MSAA);
    }
    // Block rows: the DDS loader (DXT FourCC and DX10 headers) hands
    // block-compressed images to the font atlas create as a linear source. The
    // host footprint of mip 0 is rounded up to 4 (`shape`); the engine's rows are
    // `ceil(w >> m, 4)`. Where the two block counts differ at some mip (an edge
    // off the 4-grid, e.g. 9 -> 12: mip 1 has 2 host blocks, 1 engine block) the
    // source is refused by name.
    if is_block(record.format) && !block_rows_agree(record, shape) {
        return Err(SOURCE_BLOCK_UNPORTED);
    }
    let element = format(u32::from(record.format)).ok_or(UNKNOWN_FORMAT)?;
    let len = linear_size(shape, element.bytes, element.block).ok_or(SOURCE_SIZE)?;
    Ok((Content::Linear { src, len }, Decode::None))
}

/// A window the caller seam states is backing only (`WindowRole::Backing`): the texture gets its own GPU
/// memory and no content; the engine's backing is not read. Only a placed
/// GPU-only target with no linear source and a window takes this path, or a
/// texture that is no target under `WindowRole::GpuCopied`; any other shape
/// under the caller's statement is refused by name.
fn backing_only(
    request: &Request,
    arm: Arm,
    purpose: Purpose,
    flags: &TextureFlags,
) -> Result<(Content, Decode), Refusal> {
    let target = flags.depth_stencil
        || flags.render_target
        || flags.unordered_access
        || flags.uav_companion.any();
    if arm != Arm::Placed
        || purpose != Purpose::GpuOnly
        || request.src != 0
        || request.window == 0
        || target == (request.window_role == WindowRole::GpuCopied)
    {
        return Err(BACKING_SHAPE);
    }
    Ok((Content::None, Decode::None))
}

/// A request `+0x10` the caller seam states is a Bink plane's console memory
/// (`WindowRole::PlaneMemory`): the decoder writes it every video frame
/// through the pointer the engine's lock hands out once. Natively: a GPU-only
/// texture plus a persistent CPU plane
/// (`Purpose::Upload { persistent_map: true }`), no content at create; the
/// engine's memory is not read. Only the creators' shape is accepted: a
/// placed, CPU-written, single-sample 2D texture of one mip and one slice, no
/// target bit, no linear source, a non-block format. The request `+0x10` may
/// be null: the engine answers 0 for an empty memory handle and no creator
/// tests it; the plane does not depend on that memory.
fn plane_memory(
    record: &Record,
    request: &Request,
    arm: Arm,
    purpose: Purpose,
    flags: &TextureFlags,
    shape: &TextureShape,
) -> Result<(Purpose, Content, Decode), Refusal> {
    let target = flags.depth_stencil || flags.render_target || flags.unordered_access || flags.uav_companion.any();
    if arm != Arm::Placed
        || !matches!(purpose, Purpose::Upload { .. })
        || request.src != 0
        || target
        || shape.dimension != Dimension::Texture2D
        || record.kind != 1
        || shape.mips != 1
        || shape.depth_or_array != 1
        || shape.samples != 1
        || is_block(record.format)
    {
        return Err(PLANE_SHAPE);
    }
    Ok((Purpose::Upload { persistent_map: true }, Content::None, Decode::None))
}

/// The purpose of a create under a caller's CPU-written statement
/// (`super::cpu_written`, the light grid's cell volume): the caller CPU-writes
/// the whole texture every frame, so it is `Upload { persistent_map: false }`
/// (DEFAULT texture, staging at the lock, copy at the unlock) whatever the
/// target rule says. Only the stated shape is accepted: placed (arm F), class
/// 1, no render/depth bind, no request (the content comes through the lock),
/// one sample, a non-block one-plane format.
pub fn cpu_written_purpose(record: &Record, request: Option<&Request>, arm: Arm) -> Result<Purpose, Refusal> {
    // The engine passes request 0; create_common reloads its own argument as the
    // create's `rdx`: no request at all.
    if request.is_some()
        || arm != Arm::Placed
        || record.alloc_class() != 1
        || record.bind & (bind::RT | bind::DS) != 0
        || record.msaa != 0
        || matches!(record.format, 20 | 118)
        || is_block(record.format)
    {
        return Err(CPU_WRITTEN_SHAPE);
    }
    Ok(Purpose::Upload { persistent_map: false })
}

fn decode_inner(record: &Record, request: Option<&Request>, cpu_written: bool) -> Result<Decoded, Refusal> {
    if record.tag() != TAG_TEXTURE {
        return Err(RECORD_TAG);
    }
    let arm = decide_arm(record, request);
    if arm == Arm::Alias {
        return Err(ALIAS_UNPORTED);
    }
    let target = record.bind & (bind::RT | bind::DS | bind::UAV) != 0;
    let purpose = if cpu_written {
        cpu_written_purpose(record, request, arm)?
    } else {
        purpose(record.alloc_class(), arm, target)?
    };
    let shape = shape(record)?;
    cpu_access_shape(record, purpose, arm, &shape, cpu_written)?;
    // D3D12 refuses ALLOW_DEPTH_STENCIL with ALLOW_UNORDERED_ACCESS. The
    // engine's DS + SRV + UAV textures (one mip, one sample) are written by
    // computes through UAVs that land on companions: D32S8
    // (20) through its depth plane, D16S8 (118) through both planes (one
    // slice each), D16 (55) through its one plane, 2D or 2D array, D32 (40)
    // through its one plane (one slice). Every
    // other shape stays refused by name.
    let uav_companion = if record.bind & bind::DS != 0 && record.bind & bind::UAV != 0 {
        let companion = match record.format {
            20 => UavCompanion::Depth,
            118 => UavCompanion::DepthStencil,
            55 if request.is_some_and(|r| r.window_role == WindowRole::CopiedBacking) => UavCompanion::Depth16Copied,
            55 => UavCompanion::Depth16,
            40 => UavCompanion::Depth32,
            _ => return Err(DEPTH_UAV_UNPORTED),
        };
        if record.bind & bind::SRV == 0
            || shape.dimension != Dimension::Texture2D
            || shape.mips != 1
            || (shape.depth_or_array != 1 && !companion.arrays())
            || shape.samples != 1
        {
            return Err(DEPTH_UAV_UNPORTED);
        }
        companion
    } else {
        UavCompanion::None
    };
    let srv = record.bind & bind::SRV != 0;
    let fmt = if srv { srv_twin(record.format) } else { record.format };
    let own = host_format(u32::from(fmt)).ok_or(UNKNOWN_FORMAT)?;
    let cast = view_cast(record)?;
    let depth_stencil = record.bind & bind::DS != 0;
    let render_target = record.bind & bind::RT != 0;
    let unordered_access =
        (record.bind & bind::UAV != 0 && !uav_companion.any()) || (arm == Arm::Display && record.display_uav());
    // The one place a target's format is chosen: views, pipelines, clears and
    // copies follow it (`target_format`). The identity but on NVIDIA and Intel.
    let target = if render_target || unordered_access { target_format::of(own) } else { own };
    // A display target keeps its typed format: the present names it.
    let format = if unordered_access && arm != Arm::Display { target_format::written(target) } else { target };
    let flags = TextureFlags {
        render_target,
        depth_stencil,
        unordered_access,
        deny_shader_resource: depth_stencil && !srv,
        // Display targets are ordinary DEFAULT render targets: the present contract composes them into the swap chain.
        display: false,
        uav_companion,
        // Arm B class 1 with no view bind.
        copy_source: arm == Arm::CpuAccess
            && matches!(purpose, Purpose::Upload { persistent_map: false })
            && record.bind & (bind::SRV | bind::RT | bind::DS | bind::UAV) == 0,
        // Set only under the exposure pairs' statement (`super::latest`).
        latest_readback: false,
        stand_in: target != own,
    };
    let (purpose, content, decode) = match request {
        Some(request) if matches!(request.window_role, WindowRole::Backing | WindowRole::CopiedBacking | WindowRole::GpuCopied) => {
            let (content, decode) = backing_only(request, arm, purpose, &flags)?;
            (purpose, content, decode)
        }
        Some(request) if request.window_role == WindowRole::PlaneMemory => {
            plane_memory(record, request, arm, purpose, &flags, &shape)?
        }
        _ => {
            let (content, decode) = content(record, request, arm, &shape, &flags)?;
            (purpose, content, decode)
        }
    };
    if flags.stand_in && (purpose != Purpose::GpuOnly || content != Content::None || cast != 0) {
        return Err(STAND_IN_SHAPE);
    }
    // The GPU produces a readback texture's content; a source is not one.
    if purpose == Purpose::Readback && content != Content::None {
        return Err(READBACK_WITH_CONTENT);
    }
    // A CPU-written texture's content comes through its lock, never a
    // console image. A class-1 texture on engine memory is a texture the
    // CPU rewrites in place (the Bink planes): its own named stop.
    if matches!(purpose, Purpose::Upload { .. }) && matches!(content, Content::Window { .. }) {
        return Err(CPU_WRITE_ENGINE_MEMORY);
    }
    Ok(Decoded {
        plan: TexturePlan {
            shape,
            format,
            flags,
            purpose,
            decode,
            cast,
            layout: initial_layout(record.bind),
            clear: None,
        },
        content,
    })
}

/// Decodes the engine record and request once into the complete plan and its
/// content, or refuses by name.
pub fn decode(record: &Record, request: Option<&Request>) -> Result<Decoded, Refusal> {
    decode_stated(record, request, false)
}

/// [`decode`] with the caller's CPU-written statement (`cpu_written`: the
/// create runs under `super::cpu_written`'s call).
pub fn decode_stated(record: &Record, request: Option<&Request>, cpu_written: bool) -> Result<Decoded, Refusal> {
    count!(super::DECODE_REQUESTS);
    let decoded = decode_inner(record, request, cpu_written);
    if decoded.is_ok() {
        count!(super::DECODE_APPLIED);
    } else {
        count!(super::DECODE_REFUSED);
    }
    decoded
}
