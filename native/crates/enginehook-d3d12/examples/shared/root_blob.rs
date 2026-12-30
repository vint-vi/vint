//! The title's compact root signatures and the containers that carry them,
//! read offline (dev tools only).
//!
//! Header: `u8` parameter count, `u16` flags, two bytes unread, `u8` static
//! sampler count. Every parameter has visibility ALL. The parameter's type is
//! `b0 & 3`:
//!
//! - **0, descriptor table**: register space `(b0 >> 2) & 3` (`bextr 0x202`),
//!   range count `(b0 >> 4) | b1 << 4`; then four groups in range-type order
//!   SRV, UAV, CBV, sampler. A group is one byte `h`; when `h != 0` a second
//!   byte follows, the group's count is `(h >> 4) | b << 4` and its registers
//!   follow as `count` MSB-first fields of `(h & 0xF) + 3` bits, the last
//!   byte's spare bits unused. Every range is one descriptor, flags
//!   `DESCRIPTORS_VOLATILE`, offset `APPEND`.
//! - **1, 32-bit constants**: `Num32BitValues = (b0 >> 2) & 0x1F`,
//!   register `(b0 >> 7) | b1 << 1`, space 0; two bytes.
//! - **2, root SRV / 3, root UAV**: register `(b0 >> 6) | b1 << 2`, space
//!   `(b0 >> 4) & 3`, flags 0; two bytes.
//!
//! A static sampler: `u16` filter; address U/V the nibbles of byte 2; address
//! W the low nibble of byte 3, comparison its high nibble; max anisotropy
//! `b4 & 0x1F`, border colour `b4 >> 5`; then mip LOD bias, min LOD and max
//! LOD, each one byte `v` read as `v * 0.125 - 3.0`, or `0xFF` and an `f32`;
//! then register `b & 0x3F`, space `b >> 6`.
//!
//! The build breaks (`int 3`) unless the decode ends at most 3 bytes before
//! the end it was given; the census refuses the same.

use super::{Container, FourCC};
use windows::Win32::Graphics::Direct3D12::*;

/// The decoded signature, in the form the title hands the serializer.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Decoded {
    pub flags: u16,
    pub params: Vec<Param>,
    pub samplers: Vec<D3D12_STATIC_SAMPLER_DESC>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    /// `(range type, register)` per range, and the register space.
    Table { space: u32, count_field: u32, ranges: Vec<(i32, u32)> },
    Constants { register: u32, words: u32 },
    Srv { register: u32, space: u32 },
    Uav { register: u32, space: u32 },
}

impl Param {
    /// The DWORDs the parameter costs in a D3D12 root signature.
    pub fn cost(&self) -> u32 {
        match self {
            Param::Table { .. } => 1,
            Param::Constants { words, .. } => *words,
            Param::Srv { .. } | Param::Uav { .. } => 2,
        }
    }
}

/// Why a compact blob does not decode the way the title's build reads it.
#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    Truncated,
    /// The decode ended this many bytes before the end (the build's `int 3`).
    Trailing(usize),
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, DecodeError> {
        let b = *self.data.get(self.at).ok_or(DecodeError::Truncated)?;
        self.at += 1;
        Ok(b)
    }

    fn f32(&mut self) -> Result<f32, DecodeError> {
        let b = self.data.get(self.at..self.at + 4).ok_or(DecodeError::Truncated)?;
        self.at += 4;
        Ok(f32::from_le_bytes(b.try_into().unwrap()))
    }

    /// A LOD byte: `v * 0.125 - 3.0`, or `0xFF` and an `f32`.
    fn lod(&mut self) -> Result<f32, DecodeError> {
        match self.byte()? {
            0xFF => self.f32(),
            v => Ok(f32::from(v).mul_add(0.125, -3.0)),
        }
    }

    /// One range group: its registers, MSB-first fields.
    fn group(&mut self) -> Result<Vec<u32>, DecodeError> {
        let h = self.byte()?;
        if h == 0 {
            return Ok(Vec::new());
        }
        let count = u32::from(h >> 4) | u32::from(self.byte()?) << 4;
        let width = u32::from(h & 0xF) + 3;
        let (mut have, mut bits) = (0u32, 0u32);
        let mut out = Vec::with_capacity(count as usize);
        for _ in 0..count {
            while have < width {
                bits |= u32::from(self.byte()?) << (24 - have);
                have += 8;
            }
            out.push(bits >> (32 - width));
            bits = bits.checked_shl(width).unwrap_or(0);
            have -= width;
        }
        Ok(out)
    }
}

/// Decodes the compact blob (`PRIV` data from byte 2 to the part's end).
pub fn decode(blob: &[u8]) -> Result<Decoded, DecodeError> {
    let mut r = Reader { data: blob, at: 0 };
    let count = r.byte()?;
    let flags = u16::from_le_bytes([r.byte()?, r.byte()?]);
    r.byte()?;
    r.byte()?;
    let sampler_count = r.byte()?;
    let mut params = Vec::with_capacity(usize::from(count));
    for _ in 0..count {
        let b0 = r.byte()?;
        let b1 = u32::from(r.byte()?);
        let b0w = u32::from(b0);
        params.push(match b0 & 3 {
            0 => {
                let space = (b0w >> 2) & 3;
                let count_field = (b0w >> 4) | b1 << 4;
                let mut ranges = Vec::new();
                for kind in 0..4 {
                    ranges.extend(r.group()?.into_iter().map(|reg| (kind, reg)));
                }
                Param::Table { space, count_field, ranges }
            }
            1 => Param::Constants { register: (b0w >> 7) | b1 << 1, words: (b0w >> 2) & 0x1F },
            2 => Param::Srv { register: (b0w >> 6) | b1 << 2, space: (b0w >> 4) & 3 },
            _ => Param::Uav { register: (b0w >> 6) | b1 << 2, space: (b0w >> 4) & 3 },
        });
    }
    let mut samplers = Vec::with_capacity(usize::from(sampler_count));
    for _ in 0..sampler_count {
        let filter = u16::from_le_bytes([r.byte()?, r.byte()?]);
        let (b2, b3, b4) = (r.byte()?, r.byte()?, r.byte()?);
        let bias = r.lod()?;
        let min = r.lod()?;
        let max = r.lod()?;
        let reg = r.byte()?;
        samplers.push(D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER(i32::from(filter)),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(i32::from(b2 & 0xF)),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(i32::from(b2 >> 4)),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(i32::from(b3 & 0xF)),
            MipLODBias: bias,
            MaxAnisotropy: u32::from(b4 & 0x1F),
            ComparisonFunc: D3D12_COMPARISON_FUNC(i32::from(b3 >> 4)),
            BorderColor: D3D12_STATIC_BORDER_COLOR(i32::from(b4 >> 5)),
            MinLOD: min,
            MaxLOD: max,
            ShaderRegister: u32::from(reg & 0x3F),
            RegisterSpace: u32::from(reg >> 6),
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        });
    }
    let left = blob.len() - r.at;
    if left > 3 {
        return Err(DecodeError::Trailing(left));
    }
    Ok(Decoded { flags, params, samplers })
}

/// Serializes `d` the way the build does (version 1.1).
pub fn serialize(d: &Decoded) -> super::Result<Vec<u8>> {
    let ranges: Vec<Vec<D3D12_DESCRIPTOR_RANGE1>> = d
        .params
        .iter()
        .map(|p| match p {
            Param::Table { space, ranges, .. } => ranges
                .iter()
                .map(|&(kind, reg)| D3D12_DESCRIPTOR_RANGE1 {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE(kind),
                    NumDescriptors: 1,
                    BaseShaderRegister: reg,
                    RegisterSpace: *space,
                    Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE,
                    OffsetInDescriptorsFromTableStart: u32::MAX,
                })
                .collect(),
            _ => Vec::new(),
        })
        .collect();
    let params: Vec<D3D12_ROOT_PARAMETER1> = d
        .params
        .iter()
        .zip(&ranges)
        .map(|(p, r)| {
            let descriptor = |register: u32, space: u32| D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: register, RegisterSpace: space, Flags: D3D12_ROOT_DESCRIPTOR_FLAGS(0) },
            };
            let (ty, body) = match p {
                Param::Table { .. } => (
                    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    D3D12_ROOT_PARAMETER1_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                            NumDescriptorRanges: r.len() as u32,
                            pDescriptorRanges: if r.is_empty() { std::ptr::null() } else { r.as_ptr() },
                        },
                    },
                ),
                Param::Constants { register, words } => (
                    D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    D3D12_ROOT_PARAMETER1_0 {
                        Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: *register, RegisterSpace: 0, Num32BitValues: *words },
                    },
                ),
                Param::Srv { register, space } => (D3D12_ROOT_PARAMETER_TYPE_SRV, descriptor(*register, *space)),
                Param::Uav { register, space } => (D3D12_ROOT_PARAMETER_TYPE_UAV, descriptor(*register, *space)),
            };
            D3D12_ROOT_PARAMETER1 { ParameterType: ty, Anonymous: body, ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL }
        })
        .collect();
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: if params.is_empty() { std::ptr::null() } else { params.as_ptr() },
                NumStaticSamplers: d.samplers.len() as u32,
                pStaticSamplers: if d.samplers.is_empty() { std::ptr::null() } else { d.samplers.as_ptr() },
                Flags: D3D12_ROOT_SIGNATURE_FLAGS(i32::from(d.flags)),
            },
        },
    };
    super::serialize_versioned_root_signature(&desc)
}

/// Every `DXBC` container in `data`: the zlib records the preload unpacks
/// (marker `E7 DC 0D 00`) and the
/// whole containers stored raw.
pub fn containers(data: &[u8]) -> Vec<Vec<u8>> {
    const MARKER: [u8; 4] = 0x000D_DCE7_u32.to_le_bytes();
    let mut out: Vec<Vec<u8>> = memchr::memmem::find_iter(data, &MARKER)
        .filter_map(|at| unpack_record(data, at))
        .filter(|c| c.starts_with(b"DXBC"))
        .collect();
    out.extend(memchr::memmem::find_iter(data, b"DXBC").filter_map(|at| {
        let tail = &data[at..];
        let size = u32::from_le_bytes(tail.get(0x18..0x1C)?.try_into().ok()?) as usize;
        (size >= 0x20 && size <= tail.len() && Container::parse(&tail[..size]).is_some()).then(|| tail[..size].to_vec())
    }));
    out
}

/// One zlib record: `u32 n` before the marker, `n` again after it, the
/// unpacked size, then `n - 12` packed bytes.
fn unpack_record(file: &[u8], at: usize) -> Option<Vec<u8>> {
    let u32_at = |o: usize| file.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let n = u32_at(at.checked_sub(4)?)? as usize;
    let unpacked = u32_at(at + 8)? as usize;
    if u32_at(at + 4)? as usize != n || n < 12 || unpacked > 64 << 20 {
        return None;
    }
    unpack(file.get(at..at.checked_add(n)?)?)
}

/// The container of one packed record (`E7 DC 0D 00`, its length, the
/// unpacked size, the packed bytes).
pub fn unpack(record: &[u8]) -> Option<Vec<u8>> {
    let unpacked = u32::from_le_bytes(record.get(8..12)?.try_into().ok()?) as usize;
    let packed = record.get(12..)?;
    // Raw deflate, inflated to its exact size (as the preload does).
    let mut state = zlib_rs::Inflate::new(false, 15);
    let mut out = vec![0u8; unpacked];
    let status = state.decompress(packed, &mut out, zlib_rs::InflateFlush::Finish).ok()?;
    (status == zlib_rs::Status::StreamEnd && state.total_out() as usize == unpacked).then_some(out)
}

/// The compact blob the build reads, or `None` without the part.
pub fn compact(container: &[u8]) -> Option<Vec<u8>> {
    let c = Container::parse(container)?;
    let part = c.parts.iter().find(|p| p.fourcc == FourCC(*b"PRIV"))?;
    match part.data {
        [0xDC, 0xE2, rest @ ..] => Some(rest.to_vec()),
        _ => None,
    }
}
