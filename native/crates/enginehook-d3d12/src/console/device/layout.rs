//! Slot `0xC8` `GetResourceAllocationInfo`: the console image size of one
//! texture description.
//!
//! # Contract
//!
//! - **Result**: the engine's function reads `{SizeInBytes, Alignment}` and sizes its own console-layout data
//!   with it (record `+8/+0xC`, 12 other callers that parse or bank console bytes). The answer is the console
//!   image size of the description, which is the size of the source bytes those callers hold. No GPU memory
//!   follows from it: the native texture is sized by the texture seam from its own host footprint.
//! - **Decision**: device slot `0xC8`. A `D3D12_RESOURCE_DESC` head with the console layout tag `0x100 | mode`
//!   at `+0x2C`.
//! - **Object**: none is created. The descriptor is decoded once into the
//!   portable [`Desc`] and [`Layout::new`] answers the size and alignment.
//! - **Allocation / completion / retirement**: none; the call is synchronous and
//!   pure.
//! - **Failure**: a description the decode cannot name is a named stop
//!   (`allocation-info-*`); layout `0` (the driver's choice) is answered by
//!   the measured suggestion rule `suggest_swizzle`.
//!
//! The result buffer in `rcx`, the device in `rdx`, the same order as slot `0xD0`.

use super::*;
use enginehook_contract::texture::{self as console_texture, Desc, Dimension, Layout};
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_ALLOCATION_INFO, D3D12_RESOURCE_DESC};

enginehook_telemetry::counters! {
    pub ALLOCATION_INFO = "console/allocation-info";
}

/// `D3D12_RESOURCE_DIMENSION_TEXTURE1D/2D/3D` as the descriptor build writes
/// them (2 for kind 0, 4 for kind 3, 3 otherwise).
const DIMENSION_1D: i32 = 2;
const DIMENSION_2D: i32 = 3;
const DIMENSION_3D: i32 = 4;

/// The console image size and alignment of one decoded description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleImage {
    pub size: u64,
    pub alignment: u64,
}

/// `D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT`, the engine's probe value.
const SMALL_PLACEMENT: u64 = 4096;

/// Decodes the slot's descriptor once into the portable description, or the
/// named refusal.
///
/// The layout word must carry its own mode (`0x100 | mode`, `0x102`, `0x10A`)
/// or be the linear word `1`. Layout `0` is the driver's choice, answered by
/// the measured console suggestion rule. The 64 KB words `2`/`3` are not seen
/// at this slot and are refused rather than read.
pub fn console_desc(desc: &D3D12_RESOURCE_DESC) -> std::result::Result<Desc, &'static str> {
    let dimension = match desc.Dimension.0 {
        DIMENSION_1D => Dimension::Tex1d,
        DIMENSION_2D => Dimension::Tex2d,
        DIMENSION_3D => Dimension::Tex3d,
        _ => return Err("allocation-info-dimension"),
    };
    // The engine's own small-placement probe: a description of no
    // render-target/depth flag (`flags & 3 == 0`) and at most 0x80007 bits asks
    // with `Alignment = 4096`, keeps the answer only if it comes back 4096, and
    // otherwise asks again with 0. The console image does not depend on the
    // request, so both answer the layout's own alignment: 4096 is kept exactly
    // when the layout is 4 KiB aligned, as D3D12 itself answers a small-placement
    // request it cannot honour with the larger alignment. Any other request is
    // not an engine write this slot has seen.
    if !matches!(desc.Alignment, 0 | SMALL_PLACEMENT) {
        return Err("allocation-info-alignment");
    }
    let width = u32::try_from(desc.Width).map_err(|_| "allocation-info-extent")?;
    if desc.MipLevels == 0 {
        // The build copies the compact mip count straight and never resolves a
        // zero; there is no full-chain rule to apply here.
        return Err("allocation-info-mips");
    }
    if desc.SampleDesc.Quality != 0 {
        return Err("allocation-info-sample-quality");
    }
    let format = console_texture::format(desc.Format.0 as u32).ok_or("allocation-info-format")?;
    let layout = desc.Layout.0 as u32;
    let swizzle = match layout {
        // The driver's choice: the console's measured suggestion rule
        // (`suggest_swizzle`, the same rule the native `XGSuggestSwizzleMode`
        // answers), from the description's own facts.
        0 => console_texture::suggest_swizzle(&console_texture::Suggest {
            dimension,
            width,
            height: desc.Height,
            block: format.block,
            element_bytes: format.bytes,
            samples: desc.SampleDesc.Count,
            flags: (desc.Flags.0 as u32) & 0xF,
        }),
        1 => console_texture::Swizzle::LINEAR,
        word if word & !0xff == 0x100 => console_texture::Swizzle(word & 0xff),
        _ => return Err("allocation-info-layout"),
    };
    Ok(Desc {
        dimension,
        width,
        height: desc.Height,
        depth: u32::from(desc.DepthOrArraySize),
        mips: u32::from(desc.MipLevels),
        element_bytes: format.bytes,
        block: format.block,
        samples: desc.SampleDesc.Count,
        swizzle,
    })
}

/// The console image of `desc`: [`Layout::new`]'s size and alignment.
pub fn console_image(desc: &D3D12_RESOURCE_DESC) -> std::result::Result<ConsoleImage, &'static str> {
    let portable = console_desc(desc)?;
    let layout = Layout::new(&portable).map_err(|error| match error {
        console_texture::Error::Invalid => "allocation-info-layout-invalid",
        console_texture::Error::Unsupported => "allocation-info-layout-unsupported",
        console_texture::Error::TooSmall => "allocation-info-layout-too-small",
    })?;
    Ok(ConsoleImage {
        size: layout.size,
        alignment: layout.alignment,
    })
}

/// The call's own arguments: one description on the single node.
pub fn allocation_info_args(visible_mask: u32, count: u32, descs: *const D3D12_RESOURCE_DESC) -> std::result::Result<(), &'static str> {
    if visible_mask > 1 {
        return Err("allocation-info-node-mask");
    }
    if count != 1 {
        // The two sites size one texture each; a batch would need the D3D12
        // batch alignment rule, which no site is shown to ask for.
        return Err("allocation-info-count");
    }
    if descs.is_null() {
        return Err("allocation-info-desc");
    }
    Ok(())
}

/// [`resource_allocation_info`]'s body in safe Rust: a test catches the stop.
pub(super) fn resource_allocation_info_body(
    out: *mut D3D12_RESOURCE_ALLOCATION_INFO,
    this: This,
    visible_mask: u32,
    count: u32,
    descs: *const D3D12_RESOURCE_DESC,
) -> *mut D3D12_RESOURCE_ALLOCATION_INFO {
    enginehook_telemetry::count!(ALLOCATION_INFO);
    let refuse = |shape: &'static str| -> ! {
        count_refused();
        stop(shape)
    };
    if out.is_null() {
        refuse("allocation-info-out");
    }
    if this_ref(this).is_none() {
        refuse("console-device");
    }
    if let Err(shape) = allocation_info_args(visible_mask, count, descs) {
        refuse(shape);
    }
    // SAFETY: `descs` is non-null (checked) and names the descriptor the build
    // wrote; only its `D3D12_RESOURCE_DESC` head is read.
    let desc = unsafe { descs.read_unaligned() };
    let image = console_image(&desc).unwrap_or_else(|shape| {
        count_refused();
        stop_with(
            shape,
            &[
                ("dimension", Value::U(desc.Dimension.0 as u64)),
                ("alignment", Value::Hex(desc.Alignment)),
                ("width", Value::U(desc.Width)),
                ("height", Value::U(u64::from(desc.Height))),
                ("depth", Value::U(u64::from(desc.DepthOrArraySize))),
                ("mips", Value::U(u64::from(desc.MipLevels))),
                ("format", Value::Hex(desc.Format.0 as u64)),
                ("layout", Value::Hex(desc.Layout.0 as u64)),
                ("flags", Value::Hex(desc.Flags.0 as u64)),
            ],
        )
    });
    // SAFETY: the caller passes the 16-byte result slot this call fills.
    unsafe {
        out.write(D3D12_RESOURCE_ALLOCATION_INFO {
            SizeInBytes: image.size,
            Alignment: image.alignment,
        })
    };
    count_applied();
    out
}

/// `GetResourceAllocationInfo(visible_mask, count, descs)`, result buffer
/// first (see the module doc). The hidden result pointer is returned in `rax`.
pub(super) extern "system" fn resource_allocation_info(
    out: *mut D3D12_RESOURCE_ALLOCATION_INFO,
    this: This,
    visible_mask: u32,
    count: u32,
    descs: *const D3D12_RESOURCE_DESC,
) -> *mut D3D12_RESOURCE_ALLOCATION_INFO {
    resource_allocation_info_body(out, this, visible_mask, count, descs)
}
