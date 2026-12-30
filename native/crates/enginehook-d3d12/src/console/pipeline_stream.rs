//! The console `0x2B0` graphics pipeline stream, decoded once into a portable
//! [`GraphicsStream`].
//!
//! The title's graphics create builds a 0x2B0-byte console pipeline stream with an engine function and hands it to
//! device slot `0x2B0`. The stream is a list of console subobjects whose numbers differ from `d3d12.h` for several
//! entries. This module walks that stream **once** and names every field; the backend then builds the host plan
//! from the decoded values and never re-reads the stream.
//!
//! # Contract
//!
//! - **Result**: a [`GraphicsStream`] whose fields are exactly the subobjects
//!   the 0x2B0 layout carries, every one read from the stream at its measured
//!   offset; an unknown, truncated or console-only subobject is a named
//!   refusal.
//! - **Decision**: the stream create site (slot `0x2B0`) is where the title knows the object; the adapter copies
//!   the 0x2B0 bytes out of it, resolves the pointers the subobjects name and calls [`decode_graphics_stream`]
//!   once. The backend then builds `GraphicsPipelinePlan` from the decoded values and never sees the stream.
//! - **Object**: the root-signature pointer at `+0x08`, the five stage bytecode
//!   descriptors, the fixed-function payloads (blend, rasterizer,
//!   depth-stencil, sample mask, sample description), the input layout, the
//!   topology, eight render-target formats, the render-target count and the
//!   depth-stencil format.
//! - **Allocation**: this module allocates nothing in the host: it returns
//!   owned copies of the values it read. One host root signature and one host
//!   PSO per plan identity are created by the caller, not here.
//! - **Completion**: creation is synchronous at the device call; this decode
//!   has no fence, no wait and no deferral.
//! - **Retirement**: none here; the host COM owner releases the created
//!   objects.
//! - **Failure**: [`PipelineRefusal`] with a stable name for every shape the
//!   decode does not port. A refusal is final: nothing is filled in, dropped or
//!   forwarded.
//!
//! # Console numbers decoded here
//!
//! The `Offset` column is the subobject's type word; the payload offsets are
//! absolute stream offsets.
//!
//! | offset | console type | field |
//! |---:|---:|---|
//! | `0x000` | 0 | root-signature pointer at `+0x08` |
//! | `0x010` | 1 | vertex bytecode pointer `+0x18`, size `+0x20` (24 = mesh, refused) |
//! | `0x028` | 2 | pixel bytecode pointer `+0x30`, size `+0x38` |
//! | `0x040` | 3 | domain bytecode pointer `+0x48` (refused) |
//! | `0x058` | 4 | hull bytecode pointer `+0x60` (23 = amplification, refused) |
//! | `0x070` | 5 | geometry bytecode pointer `+0x78`, size `+0x80` |
//! | `0x088` | 8 | blend payload at `+0x8C`, `0x148` bytes (the whole `D3D12_BLEND_DESC`) |
//! | `0x1D8` | 9 | sample mask at `+0x1DC` |
//! | `0x1E0` | 10 | rasterizer `0x2C` at `+0x1E4` |
//! | `0x210` | 21 | depth-stencil state 1 `0x38` at `+0x214` |
//! | `0x250` | 17 | sample description count/quality at `+0x254`/`+0x258` (host form: `sample::host_sample_desc`) |
//! | `0x260` | 12 | input layout pointer `+0x268`, count `+0x270` |
//! | `0x278` | 14 | primitive topology type at `+0x27C` |
//! | `0x280` | 15 | eight RT formats at `+0x284`, count at `+0x2A4` |
//! | `0x2A8` | 16 | depth-stencil format at `+0x2AC` |
//!
//! # Deliberately unported
//!
//! A mesh stage (console 24) is decoded into [`ShaderStage::Mesh`] and is never
//! remapped onto the vertex stage: the backend creates it through the host
//! pipeline-state stream, which is the only host form with a mesh field.
//! Amplification (console 23) is refused `amplification-shader-unported`: the
//! emitter (`enginehook_decompiler::engine`) has no amplification stage at all.
//! Every number the measured 0x2B0 stream does not carry is refused as
//! `subobject-unknown`, and the stop shows the number.

use enginehook_contract::texture::host_format;

use super::super::error::{Error, Step};
use super::super::pipeline::{
    InputElement, ShaderBytecode, ShaderContainer, ShaderStage,
};

/// The console stream's measured size, `D3D12_PIPELINE_STATE_STREAM_DESC`
/// `SizeInBytes`.
pub const GRAPHICS_STREAM_BYTES: usize = 0x2B0;

/// The blend payload length at `+0x8C`, which is exactly the desktop
/// `D3D12_BLEND_DESC`: two header `BOOL`s plus eight `0x28`-byte targets
/// (`0x08 + 8 * 0x28 = 0x148`). There is no console-only tail; `0x108` is the
/// D3D11 struct size and is not this payload.
pub const BLEND_BYTES: usize = 0x148;

const _: () = assert!(
    std::mem::size_of::<windows::Win32::Graphics::Direct3D12::D3D12_BLEND_DESC>() == BLEND_BYTES
);

/// The stream's stage bytecode descriptors: the subobject's type-word offset,
/// the pointer's offset and the size's offset, as the engine writes them
/// (`+0x18/+0x30/+0x48/+0x60/+0x78`).
///
/// The type word decides which stage the slot is: `1` is the vertex stage and
/// `24` is the mesh stage in the same slot, so the label is never assumed.
pub const STAGE_DESCRIPTORS: [(usize, usize, usize); 5] = [
    (0x010, 0x018, 0x020),
    (0x028, 0x030, 0x038),
    (0x040, 0x048, 0x050),
    (0x058, 0x060, 0x068),
    (0x070, 0x078, 0x080),
];

/// The console type words the five stage slots may carry.
pub const STAGE_SLOT_KINDS: [[u32; 2]; 5] = [[1, 24], [2, 2], [3, 3], [4, 4], [5, 5]];

/// The stage a slot's type word names, or `None` for a word the slot does not
/// carry.
pub fn stage_for_kind(slot: usize, kind: u32) -> Option<ShaderStage> {
    let allowed = STAGE_SLOT_KINDS.get(slot)?;
    if !allowed.contains(&kind) {
        return None;
    }
    Some(match kind {
        1 => ShaderStage::Vertex,
        24 => ShaderStage::Mesh,
        2 => ShaderStage::Pixel,
        3 => ShaderStage::Domain,
        4 => ShaderStage::Hull,
        5 => ShaderStage::Geometry,
        _ => return None,
    })
}

/// The root-signature pointer's stream offset.
pub const ROOT_SIGNATURE_POINTER_OFFSET: usize = 0x008;

/// The input-layout descriptor: the element pointer and the element count.
pub const INPUT_LAYOUT_POINTER_OFFSET: usize = 0x268;
pub const INPUT_LAYOUT_COUNT_OFFSET: usize = 0x270;

/// One `D3D12_INPUT_ELEMENT_DESC` inside the engine's element array: the
/// semantic name's pointer, then index, format, slot, offset, class and step
/// rate.
pub const INPUT_ELEMENT_BYTES: usize = 32;
pub const INPUT_ELEMENT_NAME_OFFSET: usize = 0;
pub const INPUT_ELEMENT_INDEX_OFFSET: usize = 8;
pub const INPUT_ELEMENT_FORMAT_OFFSET: usize = 12;
pub const INPUT_ELEMENT_SLOT_OFFSET: usize = 16;
pub const INPUT_ELEMENT_ALIGNED_OFFSET: usize = 20;
pub const INPUT_ELEMENT_CLASS_OFFSET: usize = 24;
pub const INPUT_ELEMENT_STEP_RATE_OFFSET: usize = 28;

/// One stage slot as the stream carries it: the type word it was found at, the
/// stage that word names, and the bytecode pointer and size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageSlot {
    /// The console type word at the slot's offset (`1` vertex, `24` mesh, …).
    pub kind: u32,
    /// The stage the word names, or `None` for a word the slot does not carry.
    pub stage: Option<ShaderStage>,
    /// The bytecode pointer the slot holds, `0` when the slot is empty.
    pub pointer: u64,
    /// The bytecode size the slot holds, `0` when the slot is empty.
    pub size: u64,
}

/// The pointers a 0x2B0 stream names, as the builder wrote them: the five
/// stage descriptors, the root-signature pointer and the input layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamPointers {
    /// The five stage slots, in stream order.
    pub stages: [StageSlot; 5],
    /// The root-signature pointer.
    pub root_signature: u64,
    /// The input-layout element array pointer.
    pub input_layout: u64,
    /// The input-layout element count.
    pub input_layout_count: u32,
}

/// Reads the stream's pointer fields without dereferencing them.
///
/// A stream whose length is not `0x2B0` or whose root-signature pointer is
/// zero is a named refusal before any pointer is used. A non-zero length over
/// a zero pointer is `shader-unresolved`: the stream names a stage the adapter
/// cannot read.
pub fn stream_pointers(stream: &[u8]) -> std::result::Result<StreamPointers, PipelineRefusal> {
    if stream.len() != GRAPHICS_STREAM_BYTES {
        return Err(PipelineRefusal::Stream(if stream.len() < GRAPHICS_STREAM_BYTES {
            "stream-truncated"
        } else {
            "stream-oversize"
        }));
    }
    let mut stages = [StageSlot {
        kind: 0,
        stage: None,
        pointer: 0,
        size: 0,
    }; 5];
    for (slot, (kind_at, pointer_at, size_at)) in STAGE_DESCRIPTORS.iter().enumerate() {
        let kind = read_u32(stream, *kind_at);
        let pointer = read_u64(stream, *pointer_at);
        let size = read_u64(stream, *size_at);
        if pointer == 0 && size != 0 {
            return Err(PipelineRefusal::Stage("shader-unresolved"));
        }
        // A stage slot always carries one of its own type words; another word
        // there is not the stream this decoder knows.
        // The engine writes 23 (amplification) into the hull slot of a mesh
        // stream that has such a stage: the emitter has no amplification
        // stage, so that is its own named refusal, not a mismatch.
        if slot == 3 && kind == 23 {
            return Err(PipelineRefusal::Stage("amplification-shader-unported"));
        }
        let Some(stage) = stage_for_kind(slot, kind) else {
            return Err(PipelineRefusal::Stage("stage-kind-mismatch"));
        };
        stages[slot] = StageSlot {
            kind,
            stage: Some(stage),
            pointer,
            size,
        };
    }
    let root_signature = read_u64(stream, ROOT_SIGNATURE_POINTER_OFFSET);
    if root_signature == 0 {
        return Err(PipelineRefusal::RootSignature("root-signature-missing"));
    }
    Ok(StreamPointers {
        stages,
        root_signature,
        input_layout: read_u64(stream, INPUT_LAYOUT_POINTER_OFFSET),
        input_layout_count: read_u32(stream, INPUT_LAYOUT_COUNT_OFFSET),
    })
}

/// The stage bytecode the adapter resolved, as the decoder consumes it.
pub type ResolvedStages<'a> = [(ShaderStage, &'a [u8]); 5];

/// The console `0xDCE7` compressed shader record magic, little endian.
pub const CONSOLE_SHADER_MAGIC: u16 = 0xDCE7;

/// Console subobject size table (type word included).
///
/// `None` is a number the 0x2B0 map does not name.
pub const fn subobject_size(kind: u32) -> Option<usize> {
    Some(match kind {
        // Root signature: type, pad, pointer.
        0 => 16,
        // Shader stages and the mesh stages: type, pad, `D3D12_SHADER_BYTECODE`.
        1..=5 | 23 | 24 => 24,
        // Blend: `0x148`-byte payload.
        8 => 336,
        // Sample mask, topology, DSV format.
        9 | 14 | 16 => 8,
        // Rasterizer: `D3D12_RASTERIZER_DESC`.
        10 => 48,
        // Input layout: pointer and count.
        12 => 24,
        // Eight RT formats and the count.
        15 => 40,
        // Sample description.
        17 => 16,
        // Depth-stencil state 1.
        21 => 64,
        _ => return None,
    })
}

/// The subobject's type-word offset in the measured stream, or `None` for a
/// number the map does not place.
#[cfg(test)]
const fn measured_offset(kind: u32) -> Option<usize> {
    Some(match kind {
        0 => 0x000,
        1 => 0x010,
        2 => 0x028,
        3 => 0x040,
        4 => 0x058,
        5 => 0x070,
        8 => 0x088,
        9 => 0x1D8,
        10 => 0x1E0,
        21 => 0x210,
        17 => 0x250,
        12 => 0x260,
        14 => 0x278,
        15 => 0x280,
        16 => 0x2A8,
        _ => return None,
    })
}

/// A named decode refusal. Every variant carries the stable shape name the
/// backend reports and the [`Step::Pipeline`] a caller stops at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PipelineRefusal {
    /// The stream is not the console layout: wrong length, a misplaced
    /// subobject, an unknown number, a duplicate or a missing subobject.
    Stream(&'static str),
    /// A type word the 0x2B0 map does not name.
    Subobject(u32),
    /// The root-signature subobject carries no pointer, or a blob the host
    /// cannot take.
    RootSignature(&'static str),
    /// A stage the increment refuses by name.
    Stage(&'static str),
    /// An input element whose semantic name is not inside the stream (the
    /// layout points into engine memory this decode does not own).
    InputLayout(&'static str),
    /// A format code the contract's format table does not know.
    Format(&'static str),
}

impl PipelineRefusal {
    /// The stable shape name, lowercase with hyphens.
    pub const fn shape(&self) -> &'static str {
        match self {
            PipelineRefusal::Subobject(_) => "subobject-unknown",
            PipelineRefusal::Stream(shape)
            | PipelineRefusal::RootSignature(shape)
            | PipelineRefusal::Stage(shape)
            | PipelineRefusal::InputLayout(shape)
            | PipelineRefusal::Format(shape) => shape,
        }
    }
}

impl From<PipelineRefusal> for Error {
    fn from(refusal: PipelineRefusal) -> Self {
        Error::Unsupported {
            step: Step::Pipeline,
            shape: refusal.shape(),
        }
    }
}

/// One decoded shader stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamStage<'a> {
    /// The pipeline stage.
    pub stage: ShaderStage,
    /// The bytecode bytes as the stream names them, kept as the console
    /// container: the backend marks the stage
    /// [`ShaderBytecode::needs_translation`] and translates it once at the
    /// create.
    pub bytes: &'a [u8],
}

/// The decoded graphics stream: exactly the 0x2B0 fields, no more.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphicsStream<'a> {
    /// The pointer the stream names for the root signature (its `+0x08`
    /// value). The adapter resolves it to the host object the title created at
    /// slot `0x80`; the decoder never reads console memory.
    pub root_pointer: u64,
    /// The pointer the stream names for the root signature (its `+0x08`
    /// value), so the plan carries the identity it decoded.
    /// The stages the stream carries, in subobject order.
    pub stages: Vec<StreamStage<'a>>,
    /// The input-layout elements.
    pub input_layout: Vec<InputElement<'a>>,
    /// The blend payload, `0x148` bytes: the whole desktop
    /// `D3D12_BLEND_DESC`.
    pub blend_payload: &'a [u8],
    /// The sample mask.
    pub sample_mask: u32,
    /// The rasterizer description, `0x2C` bytes, the desktop struct.
    pub rasterizer: &'a [u8; 0x2C],
    /// The depth-stencil state 1 description, `0x38` bytes, the desktop
    /// struct.
    pub depth_stencil: &'a [u8; 0x38],
    /// The host sample count: the console colour sample count.
    pub sample_count: u32,
    /// The host sample quality: always 0 (`sample::host_sample_desc` maps
    /// the console coverage quality of a plain MSAA mode to it).
    pub sample_quality: u32,
    /// The host primitive topology type: the stream's D3D12 type, or
    /// triangles for a rectangle list.
    pub topology: u32,
    /// The stream names `D3D12XBOX_PRIMITIVE_TOPOLOGY_TYPE_RECT`.
    pub rect_list: bool,
    /// The eight render-target format codes, attachment order.
    pub render_target_formats: [u32; 8],
    /// How many render targets the stream uses.
    pub num_render_targets: u32,
    /// The depth-stencil format code.
    pub dsv_format: u32,
}

/// A subobject's fields, as absolute stream offsets.
#[derive(Clone, Copy)]
struct Fields {
    /// The type word's own offset.
    base: usize,
    /// A pointer to console memory.
    pointer: Option<usize>,
    /// A dword count beside a pointer.
    count: Option<usize>,
    /// A byte payload: offset and length.
    data: Option<(usize, usize)>,
    /// Single dwords, in reading order.
    words: &'static [usize],
}

const NO_WORDS: &[usize] = &[];

/// The fields the measured 0x2B0 layout places for `kind`.
///
/// A number the map names but does not place (the amplification stage) has no
/// fields: it is refused before this is asked.
const fn fields(kind: u32) -> Option<Fields> {
    /// A field row: the type word's offset, then its payload offsets.
    const fn row(
        base: usize,
        pointer: Option<usize>,
        count: Option<usize>,
        data: Option<(usize, usize)>,
        words: &'static [usize],
    ) -> Option<Fields> {
        Some(Fields {
            base,
            pointer,
            count,
            data,
            words,
        })
    }
    match kind {
        0 => row(0x000, Some(0x008), None, None, NO_WORDS),
        1 => row(0x010, Some(0x018), Some(0x020), None, NO_WORDS),
        // The mesh stage replaces the vertex stage in the same slot.
        24 => row(0x010, Some(0x018), Some(0x020), None, NO_WORDS),
        2 => row(0x028, Some(0x030), Some(0x038), None, NO_WORDS),
        3 => row(0x040, Some(0x048), Some(0x050), None, NO_WORDS),
        4 => row(0x058, Some(0x060), Some(0x068), None, NO_WORDS),
        5 => row(0x070, Some(0x078), Some(0x080), None, NO_WORDS),
        8 => row(0x088, None, None, Some((0x08C, BLEND_BYTES)), NO_WORDS),
        9 => row(0x1D8, None, None, None, &[0x1DC]),
        10 => row(0x1E0, None, None, Some((0x1E4, 0x2C)), NO_WORDS),
        12 => row(0x260, Some(0x268), Some(0x270), None, NO_WORDS),
        14 => row(0x278, None, None, None, &[0x27C]),
        15 => row(0x280, None, Some(0x2A4), Some((0x284, 32)), NO_WORDS),
        16 => row(0x2A8, None, None, None, &[0x2AC]),
        17 => row(0x250, None, None, None, &[0x254, 0x258]),
        21 => row(0x210, None, None, Some((0x214, 0x38)), NO_WORDS),
        _ => None,
    }
}

/// The field a subobject's type word names.
enum Kind {
    RootSignature,
    /// A stage, with the console number's own name for a report.
    Stage(ShaderStage, &'static str),
    /// A number present in the measured stream but not ported.
    Unported(&'static str),
    Blend,
    SampleMask,
    Rasterizer,
    DepthStencil1,
    SampleDesc,
    InputLayout,
    Topology,
    RenderTargetFormats,
    DsvFormat,
}

/// The host `D3D_PRIMITIVE_TOPOLOGY` for the console list topology
/// `IASetPrimitiveTopology` names. The D3D values
/// pass unchanged; `D3D_PRIMITIVE_TOPOLOGY_RECTLIST` (17) is a triangle list,
/// each rectangle's three corners one input triangle of the pipeline's
/// rectangle stage. The other console extensions are named refusals:
/// `list-topology-lineloop-unported` (18), `list-topology-quadlist-unported`
/// (19), `list-topology-unknown` (anything else, the 2D copy/fill lists 22..26
/// included).
pub fn host_primitive_topology(console: u32) -> std::result::Result<i32, &'static str> {
    match console {
        0..=5 | 10..=13 | 33..=64 => Ok(console as i32),
        17 => Ok(4),
        18 => Err("list-topology-lineloop-unported"),
        19 => Err("list-topology-quadlist-unported"),
        _ => Err("list-topology-unknown"),
    }
}

/// `D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE`.
const TOPOLOGY_TYPE_TRIANGLE: u32 = 3;

/// Console type word to field. A number outside this table is not the 0x2B0
/// layout.
fn kind_of(kind: u32) -> Option<Kind> {
    Some(match kind {
        0 => Kind::RootSignature,
        1 => Kind::Stage(ShaderStage::Vertex, "vertex"),
        2 => Kind::Stage(ShaderStage::Pixel, "pixel"),
        3 => Kind::Stage(ShaderStage::Domain, "domain"),
        4 => Kind::Stage(ShaderStage::Hull, "hull"),
        5 => Kind::Stage(ShaderStage::Geometry, "geometry"),
        8 => Kind::Blend,
        9 => Kind::SampleMask,
        10 => Kind::Rasterizer,
        12 => Kind::InputLayout,
        14 => Kind::Topology,
        15 => Kind::RenderTargetFormats,
        16 => Kind::DsvFormat,
        17 => Kind::SampleDesc,
        21 => Kind::DepthStencil1,
        // Amplification has no host counterpart: the emitter has no
        // amplification stage, so the refusal is final rather than a handling
        // gap.
        23 => Kind::Unported("amplification-shader-unported"),
        // A mesh stage is a supported shape: `enginehook_decompiler::engine`
        // builds host DXIL for it (`ShaderStage::Mesh`).
        24 => Kind::Stage(ShaderStage::Mesh, "mesh"),
        _ => return None,
    })
}

/// Decodes the console `0x2B0` graphics stream once.
///
/// The walk is by the type word at each subobject's measured offset; a stream
/// whose length is not `0x2B0`, whose subobject sits at another offset, whose
/// number is unknown or repeated, or that ends before a subobject's fields is a
/// named refusal (`stream-truncated`, `stream-oversize`, `subobject-misplaced`,
/// `subobject-unknown`, `subobject-duplicate`, `subobject-missing`).
///
/// The stream's pointer fields name console memory, not bytes inside the
/// stream: the stage bytecode, the input layout and the root signature. The
/// adapter reads those at the same seam — it knows each pointer's meaning from
/// the subobject it found — and passes them once as `stages` (per
/// [`ShaderStage`]), `input_layout` and `root_signature` (the serialized blob
/// the pointer names). The decode then proves the layout against the stream's
/// own count: a stage the stream names but the adapter did not resolve is
/// `shader-unresolved`, a size that disagrees is `shader-size-mismatch`, and an
/// element count that disagrees is `input-layout-count`. Nothing is
/// dereferenced here.
pub fn decode_graphics_stream<'a>(
    stream: &'a [u8],
    stages: &'a [(ShaderStage, &'a [u8])],
    input_layout: &'a [InputElement<'a>],
) -> std::result::Result<GraphicsStream<'a>, PipelineRefusal> {
    use PipelineRefusal::*;

    if stream.len() != GRAPHICS_STREAM_BYTES {
        return Err(Stream(if stream.len() < GRAPHICS_STREAM_BYTES {
            "stream-truncated"
        } else {
            "stream-oversize"
        }));
    }

    let mut root_pointer = 0u64;
    let mut stage_sizes = [0u64; 5];
    let mut layout_pointer = 0u64;
    let mut layout_count = 0u32;
    let mut seen = [false; 25];
    let mut blend: Option<&[u8]> = None;
    let mut sample_mask = None;
    let mut rasterizer = None;
    let mut depth_stencil = None;
    let mut sample_desc = None;
    let mut topology = None;
    let mut rect_list = false;
    let mut formats = None;
    let mut dsv = None;

    let mut at = 0usize;
    while at < GRAPHICS_STREAM_BYTES {
        if GRAPHICS_STREAM_BYTES - at < 4 {
            return Err(Stream("stream-truncated"));
        }
        let kind = read_u32(stream, at);
        // The name a number carries wins over its size: a console-only number
        // is refused by name without assuming a placement or a length for it.
        let Some(field) = kind_of(kind) else {
            return Err(Subobject(kind));
        };
        if let Kind::Unported(shape) = field {
            return Err(Stream(shape));
        }
        let Some(size) = subobject_size(kind) else {
            return Err(Stream("subobject-unknown"));
        };
        if seen[kind as usize] {
            return Err(Stream("subobject-duplicate"));
        }
        seen[kind as usize] = true;
        let end = at
            .checked_add(size)
            .filter(|end| *end <= GRAPHICS_STREAM_BYTES)
            .ok_or(Stream("stream-truncated"))?;
        let fields = fields(kind).ok_or(Stream("subobject-unknown"))?;
        if fields.base != at {
            return Err(Stream("subobject-misplaced"));
        }
        let word = |offset: usize| -> std::result::Result<u32, PipelineRefusal> {
            offset
                .checked_add(4)
                .filter(|end| *end <= GRAPHICS_STREAM_BYTES)
                .map(|_| read_u32(stream, offset))
                .ok_or(Stream("stream-truncated"))
        };
        let pointer = |offset: usize| -> std::result::Result<u64, PipelineRefusal> {
            offset
                .checked_add(8)
                .filter(|end| *end <= GRAPHICS_STREAM_BYTES)
                .map(|_| read_u64(stream, offset))
                .ok_or(Stream("stream-truncated"))
        };
        let data = |offset: usize, len: usize| -> std::result::Result<&'a [u8], PipelineRefusal> {
            offset
                .checked_add(len)
                .filter(|end| *end <= GRAPHICS_STREAM_BYTES)
                .map(|_| &stream[offset..offset + len])
                .ok_or(Stream("stream-truncated"))
        };
        // The subobject must cover every field the map places for it.
        let within = |offset: usize, len: usize| offset + len <= end;
        match field {
            Kind::RootSignature => {
                let offset = fields.pointer.ok_or(Stream("subobject-unknown"))?;
                if !within(offset, 8) {
                    return Err(Stream("stream-truncated"));
                }
                root_pointer = pointer(offset)?;
            }
            Kind::Stage(stage, _name) => {
                let (pointer_at, count_at) = match (fields.pointer, fields.count) {
                    (Some(pointer_at), Some(count_at)) => (pointer_at, count_at),
                    _ => return Err(Stream("subobject-unknown")),
                };
                if !within(count_at, 8) {
                    return Err(Stream("stream-truncated"));
                }
                stage_sizes[stage_slot(stage)] = pointer(count_at)?;
                // The pointer is read too, so a stage with a null pointer and a
                // non-zero size is named rather than trusted.
                if !within(pointer_at, 8) {
                    return Err(Stream("stream-truncated"));
                }
                let stage_pointer = pointer(pointer_at)?;
                if stage_pointer == 0 && stage_sizes[stage_slot(stage)] != 0 {
                    return Err(Stage("shader-unresolved"));
                }
            }
            Kind::Unported(shape) => return Err(Stream(shape)),
            Kind::Blend => {
                let (offset, len) = fields.data.ok_or(Stream("subobject-unknown"))?;
                if !within(offset, len) {
                    return Err(Stream("stream-truncated"));
                }
                // The payload is the whole desktop `D3D12_BLEND_DESC`; it is
                // read whole, never truncated to an assumed prefix.
                blend = Some(data(offset, len)?);
            }
            Kind::SampleMask => {
                let offset = fields
                    .words
                    .first()
                    .copied()
                    .ok_or(Stream("subobject-unknown"))?;
                if !within(offset, 4) {
                    return Err(Stream("stream-truncated"));
                }
                sample_mask = Some(word(offset)?);
            }
            Kind::Rasterizer => {
                let (offset, len) = fields.data.ok_or(Stream("subobject-unknown"))?;
                if !within(offset, len) {
                    return Err(Stream("stream-truncated"));
                }
                let bytes: &[u8; 0x2C] = data(offset, len)?
                    .try_into()
                    .map_err(|_| Stream("stream-truncated"))?;
                rasterizer = Some(bytes);
            }
            Kind::DepthStencil1 => {
                let (offset, len) = fields.data.ok_or(Stream("subobject-unknown"))?;
                if !within(offset, len) {
                    return Err(Stream("stream-truncated"));
                }
                let bytes: &[u8; 0x38] = data(offset, len)?
                    .try_into()
                    .map_err(|_| Stream("stream-truncated"))?;
                depth_stencil = Some(bytes);
            }
            Kind::SampleDesc => {
                let [count_at, quality_at] = fields.words else {
                    return Err(Stream("subobject-unknown"));
                };
                if !within(*count_at, 4) || !within(*quality_at, 4) {
                    return Err(Stream("stream-truncated"));
                }
                sample_desc = Some((word(*count_at)?, word(*quality_at)?));
            }
            Kind::InputLayout => {
                let (pointer_at, count_at) = match (fields.pointer, fields.count) {
                    (Some(pointer_at), Some(count_at)) => (pointer_at, count_at),
                    _ => return Err(Stream("subobject-unknown")),
                };
                if !within(pointer_at, 8) || !within(count_at, 4) {
                    return Err(Stream("stream-truncated"));
                }
                layout_pointer = pointer(pointer_at)?;
                layout_count = word(count_at)?;
            }
            Kind::Topology => {
                let offset = fields
                    .words
                    .first()
                    .copied()
                    .ok_or(Stream("subobject-unknown"))?;
                if !within(offset, 4) {
                    return Err(Stream("stream-truncated"));
                }
                // D3D12 types 0..=4 pass. The console's own
                // `D3D12XBOX_PRIMITIVE_TOPOLOGY_TYPE_RECT` (19, rectangle
                // lists: three corners, the fourth made by the hardware) is
                // host triangles plus the plan's rectangle stage.
                let value = word(offset)?;
                topology = Some(match value {
                    0..=4 => value,
                    19 => {
                        rect_list = true;
                        TOPOLOGY_TYPE_TRIANGLE
                    }
                    _ => return Err(Stream("topology-unknown")),
                });
            }
            Kind::RenderTargetFormats => {
                let (offset, len) = fields.data.ok_or(Stream("subobject-unknown"))?;
                let count_at = fields.count.ok_or(Stream("subobject-unknown"))?;
                if !within(offset, len) || !within(count_at, 4) {
                    return Err(Stream("stream-truncated"));
                }
                let table = data(offset, len)?;
                let mut formats_at = [0u32; 8];
                for (slot, value) in formats_at.iter_mut().enumerate() {
                    *value = read_u32(table, slot * 4);
                }
                formats = Some((formats_at, word(count_at)?));
            }
            Kind::DsvFormat => {
                let offset = fields
                    .words
                    .first()
                    .copied()
                    .ok_or(Stream("subobject-unknown"))?;
                if !within(offset, 4) {
                    return Err(Stream("stream-truncated"));
                }
                dsv = Some(word(offset)?);
            }
        }
        at = end;
    }

    let (Some(blend), Some(sample_mask), Some(rasterizer), Some(depth_stencil)) =
        (blend, sample_mask, rasterizer, depth_stencil)
    else {
        return Err(Stream("subobject-missing"));
    };
    let (Some((count, quality)), Some(topology), Some((formats, target_count)), Some(dsv)) =
        (sample_desc, topology, formats, dsv)
    else {
        return Err(Stream("subobject-missing"));
    };
    let (count, quality) = sample::host_sample_desc(count, quality)?;

    if root_pointer == 0 {
        return Err(RootSignature("root-signature-missing"));
    }

    // Every stage the adapter resolved must be a stage the stream names, at the
    // size the stream names.
    let mut resolved = stages.to_vec();
    resolved.sort_by_key(|(stage, _)| stage_slot(*stage));
    for (stage, bytes) in &resolved {
        let slot = stage_slot(*stage);
        if stage_sizes[slot] == 0 {
            return Err(Stage("shader-stage-unlisted"));
        }
        if bytes.len() as u64 != stage_sizes[slot] {
            return Err(Stage("shader-size-mismatch"));
        }
    }
    // Every non-empty stream stage must be one the adapter resolved.
    let resolved_slots: Vec<usize> = resolved
        .iter()
        .map(|(stage, _)| stage_slot(*stage))
        .collect();
    for (slot, size) in stage_sizes.iter().enumerate() {
        if *size != 0 && !resolved_slots.contains(&slot) {
            return Err(Stage("shader-unresolved"));
        }
    }
    // A graphics stream names a vertex or a mesh stage (`stage_slot` gives
    // both slot 0, and the stream cannot carry both); a pixel stage is
    // optional because a depth-only pass writes no render target. The pixel
    // stage's presence against the render-target count is the plan's check,
    // which reads the count this decode carries.
    if !resolved_slots.contains(&stage_slot(ShaderStage::Vertex)) {
        return Err(Stage("graphics-stage-missing"));
    }
    if resolved
        .iter()
        .any(|(stage, _)| *stage == ShaderStage::Mesh)
        && resolved
            .iter()
            .any(|(stage, _)| *stage == ShaderStage::Geometry)
    {
        return Err(Stage("mesh-with-geometry"));
    }
    // The layout the adapter resolved must be the layout the stream names.
    if layout_count as usize != input_layout.len() {
        if layout_pointer == 0 {
            return Err(InputLayout("input-layout-missing"));
        }
        return Err(InputLayout("input-layout-count"));
    }

    let decoded_stages: Vec<StreamStage<'a>> = resolved
        .into_iter()
        .map(|(stage, bytes)| StreamStage { stage, bytes })
        .collect();

    Ok(GraphicsStream {
        root_pointer,
        stages: decoded_stages,
        input_layout: input_layout.to_vec(),
        blend_payload: blend,
        sample_mask,
        rasterizer,
        depth_stencil,
        sample_count: count,
        sample_quality: quality,
        topology,
        rect_list,
        render_target_formats: formats,
        num_render_targets: target_count,
        dsv_format: dsv,
    })
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn read_u64(bytes: &[u8], at: usize) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(word)
}

fn stage_slot(stage: ShaderStage) -> usize {
    match stage {
        ShaderStage::Vertex => 0,
        ShaderStage::Pixel => 1,
        ShaderStage::Geometry => 2,
        ShaderStage::Hull => 3,
        ShaderStage::Domain => 4,
        ShaderStage::Compute | ShaderStage::Mesh => 0,
    }
}

impl GraphicsStream<'_> {
    /// The stages as plan bytecode, each marked as the console container the
    /// translator takes.
    pub fn plan_stages(&self) -> Vec<ShaderBytecode<'_>> {
        self.stages
            .iter()
            .map(|stage| ShaderBytecode {
                stage: stage.stage,
                bytes: stage.bytes,
                // The seam's own fact: the 0x2B0 stage slots are the console's shader slots,
                // whatever bytes they happen to hold. The kind comes from the subobject that
                // carried the stage, never from its payload.
                container: ShaderContainer::Console,
            })
            .collect()
    }

    /// Maps the stream's format codes through the contract's one format table.
    ///
    /// An unknown code is `format-unknown`; nothing is clamped to a nearby
    /// format.
    pub fn host_formats(&self) -> std::result::Result<([u32; 8], u32), PipelineRefusal> {
        if self.num_render_targets > 8 {
            return Err(PipelineRefusal::Format("render-targets-out-of-range"));
        }
        let used = self.num_render_targets as usize;
        let mut mapped = [0u32; 8];
        for (slot, code) in self.render_target_formats.iter().enumerate() {
            if slot >= used {
                // A slot past the count is padding: a format there would be a
                // shape the plan cannot bind.
                if *code != 0 {
                    return Err(PipelineRefusal::Format("render-target-padding"));
                }
                continue;
            }
            // The engine widens the eight engine format bytes and sets the count to the
            // highest non-zero slot plus one, so a slot below the count may hold 0: no
            // target bound there. D3D12 takes `DXGI_FORMAT_UNKNOWN` inside
            // `NumRenderTargets` for exactly that (a null RTV slot), so 0 stays 0 and
            // never reaches the table.
            if *code == 0 {
                continue;
            }
            let host = host_format(*code).ok_or_else(|| unknown_format("render-target", slot, *code))?;
            // The format the build's targets of it are made in.
            mapped[slot] = crate::target_format::of(host);
        }
        // DXGI `UNKNOWN` (0) in the DSV field is the stream's own "no depth
        // target" value, identical on PC; the pipeline plan then refuses
        // depth/stencil state without a DSV (`depth-without-dsv`). Any other
        // code goes through the one format table.
        let dsv = if self.dsv_format == 0 {
            0
        } else {
            host_format(self.dsv_format)
                .ok_or_else(|| unknown_format("depth-stencil", 0, self.dsv_format))?
        };
        Ok((mapped, dsv))
    }
}

/// The unknown-format refusal, with the slot and code logged once. Failure
/// path only: nothing is formatted when every code maps.
#[cold]
fn unknown_format(kind: &'static str, slot: usize, code: u32) -> PipelineRefusal {
    enginehook_telemetry::once! {
        tracing::error!(
            seam = "console/device",
            shape = "format-unknown",
            kind,
            slot,
            code,
            code_hex = format_args!("{code:#x}").to_string(),
            "console pipeline stream: format code has no host row"
        );
    }
    PipelineRefusal::Format("format-unknown")
}

/// The compressed console shader record's magic, as a decoding fact.
///
/// The decoder reports the magic it read in the stream's stage slot so a
/// report can name the container shape; it never uses it to choose a case.
pub const fn console_record_magic() -> u16 {
    CONSOLE_SHADER_MAGIC
}

mod sample;

#[cfg(test)]
mod tests;
