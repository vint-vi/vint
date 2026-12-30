//! The host format of a texture the GPU renders to or writes, where the
//! build's card refuses the title's own.
//!
//! The console renders to and writes `B5G5R5A1` (86), `B4G4R4A4` (115) and
//! `R9G9B9E5` (67). D3D12 leaves those uses to the card: AMD's takes them,
//! NVIDIA's answers the create of a 2560x1440 `B5G5R5A1` target with unordered
//! access with no size at all (`alloc-invalid-resource-desc`, RTX 5070 Ti).
//! There [`gpu_build::NVIDIA_STAND_INS`] names the wider format the texture is made in:
//! Vodka's three rows (`larp-gpu` `resource.rs`, `target_format`), which it
//! runs the title with on those cards.
//!
//! - **One decision**: the create decode asks [`of`] for a texture with a
//!   render-target or unordered-access bind, and sets
//!   `TextureFlags::stand_in`. A texture the title only samples keeps its own
//!   format: every card reads the three.
//! - **sRGB with unordered access** ([`written`]): no card writes sRGB through
//!   unordered access. Every project that runs the title on NVIDIA makes such a
//!   texture typeless, so this flavour does. The texels, and every view (the
//!   title names a typed format in each, unordered access in the UNORM one),
//!   stay the same.
//! - **Views** ([`view`]): a view of such a texture in the title's format takes
//!   the texture's.
//! - **Pipelines**: a render-target slot takes [`of`] of its format, at the
//!   stream decode and when a recorded pipeline is read back. A pipeline does
//!   not say which texture it will draw to, so the rule has to be the same for
//!   every target of the format, with unordered access or without.
//! - **Bytes** ([`copies`]): the texels are twice as wide. A copy between two
//!   such textures is exact; one with texels in the title's own format is a
//!   stop, like content at the create and a CPU read of one.
//!
//! Intel's cards take the first two and refuse a render target of `R9G9B9E5`
//! (what every Arc reports for the format: no render target, no blend, no
//! typed load), so the Intel flavour has that one row ([`gpu_build::INTEL_STAND_INS`])
//! and none of the sRGB rule.
//!
//! Which build this is for is decided when it is compiled ([`gpu_build`]): in
//! the AMD flavours [`of`] is the identity and every check here is gone.

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use crate::descriptor::shape::Kind;
use crate::gpu_build::{self, STAND_INS};

/// A render-target or unordered-access view in a format the card refuses, of
/// a texture that was not made in its stand-in.
pub const VIEW_REFUSED: &str = "view-format-refused-by-card";
/// A copy between a texture in a stand-in format and texels in the title's.
pub const COPY: &str = "copy-stand-in-texels";

/// The card has no render target of the texture's format.
pub const NO_TARGET: Refusal = Refusal::new("alloc-format-refused-render-target");
/// The card has no typed unordered access of the texture's format.
pub const NO_UNORDERED: Refusal = Refusal::new("alloc-format-refused-unordered-access");
/// The card has neither.
pub const NO_TARGET_NO_UNORDERED: Refusal = Refusal::new("alloc-format-refused-render-target-and-unordered-access");
/// The card has no depth target of the texture's format.
pub const NO_DEPTH: Refusal = Refusal::new("alloc-format-refused-depth-target");

/// `format`, or its stand-in in `rows`.
const fn stand_in(rows: &[(u32, u32)], format: u32) -> u32 {
    let mut i = 0;
    while i < rows.len() {
        if rows[i].0 == format {
            return rows[i].1;
        }
        i += 1;
    }
    format
}

/// The format a texture of the title's host format `format` is made in when
/// the GPU renders to it or writes it through unordered access.
#[inline]
pub const fn of(format: u32) -> u32 {
    stand_in(STAND_INS, format)
}

/// (sRGB format, its typeless family).
const SRGB_FAMILIES: [(u32, u32); 3] = [(29, 27), (91, 90), (93, 92)];

/// The format a texture with unordered access is made in, `host` being the
/// answer of [`of`].
#[inline]
pub const fn written(host: u32) -> u32 {
    if gpu_build::SRGB_WRITTEN_TYPELESS { stand_in(&SRGB_FAMILIES, host) } else { host }
}

/// The format a view in `format` of a texture in `resource` (`None`: a null
/// view) is made in.
#[inline]
pub fn view(kind: Kind, resource: Option<i32>, format: i32) -> Result<i32, &'static str> {
    if STAND_INS.is_empty() { Ok(format) } else { view_in(STAND_INS, kind, resource, format) }
}

fn view_in(rows: &[(u32, u32)], kind: Kind, resource: Option<i32>, format: i32) -> Result<i32, &'static str> {
    let host = stand_in(rows, format as u32) as i32;
    let writes = matches!(kind, Kind::Rtv | Kind::Uav);
    match resource {
        _ if host == format => Ok(format),
        Some(own) if own == host => Ok(host),
        // A null view has no texels, but its format is checked all the same.
        None if writes => Ok(host),
        Some(_) if writes => Err(VIEW_REFUSED),
        _ => Ok(format),
    }
}

/// Refuses a copy or resolve between `a` and `b` (host formats; a placed
/// footprint's own for a buffer) when one is the stand-in of the other: D3D12
/// has no copy between texels of two sizes, and none may be skipped. The title
/// copies between textures of one format, so this is a target copied to or from a texture that is
/// none.
#[inline]
pub fn copies(a: impl FnOnce() -> i32, b: impl FnOnce() -> i32) -> Result<(), &'static str> {
    if STAND_INS.is_empty() { Ok(()) } else { copies_in(STAND_INS, a(), b()) }
}

fn copies_in(rows: &[(u32, u32)], a: i32, b: i32) -> Result<(), &'static str> {
    let apart = |title: i32, host: i32| title != host && stand_in(rows, title as u32) as i32 == host;
    if apart(a, b) || apart(b, a) { Err(COPY) } else { Ok(()) }
}

/// What the title asks of a format.
const TARGET: u8 = 1;
const BLEND: u8 = 2;
const UNORDERED: u8 = 4;
const LOAD: u8 = 8;
const DEPTH: u8 = 16;
const SAMPLE: u8 = 32;

/// What a card's answer for a format says of `needs`: the uses it refuses.
const fn refused(support: &D3D12_FEATURE_DATA_FORMAT_SUPPORT, needs: u8) -> u8 {
    let (one, two) = (support.Support1.0, support.Support2.0);
    let mut has = 0;
    if one & D3D12_FORMAT_SUPPORT1_RENDER_TARGET.0 != 0 {
        has |= TARGET;
    }
    if one & D3D12_FORMAT_SUPPORT1_BLENDABLE.0 != 0 {
        has |= BLEND;
    }
    if one & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0 != 0 {
        has |= UNORDERED;
    }
    if two & D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD.0 != 0 {
        has |= LOAD;
    }
    if one & D3D12_FORMAT_SUPPORT1_DEPTH_STENCIL.0 != 0 {
        has |= DEPTH;
    }
    if one & D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE.0 != 0 {
        has |= SAMPLE;
    }
    needs & !has
}

/// What `device` answers for `format`; no support at all where it answers
/// with an error, as it does for a format it does not know.
fn support(device: &ID3D12Device, format: i32) -> D3D12_FEATURE_DATA_FORMAT_SUPPORT {
    let mut answer = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: DXGI_FORMAT(format), ..Default::default() };
    let size = size_of_val(&answer) as u32;
    // SAFETY: the feature with its own structure.
    match unsafe { device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut answer).cast(), size) } {
        Ok(()) => answer,
        Err(_) => D3D12_FEATURE_DATA_FORMAT_SUPPORT::default(),
    }
}

/// Why `device` gave a texture of `desc` no size, when it is a use of the
/// format the card refuses; `None` for any other cause. Only the failure path
/// of a build with stand-ins asks.
#[cold]
pub(crate) fn refused_use(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC) -> Option<Refusal> {
    refused_in(desc, |format| support(device, format))
}

fn refused_in(desc: &D3D12_RESOURCE_DESC, support: impl Fn(i32) -> D3D12_FEATURE_DATA_FORMAT_SUPPORT) -> Option<Refusal> {
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        return None;
    }
    let mut needs = 0;
    for (flag, need) in [
        (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, TARGET),
        (D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, UNORDERED),
        (D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, DEPTH),
    ] {
        if desc.Flags.contains(flag) {
            needs |= need;
        }
    }
    // A typeless texture is written through views of its typed members.
    if enginehook_contract::texture::is_typeless(desc.Format.0 as u32) {
        return None;
    }
    match refused(&support(desc.Format.0), needs) {
        0 => None,
        TARGET => Some(NO_TARGET),
        UNORDERED => Some(NO_UNORDERED),
        DEPTH => Some(NO_DEPTH),
        _ => Some(NO_TARGET_NO_UNORDERED),
    }
}

/// The formats the title's targets and written textures have, and what it asks
/// of each: the target
/// census of the measured runs and the formats its code states.
const NEEDS: [(i32, u8); 32] = {
    const COLOUR: u8 = TARGET | BLEND | UNORDERED | LOAD | SAMPLE;
    const INTEGER: u8 = TARGET | UNORDERED | LOAD;
    [
        (2, COLOUR),
        (3, INTEGER),
        (10, COLOUR),
        (16, COLOUR),
        (17, INTEGER),
        (20, DEPTH),
        (24, COLOUR),
        (26, COLOUR),
        (28, COLOUR),
        // Written through its UNORM member ([`written`]).
        (29, TARGET | BLEND | SAMPLE),
        (30, INTEGER),
        (31, COLOUR),
        (34, COLOUR),
        (35, COLOUR),
        (36, INTEGER),
        (40, DEPTH),
        (41, COLOUR),
        (42, INTEGER),
        (49, COLOUR),
        (50, INTEGER),
        (51, COLOUR),
        (54, COLOUR),
        (55, DEPTH),
        (56, COLOUR),
        (57, INTEGER),
        (61, COLOUR),
        (62, INTEGER),
        (65, TARGET | BLEND | SAMPLE),
        (67, COLOUR),
        (86, COLOUR),
        (87, COLOUR),
        (115, TARGET | BLEND | SAMPLE),
    ]
};

/// The formats of [`NEEDS`] `support` refuses a use of, for the start line:
/// `86:uav+load>28,87:uav` (refused uses, and after `>` the stand-in), or
/// `none`.
fn refused_formats(rows: &[(u32, u32)], support: impl Fn(i32) -> D3D12_FEATURE_DATA_FORMAT_SUPPORT) -> String {
    let mut out = String::new();
    for (format, needs) in NEEDS {
        let refused = refused(&support(format), needs);
        if refused == 0 {
            continue;
        }
        let uses: Vec<&str> =
            [(TARGET, "rt"), (BLEND, "blend"), (UNORDERED, "uav"), (LOAD, "load"), (DEPTH, "ds"), (SAMPLE, "sample")]
                .into_iter()
                .filter(|(bit, _)| refused & bit != 0)
                .map(|(_, name)| name)
                .collect();
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(&format!("{format}:{}", uses.join("+")));
        let host = stand_in(rows, format as u32);
        if host != format as u32 {
            out.push_str(&format!(">{host}"));
        }
    }
    if out.is_empty() { "none".to_owned() } else { out }
}

/// What `device` refuses of the formats the title needs ([`refused_formats`]).
pub(crate) fn start_fact(device: &ID3D12Device) -> String {
    refused_formats(STAND_INS, |format| support(device, format))
}

#[cfg(test)]
#[path = "target_format_tests.rs"]
mod tests;
