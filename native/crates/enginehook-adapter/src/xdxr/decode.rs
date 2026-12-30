//! Decoders of the engine records the builder exports receive. Each reads one
//! fixed-layout record once (below) and answers the portable plan or a named
//! refusal. No pointer is followed here: the caller hands over the bytes.

use enginehook_contract::accel::{
    ACCEL_BUILD_FLAGS, ACCEL_FLAG_PERFORM_UPDATE, ACCEL_FLAG_PREFER_FAST_BUILD,
    ACCEL_FLAG_PREFER_FAST_TRACE, AccelAabbs, AccelDecode, AccelGeometry, AccelGeometryFlags,
    AccelIndex, AccelPacked, AccelQuantized, AccelTriangles,
};
use enginehook_contract::refusal::Refusal;

/// `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS` (PC layout).
pub const INPUTS_BYTES: usize = 24;
/// `D3D12_RAYTRACING_GEOMETRY_DESC` (PC layout): the record the engine writes
/// at prebuild record `+0x40`, 56 bytes apart.
pub const GEOMETRY_BYTES: usize = 56;
pub const BATCHED_DESC2_BYTES: usize = 0x50;
/// The title batches at most 16 entries per call.
pub const MAX_BATCH: u32 = 16;
/// The title's own geometry/instance count mask (`& 0x3FFFFFF`).
pub const MAX_DESCS: u32 = 0x3FF_FFFF;

pub const INPUTS_TYPE: Refusal = Refusal::new("xdxr-inputs-type-unknown");
pub const INPUTS_LAYOUT: Refusal = Refusal::new("xdxr-inputs-layout-unported");
pub const INPUTS_COUNT: Refusal = Refusal::new("xdxr-inputs-count");
pub const INPUTS_DESCS_NULL: Refusal = Refusal::new("xdxr-geometry-descs-null");
pub const BUILD_FLAGS: Refusal = Refusal::new("xdxr-build-flags-unknown");
pub const GEOMETRY_KIND: Refusal = Refusal::new("xdxr-geometry-kind-unknown");
pub const GEOMETRY_FLAGS: Refusal = Refusal::new("xdxr-geometry-flags-unknown");
pub const GEOMETRY_TRANSFORM: Refusal = Refusal::new("xdxr-geometry-transform-outside-record");
pub const STRIDE_FLAGS: Refusal = Refusal::new("xdxr-geometry-stride-flags");
pub const INDEX_FORMAT: Refusal = Refusal::new("xdxr-index-format-unknown");
pub const INDEX_NULL: Refusal = Refusal::new("xdxr-index-buffer-null");
pub const VERTEX_FORMAT: Refusal = Refusal::new("xdxr-vertex-format-unknown");
/// A build whose positions a hit could not be read back from: the programs
/// know a quantized position by its 8-byte stride and read any other as
/// float3.
pub const VERTEX_LAYOUT: Refusal = Refusal::new("xdxr-vertex-layout-unported");
pub const QUANTIZED_HEADER: Refusal = Refusal::new("xdxr-vertex-quantized-header");
pub const PACKED_COUNT: Refusal = Refusal::new("xdxr-index-packed-count");
pub const POSTBUILD_COUNT: Refusal = Refusal::new("xdxr-build-postbuild-count");
pub const POSTBUILD_NULL: Refusal = Refusal::new("xdxr-build-postbuild-null");
pub const POSTBUILD_UPDATE: Refusal = Refusal::new("xdxr-build-postbuild-update");
pub const POSTBUILD_KIND: Refusal = Refusal::new("xdxr-build-postbuild-kind-unported");
pub const STREAM_DESC: Refusal = Refusal::new("xdxr-build-stream-desc");
pub const UPDATE_SOURCE: Refusal = Refusal::new("xdxr-build-update-source");
/// A batch whose entries are not all of one level. The seam records a
/// batch's entries back to back with no barrier, so a TLAS after a BLAS of
/// the same batch would race its read of that BLAS on PC.
pub const MIXED_LEVELS: Refusal = Refusal::new("xdxr-build-mixed-levels");

/// Checks that entry `next` of a batched build has the level of the batch's
/// first entry. The title never mixes them.
pub fn same_level(first: Level, next: Level) -> Result<(), Refusal> {
    match (first, next) {
        (Level::Bottom { .. }, Level::Bottom { .. }) | (Level::Top { .. }, Level::Top { .. }) => Ok(()),
        _ => Err(MIXED_LEVELS),
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes"))
}

/// The inputs header, before its descriptors are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Bottom { records: u64, count: u32 },
    Top { instance_descs: u64, count: u32 },
}

/// Flags are the PC bits: the title writes `{8, 0, 4, 0}[mode]` (FAST_BUILD,
/// none, FAST_TRACE, none), `| 1` for ALLOW_UPDATE, `| 2` for
/// ALLOW_COMPACTION, and the build adds `0x20` PERFORM_UPDATE. FAST_TRACE
/// together with FAST_BUILD (never written by the title) keeps FAST_TRACE.
pub fn inputs(bytes: &[u8; INPUTS_BYTES]) -> Result<(Level, u32), Refusal> {
    let kind = u32_at(bytes, 0);
    let mut flags = u32_at(bytes, 4);
    let count = u32_at(bytes, 8);
    let layout = u32_at(bytes, 0xC);
    let descs = u64_at(bytes, 0x10);
    if flags & !ACCEL_BUILD_FLAGS != 0 {
        return Err(BUILD_FLAGS);
    }
    if flags & ACCEL_FLAG_PREFER_FAST_TRACE != 0 {
        flags &= !ACCEL_FLAG_PREFER_FAST_BUILD;
    }
    if layout != 0 {
        return Err(INPUTS_LAYOUT);
    }
    if count > MAX_DESCS {
        return Err(INPUTS_COUNT);
    }
    let level = match kind {
        0 => Level::Top {
            instance_descs: descs,
            count,
        },
        1 => {
            if count > 0 && descs == 0 {
                return Err(INPUTS_DESCS_NULL);
            }
            Level::Bottom {
                records: descs,
                count,
            }
        }
        _ => return Err(INPUTS_TYPE),
    };
    Ok((level, flags))
}

/// The PC index formats the title writes: R16_UINT (0x39) and R32_UINT (0x2A).
const R16_UINT: u32 = 0x39;
const R32_UINT: u32 = 0x2A;
/// `DXGI_FORMAT_R16_TYPELESS`: the title's meshlet-packed index source. The
/// writers store it at record byte 25 when the geometry has a meshlet object
/// (`geometry+0x40`). The console builder gives it index mode 4 (`0x40000`)
/// and its program `LoadTriangles` reads, from `IB & ~3` alone: header dwords
/// h0, h1; triangles at `12 + 16 * (h0 & 0x1FFFF)`, one u32 each (three 7-bit
/// local indices at bits 0/7/14, meshlet at 21..31); meshlet records at
/// `12 + 16 * m`, vertex list offset `(r1 & 0xFFFF) | (r0 << 2 & 0x10000)`;
/// the u16 vertex list at `triangles + 4 * h1`. The same layout as the title's
/// CPU reader (meshlet count `P+8 & 0x7FFF`, triangle count
/// `P+0xA & 0x7FFFFF`). Decoded on the GPU before the build into `R16_UINT`
/// indices ([`AccelPacked`]).
const PACKED_INDEX: u32 = 0x35;
/// The thirteen DXR vertex formats the builder's validator accepts, which are
/// D3D12's own list.
const VERTEX_FORMATS: [u32; 13] = [16, 6, 34, 10, 37, 13, 11, 35, 24, 28, 49, 31, 51];
/// Code 0x10 is the title's quantized position, not R32G32_FLOAT: the writer
/// copies the vertex declaration's position format (decl `+0x104`), the title
/// classifies decl format 0x10 as class 5, and the console builder gives it
/// format code 0, which `LoadTriangles` reads as two dwords per vertex:
/// `x = d0 >> 8`, `y = (d1 & 0xFFFF) << 8 | d0 & 0xFF`, `z = d1 >> 16`, then
/// `bias + scale * q` with bias/selector/scale the dwords `+0x60..+0x7C` of
/// the 128 bytes before the vertices (root argument 7 = `VB - 128`); the
/// selector reorders the axes (0: zyx, 1: yzx, else xyz; the CPU reader's
/// table holds the same shuffles). The title's own CPU reader reads the same
/// block at the vertex buffer's data `+0x60`. Decoded on the GPU into
/// `R32G32B32_FLOAT`.
const QUANTIZED_POSITION: u32 = 0x10;
/// `DXGI_FORMAT_R32G32B32_FLOAT` and its stride: the decoded positions.
const FLOAT3: u32 = 6;
const FLOAT3_STRIDE: u64 = 12;
/// The quantized header block sits this far before vertex 0.
const QUANTIZED_HEADER_BYTES: u64 = 128;

/// One decoded geometry record: the plan geometry, with the CPU address of
/// its 3x4 transform when the record names one (the caller reads the matrix
/// after [`transform_slot`] proved the address).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decoded {
    pub geometry: AccelGeometry,
    pub transform: Option<u64>,
}

/// The title's transform area of a geometry array. A transform address outside that
/// area, or not on a 48-byte step of it, is `xdxr-geometry-transform-outside-record`.
pub fn transform_slot(records: u64, count: u32, address: u64) -> Result<(), Refusal> {
    let end = records
        .checked_add(GEOMETRY_BYTES as u64 * u64::from(count))
        .and_then(|end| end.checked_add(15))
        .ok_or(GEOMETRY_TRANSFORM)?;
    let start = end & !15;
    let offset = address.checked_sub(start).ok_or(GEOMETRY_TRANSFORM)?;
    if offset % TRANSFORM_BYTES as u64 != 0 || offset / TRANSFORM_BYTES as u64 >= u64::from(count) {
        return Err(GEOMETRY_TRANSFORM);
    }
    Ok(())
}

/// The bytes of one title transform: the engine writes the PC 3x4 row-major
/// matrix (rows `[m0 m4 m8 m12]`, `[m1 m5 m9 m13]`, `[m2 m6 m10 m14]` of the
/// source's column-major 4x4 at source `+40`), the layout
/// `D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC::Transform3x4` names.
pub const TRANSFORM_BYTES: usize = 48;

/// The 12 floats of one title transform.
pub fn transform(bytes: &[u8; TRANSFORM_BYTES]) -> [f32; 12] {
    let mut matrix = [0f32; 12];
    for (value, raw) in matrix.iter_mut().zip(bytes.chunks_exact(4)) {
        *value = f32::from_le_bytes(raw.try_into().expect("4 bytes"));
    }
    matrix
}

/// Which builder export reads a geometry record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Export {
    /// `GetRaytracingAccelerationStructurePrebuildInfo`: sizes only.
    Prebuild,
    /// `BuildRaytracingAccelerationStructureBatched2X`: reads the vertices.
    Build,
}

/// The PC vertex stride of a triangles record's `+0x30` for `export`.
///
/// The two writers of the record fill the word differently:
/// - `src word26 & 0x7FFF | (src byte0 bit 2) << 15` (`movzx ecx, cx` keeps
///   one bit). Its record feeds the prebuild and every build.
/// - The raw source u16, bit 15 included.
///
/// The console prebuild never reads the stride. So a prebuild takes the low 15
/// bits, the stride both writers agree on, and ignores bit 15. Bits 16 and up
/// are written by neither (both store a zero-extended u16):
/// `xdxr-geometry-stride-flags`.
///
/// `LoadTriangles` reads the stride as `word & 0x7FFF`, the code as
/// `word >> 16`, and bit 15 only in index mode 4, as "swap the triangle's
/// first and third index". So a build answers the low 15 bits and the flag;
/// bits 16 and up would change the format code: `xdxr-geometry-stride-flags`.
pub fn stride(word: u64, export: Export) -> Result<(u64, bool), Refusal> {
    match export {
        Export::Prebuild if word >> 16 == 0 => Ok((word & 0x7FFF, false)),
        Export::Build if word >> 16 == 0 => Ok((word & 0x7FFF, word & 0x8000 != 0)),
        _ => Err(STRIDE_FLAGS),
    }
}

/// Whether the programs read a hit's positions back as the build does
/// (`acceleration::hit_record`): every asset of the title is one of
/// the two, float3 12 bytes apart or quantized 8 bytes apart.
fn readable_positions(format: u32, stride: u64) -> bool {
    use enginehook_d3d12::acceleration::hit_record::QUANTIZED_STRIDE;
    match format {
        FLOAT3 => stride >= FLOAT3_STRIDE,
        QUANTIZED_POSITION => stride == u64::from(QUANTIZED_STRIDE),
        _ => false,
    }
}

/// Decodes one 56-byte geometry record (triangles arm): `+0` Type (0
/// triangles, 1 AABBs), `+4` Flags (`(src & 2) != 0` = OPAQUE), `+8`
/// Transform3x4: 0, or the CPU address of the PC 3x4 matrix the title copied
/// into the record's own transform area when the source's `+40` names one
/// ([`transform_slot`]), `+0x10` IndexFormat, `+0x14` VertexFormat, `+0x18`
/// IndexCount, `+0x1C` VertexCount, `+0x20` IndexBuffer, `+0x28` VertexBuffer,
/// `+0x30` stride (see [`stride`]). AABB arm: `+8` AABBCount, `+0x10` address,
/// `+0x18` stride.
pub fn geometry(bytes: &[u8; GEOMETRY_BYTES], export: Export) -> Result<Decoded, Refusal> {
    let kind = u32_at(bytes, 0);
    let raw_flags = u32_at(bytes, 4);
    if raw_flags & !3 != 0 {
        return Err(GEOMETRY_FLAGS);
    }
    let flags = AccelGeometryFlags {
        opaque: raw_flags & 1 != 0,
        no_duplicate_any_hit: raw_flags & 2 != 0,
    };
    match kind {
        0 => {
            let transform = match u64_at(bytes, 8) {
                0 => None,
                address => Some(address),
            };
            let index_format = u32_at(bytes, 0x10);
            let vertex_format = u32_at(bytes, 0x14);
            let index_count = u32_at(bytes, 0x18);
            let vertex_count = u32_at(bytes, 0x1C);
            let index_buffer = u64_at(bytes, 0x20);
            let vertex_buffer = u64_at(bytes, 0x28);
            let (stride, flip) = stride(u64_at(bytes, 0x30), export)?;
            if !VERTEX_FORMATS.contains(&vertex_format) {
                return Err(VERTEX_FORMAT);
            }
            let mut decode = AccelDecode::default();
            // No primitive (zero indices, or zero vertices without an index
            // buffer): DXR builds it as an empty geometry and reads no
            // vertex or index, so nothing is decoded and the title's own
            // addresses stay in place (backend `triangles_are_empty`).
            let empty = if index_format == 0 { vertex_count == 0 } else { index_count == 0 };
            let index = match index_format {
                0 => None,
                R16_UINT | R32_UINT | PACKED_INDEX => {
                    if index_buffer == 0 {
                        return Err(INDEX_NULL);
                    }
                    let mut buffer = index_buffer;
                    // The prebuild never reads the buffer.
                    if index_format == PACKED_INDEX && empty {
                        // Never read: the R16-aligned base `LoadTriangles` uses.
                        buffer = index_buffer & !3;
                    } else if index_format == PACKED_INDEX && export == Export::Build {
                        if index_count % 3 != 0 {
                            return Err(PACKED_COUNT);
                        }
                        // `LoadTriangles` reads from `IB & ~3` (root arg 6).
                        decode.indices = Some(AccelPacked { buffer: index_buffer & !3, flip });
                        buffer = 0;
                    }
                    Some(AccelIndex {
                        buffer,
                        format: if index_format == PACKED_INDEX { R16_UINT } else { index_format },
                        count: index_count,
                    })
                }
                _ => return Err(INDEX_FORMAT),
            };
            if export == Export::Build && !empty && !readable_positions(vertex_format, stride) {
                return Err(VERTEX_LAYOUT);
            }
            let (mut vertex_buffer, mut vertex_format, mut vertex_stride) =
                (vertex_buffer, vertex_format, stride);
            if vertex_format == QUANTIZED_POSITION {
                if export == Export::Build && !empty {
                    let header = vertex_buffer
                        .checked_sub(QUANTIZED_HEADER_BYTES)
                        .ok_or(QUANTIZED_HEADER)?;
                    decode.positions = Some(AccelQuantized {
                        vertices: vertex_buffer,
                        stride: stride as u32,
                        header,
                    });
                    vertex_buffer = 0;
                }
                vertex_format = FLOAT3;
                vertex_stride = FLOAT3_STRIDE;
            }
            Ok(Decoded {
                geometry: AccelGeometry::Triangles(AccelTriangles {
                    vertex_buffer,
                    vertex_stride,
                    vertex_count,
                    vertex_format,
                    index,
                    transform: None,
                    flags,
                    decode,
                }),
                transform,
            })
        }
        1 => Ok(Decoded {
            geometry: AccelGeometry::Aabbs(AccelAabbs {
                count: u64_at(bytes, 8),
                buffer: u64_at(bytes, 0x10),
                stride: u64_at(bytes, 0x18),
                flags,
            }),
            transform: None,
        }),
        _ => Err(GEOMETRY_KIND),
    }
}

/// The addresses of one batched entry, beside its inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub dest: u64,
    pub source: u64,
    pub scratch: u64,
    pub inputs: [u8; INPUTS_BYTES],
    /// The CPU address of the entry's one 16-byte postbuild descriptor (the
    /// title's stack array), read by [`postbuild`]; `None` without one.
    pub postbuild: Option<u64>,
}

/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC` (PC layout).
pub const POSTBUILD_BYTES: usize = 16;

/// Decodes the entry's postbuild descriptor: `+0` DestBuffer = the postbuild
/// record's GPU VA `+0x38` plus the entry's offset (the title reads `+0x18`,
/// the console UMA address; a site row makes it `+0x38`), `+8` InfoType = 0 (`mov dword [r10+rdx+8], 0`). Only
/// `COMPACTED_SIZE` (0) is written by the title: any other kind is
/// `xdxr-build-postbuild-kind-unported`. Answers the destination GPU VA
/// (its address rules are the backend's).
pub fn postbuild(bytes: &[u8; POSTBUILD_BYTES]) -> Result<u64, Refusal> {
    if u32_at(bytes, 8) != 0 {
        return Err(POSTBUILD_KIND);
    }
    Ok(u64_at(bytes, 0))
}

/// Decodes one 80-byte batched entry: `+0` Dest, `+8..+0x20` the PC inputs (`rec+0x28` 16 bytes and `rec+0x38`), `+0xC`
/// Flags `|= 0x20 * update`, `+0x20` Source (= Dest on update, else 0: an in-place refit), `+0x28` Scratch (256-aligned
/// steps), `+0x30` NumPostbuildInfoDescs, `+0x38` the postbuild array (16-byte descs on the title's stack,
/// [`postbuild`]), `+0x40` the 16-byte XDXR stream desc (zeroed by the title).
///
/// The title writes at most one postbuild descriptor per entry, only for a full build of inputs with `ALLOW_COMPACTION`
/// (`rec+0x2C & 2`, not an update): a count above 1
/// (`xdxr-build-postbuild-count`), a null array (`-null`) or a postbuild on
/// an update (`-update`) is a shape the title does not write.
pub fn batched_entry(bytes: &[u8; BATCHED_DESC2_BYTES]) -> Result<Entry, Refusal> {
    let dest = u64_at(bytes, 0);
    let source = u64_at(bytes, 0x20);
    let scratch = u64_at(bytes, 0x28);
    let postbuild = match (u32_at(bytes, 0x30), u64_at(bytes, 0x38)) {
        (0, _) => None,
        (1, 0) => return Err(POSTBUILD_NULL),
        (1, array) => Some(array),
        _ => return Err(POSTBUILD_COUNT),
    };
    if bytes[0x40..0x50].iter().any(|&b| b != 0) {
        return Err(STREAM_DESC);
    }
    let flags = u32_at(bytes, 0xC);
    let update = flags & ACCEL_FLAG_PERFORM_UPDATE != 0;
    if update && source != dest || !update && source != 0 {
        return Err(UPDATE_SOURCE);
    }
    if update && postbuild.is_some() {
        return Err(POSTBUILD_UPDATE);
    }
    let mut inputs = [0u8; INPUTS_BYTES];
    inputs.copy_from_slice(&bytes[8..0x20]);
    Ok(Entry {
        dest,
        source,
        scratch,
        inputs,
        postbuild,
    })
}

/// `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC` (PC layout): the
/// 48-byte entries the engine's batched rehydrate zeroes
/// and fills on its stack (`48 * k`).
pub const REHYDRATE_DESC_BYTES: usize = 0x30;

pub const REHYDRATE_SCRATCH: Refusal = Refusal::new("xdxr-rehydrate-scratch");
pub const REHYDRATE_SOURCE: Refusal = Refusal::new("xdxr-rehydrate-source-null");
pub const REHYDRATE_IN_PLACE: Refusal = Refusal::new("xdxr-rehydrate-dest-in-place");

/// One rehydrate entry: its destination beside the PC inputs it is built
/// from. The packed console bytes (`Source`) are never read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RehydrateEntry {
    pub dest: u64,
    pub inputs: [u8; INPUTS_BYTES],
}

/// Decodes one 48-byte rehydrate entry: `+0` Dest, `+8..+0x20` the PC inputs, `+0x20` Source
/// = the packed console structure (its address `+ off`, `off = [hdr+0x20] - [hdr+0x28]`,
/// 0x38 when that is negative), `+0x28` Scratch, left 0 by the title (the console builder
/// needs none).
///
/// The title's Dest is the same address. So the console rehydrates in place inside the
/// streamed asset's own bytes; on PC that is the asset's CPU memory (the page translation is
/// the identity), never a D3D12 acceleration-structure buffer, and its capacity is the
/// console size, not the native prebuild size. The site row `rt_rehydrate_dest_store_293695`
/// replaces that store with a booked native BLAS ([`super::rehydrate_dest`]); a Dest still
/// equal to the Source is `xdxr-rehydrate-dest-in-place`. A Scratch the title would have set
/// is `xdxr-rehydrate-scratch`; a null Source, `xdxr-rehydrate-source-null`.
pub fn rehydrate_entry(bytes: &[u8; REHYDRATE_DESC_BYTES]) -> Result<RehydrateEntry, Refusal> {
    let dest = u64_at(bytes, 0);
    let source = u64_at(bytes, 0x20);
    if u64_at(bytes, 0x28) != 0 {
        return Err(REHYDRATE_SCRATCH);
    }
    if source == 0 {
        return Err(REHYDRATE_SOURCE);
    }
    if dest == source {
        return Err(REHYDRATE_IN_PLACE);
    }
    let mut inputs = [0u8; INPUTS_BYTES];
    inputs.copy_from_slice(&bytes[8..0x20]);
    Ok(RehydrateEntry { dest, inputs })
}

pub const INSTANCE_FLAG_RANGE: Refusal = Refusal::new("xdxr-instance-flags-range");

/// The PC instance flags for the title's 5-bit instance flag word (`src+72 >> 59`).
///
/// Bits 0-3 are answered exactly as the title does. Bit 4 changes how the
/// console driver builds the TLAS, never which hit a ray reports, and D3D12
/// has no such flag: the PC driver chooses its own TLAS construction. Its
/// host answer is no flag.
pub const fn pc_instance_flags(console: u32) -> Result<u8, Refusal> {
    if console > 0x1F {
        return Err(INSTANCE_FLAG_RANGE);
    }
    let winding = if console & 4 != 0 {
        1
    } else if console & 8 != 0 {
        2
    } else {
        0
    };
    let opacity = if console & 1 != 0 {
        4
    } else if console & 2 != 0 {
        8
    } else {
        0
    };
    Ok(winding | opacity)
}
