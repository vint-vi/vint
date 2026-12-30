//! Pictures the engine decodes on the CPU: the saved photos of the phone's
//! gallery and the pictures fetched from an address.
//!
//! A PC texture takes the linear picture itself, so both decisions are
//! answered here:
//!
//! - **Statement** ([`state_image`], the four calls of the computer wrapper's
//!   slot 4): `L` is the picture of the texture about to be created over `D`.
//!   Nothing is tiled and `D` is never written.
//! - **Create** ([`image_create`], the four `call create_common` that follow
//!   on the same thread): the engine's own create with `L` as its linear
//!   source, uploaded once.
//! - **Rows already in the block** ([`rows_create`]): this helper decodes
//!   tight rows straight into `D`; `D` is the linear source.
//!
//! The engine frees both blocks itself; neither is read after the create.

use std::cell::Cell;

use enginehook_contract::plan::{Dimension, TextureShape};
use enginehook_contract::refusal::{Refusal, Value};
use enginehook_contract::texture::format;
use enginehook_seam::sitetable::SiteEntry;
use enginehook_telemetry::count;

use super::NOT_INSTALLED;
use super::decode::linear_size;

enginehook_telemetry::counters! {
    // Textures created from a picture the engine decoded on the CPU.
    pub LINEAR_IMAGES = "create/texture/linear-images";
}

/// A create of the four with no picture stated for its block.
pub const NOT_STATED: Refusal = Refusal::new("texture-linear-not-stated");
/// The stated subresources do not follow each other tightly from
/// subresource 0, or are not the whole texture the description names.
pub const CHAIN: Refusal = Refusal::new("texture-linear-chain");
/// A null picture or block, or a request that is not `{block, size}` alone.
pub const REQUEST: Refusal = Refusal::new("texture-linear-request");

/// The rows of each kind.
pub const STATE_SITES: usize = 4;
pub const CREATE_SITES: usize = 4;
pub const ROWS_SITES: usize = 1;

/// The computer wrapper of an engine function: its subresource, the tight
/// bytes of one slice of it and its slices.
const WRAPPER_SUBRESOURCE: usize = 0x18;
const WRAPPER_SLICE_BYTES: usize = 0x24;
const WRAPPER_SLICES: usize = 0x2C;

/// The engine's texture description: 14 bytes, width at 0, height at 2,
/// depth or slices at 4, kind at 6, format at 7, mips at 10.
const DESC_LEN: usize = 14;

/// One row (`sites/texture.toml`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ImageRow {
    /// `mov rdx, reg; call [rax+20h]`: the statement; `block` is the `mov`.
    State { block: [u8; 3] },
    /// `call create_common` after a statement.
    Create { callee: usize },
    /// `call create_common` over a block of tight rows.
    Rows { callee: usize },
}

/// Decodes a `linear-*` row; `callee` is the checked rel32 target of a call row.
pub(super) fn decode(form: &str, entry: &SiteEntry, callee: Option<usize>) -> Option<ImageRow> {
    match (form, callee, &entry.bytes[..]) {
        // `mov rdx, r64` (REX.W 89 /r, r/m = rdx), then FF /2 [rax+disp8].
        ("linear-image", None, &[rex @ (0x48 | 0x4C), 0x89, modrm, 0xFF, 0x50, 0x20]) if modrm & 0xC7 == 0xC2 => {
            Some(ImageRow::State { block: [rex, 0x89, modrm] })
        }
        ("linear-image-create", Some(callee), _) => Some(ImageRow::Create { callee }),
        ("linear-rows-create", Some(callee), _) => Some(ImageRow::Rows { callee }),
        _ => None,
    }
}

impl ImageRow {
    /// The displaced instruction the row's stub runs before it jumps to the hook.
    pub(super) fn displaced(&self) -> &[u8] {
        match self {
            Self::State { block } => block,
            Self::Create { .. } | Self::Rows { .. } => &[],
        }
    }

    pub(super) fn hook(&self) -> usize {
        match self {
            Self::State { .. } => state_image as *const () as usize,
            Self::Create { .. } => image_create as *const () as usize,
            Self::Rows { .. } => rows_create as *const () as usize,
        }
    }
}

/// A picture stated for the texture about to be created over `block`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Stated {
    block: u64,
    /// The linear picture, and where its next subresource must start.
    image: u64,
    next: u64,
    subresources: u32,
}

/// One subresource, from the engine's computer wrapper.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Subresource {
    pub index: u32,
    /// Its tight size in bytes.
    pub bytes: u64,
}

thread_local! {
    /// Statement and create are one engine function on one thread.
    static STATED: Cell<Option<Stated>> = const { Cell::new(None) };
}

/// `before` with one more subresource at `source`. Subresource 0 starts a
/// picture (the engine drops one whose later step failed). Pure.
pub(super) fn stated(before: Option<Stated>, sub: Subresource, block: u64, source: u64) -> Result<Stated, Refusal> {
    if block == 0 || source == 0 || sub.bytes == 0 {
        return Err(REQUEST);
    }
    let next = source.checked_add(sub.bytes).ok_or(CHAIN)?;
    if sub.index == 0 {
        return Ok(Stated { block, image: source, next, subresources: 1 });
    }
    match before {
        Some(b) if b.block == block && b.subresources == sub.index && b.next == source => {
            Ok(Stated { next, subresources: sub.index + 1, ..b })
        }
        _ => Err(CHAIN),
    }
}

/// The tight linear bytes of the whole texture `desc` describes.
fn tight_bytes(desc: &[u8; DESC_LEN]) -> Option<u64> {
    let word = |at: usize| u16::from_le_bytes([desc[at], desc[at + 1]]);
    let element = format(u32::from(desc[7]))?;
    let shape = TextureShape {
        dimension: if desc[6] == 3 { Dimension::Texture3D } else { Dimension::Texture2D },
        width: u32::from(word(0)),
        height: u32::from(word(2)),
        depth_or_array: word(4),
        mips: u16::from(desc[10]),
        samples: 1,
    };
    linear_size(&shape, element.bytes, element.block)
}

/// The engine's request `{source, _, block, size, alias}` as five words.
pub(super) type Request = [u64; 5];

/// The block of a request that carries nothing else, and its size.
fn block_of(request: &Request) -> Result<(u64, u64), Refusal> {
    let [source, _, block, size, alias] = *request;
    if source != 0 || block == 0 || alias as u32 != 0 {
        return Err(REQUEST);
    }
    Ok((block, size))
}

/// The request of a create over the block `stated` names: its picture as the
/// linear source, no block. Pure.
pub(super) fn image_request(stated: Option<Stated>, desc: &[u8; DESC_LEN], request: &Request) -> Result<Request, Refusal> {
    let (block, _) = block_of(request)?;
    let stated = stated.filter(|s| s.block == block).ok_or(NOT_STATED)?;
    if tight_bytes(desc) != Some(stated.next - stated.image) {
        return Err(CHAIN);
    }
    Ok([stated.image, 0, 0, 0, 0])
}

/// The request of a create whose block already holds the tight rows. Pure.
pub(super) fn rows_request(desc: &[u8; DESC_LEN], request: &Request) -> Result<Request, Refusal> {
    let (block, size) = block_of(request)?;
    if tight_bytes(desc) != Some(size) {
        return Err(REQUEST);
    }
    Ok([block, 0, 0, 0, 0])
}

#[cold]
#[inline(never)]
fn stop(refusal: Refusal, fields: [(&'static str, u64); 4]) -> ! {
    super::call_sites::stop_located(refusal, &fields.map(|(name, value)| (name, Value::Hex(value))))
}

/// Replaces `wrapper->slot4(block, source)`: answers 1, the engine's success.
pub extern "system" fn state_image(wrapper: u64, block: u64, source: u64) -> u64 {
    if wrapper == 0 {
        stop(REQUEST, [("wrapper", 0), ("block", block), ("source", source), ("bytes", 0)]);
    }
    let field = |at: usize| {
        // SAFETY: the engine's live computer wrapper (`rcx` of the call).
        unsafe { ((wrapper as usize + at) as *const u32).read_unaligned() }
    };
    let bytes = u64::from(field(WRAPPER_SLICE_BYTES)) * u64::from(field(WRAPPER_SLICES));
    let sub = Subresource { index: field(WRAPPER_SUBRESOURCE), bytes };
    match stated(STATED.take(), sub, block, source) {
        Ok(now) => STATED.set(Some(now)),
        Err(refusal) => stop(refusal, [("subresource", u64::from(sub.index)), ("block", block), ("source", source), ("bytes", bytes)]),
    }
    1
}

type CreateCommon = extern "system" fn(u64, u64, u64, u64, *const Request, u64, u64, u64, u64, u64) -> u64;

/// Runs the engine's `create_common` with the request `answer` makes of its own.
///
/// # Safety
/// `args[1]` and `request` are the engine's description and request.
unsafe fn create(
    args: [u64; 9],
    request: *const Request,
    answer: impl FnOnce(&[u8; DESC_LEN], &Request) -> Result<Request, Refusal>,
) -> u64 {
    let [key, desc, a3, a4, bind, class, clear, a9, a10] = args;
    let thunk = super::backing::create_common_thunk();
    if thunk == 0 {
        stop(NOT_INSTALLED, [("desc", desc), ("block", 0), ("size", 0), ("source", 0)]);
    }
    if desc == 0 || request.is_null() {
        stop(REQUEST, [("desc", desc), ("block", 0), ("size", 0), ("source", 0)]);
    }
    // SAFETY: by this function's contract; both are on the engine's stack.
    let (description, asked) = unsafe { ((desc as *const [u8; DESC_LEN]).read_unaligned(), request.read_unaligned()) };
    let own = answer(&description, &asked).unwrap_or_else(|refusal| {
        stop(refusal, [("desc", desc), ("block", asked[2]), ("size", asked[3]), ("source", asked[0])])
    });
    count!(LINEAR_IMAGES);
    // SAFETY: the engine's `create_common` thunk, verified against the row's
    // rel32 before any byte was patched; it reads the request during the call.
    let engine: CreateCommon = unsafe { std::mem::transmute::<usize, CreateCommon>(thunk) };
    engine(key, desc, a3, a4, &own, bind, class, clear, a9, a10)
}

/// Replaces the `call create_common` that follows a statement.
#[allow(clippy::too_many_arguments)]
pub extern "system" fn image_create(
    a1: u64, a2: u64, a3: u64, a4: u64, request: *const Request, a6: u64, a7: u64, a8: u64, a9: u64, a10: u64,
) -> u64 {
    let picture = STATED.take();
    // SAFETY: the engine's own arguments.
    unsafe { create([a1, a2, a3, a4, a6, a7, a8, a9, a10], request, |desc, asked| image_request(picture, desc, asked)) }
}

/// Replaces the engine's `call create_common`.
#[allow(clippy::too_many_arguments)]
pub extern "system" fn rows_create(
    a1: u64, a2: u64, a3: u64, a4: u64, request: *const Request, a6: u64, a7: u64, a8: u64, a9: u64, a10: u64,
) -> u64 {
    // SAFETY: the engine's own arguments.
    unsafe { create([a1, a2, a3, a4, a6, a7, a8, a9, a10], request, rows_request) }
}
