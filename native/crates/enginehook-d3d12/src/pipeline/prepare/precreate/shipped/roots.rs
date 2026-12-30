//! A root signature of ours as the numbers of its parameters.
//!
//! The list keeps the bytes the runtime of the recording PC serialized. Another
//! runtime may write others for the same signature, and a record made on those
//! would be a pipeline no create asks for. So the shipped list says the parameters,
//! and the player's own runtime writes the bytes.

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::super::list::Root;
use super::format::{Reader, put};
use crate::pipeline::serialize_versioned_root_signature;

/// What a parameter is, in D3D12's numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    /// Register, space, words.
    Constants([u32; 3]),
    /// Type, register, space, flags.
    View([u32; 4]),
    /// Of each range: type, count, register, space, flags, offset.
    Table(Vec<[u32; 6]>),
}

/// A root signature of version 1.1 without static samplers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Plain {
    node_mask: u32,
    flags: u32,
    /// Each with who sees it.
    params: Vec<(u32, Kind)>,
}

const CONSTANTS: u32 = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS.0 as u32;
const TABLE: u32 = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE.0 as u32;

fn param(p: &D3D12_ROOT_PARAMETER1) -> Option<(u32, Kind)> {
    let kind = match p.ParameterType {
        D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => {
            // SAFETY: the type names the constants arm.
            let c = unsafe { p.Anonymous.Constants };
            Kind::Constants([c.ShaderRegister, c.RegisterSpace, c.Num32BitValues])
        }
        D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => {
            // SAFETY: the type names the table arm.
            let table = unsafe { p.Anonymous.DescriptorTable };
            let ranges = if table.NumDescriptorRanges == 0 {
                &[][..]
            } else {
                // SAFETY: the deserializer's array of `NumDescriptorRanges` entries.
                unsafe { std::slice::from_raw_parts(table.pDescriptorRanges, table.NumDescriptorRanges as usize) }
            };
            let of = |r: &D3D12_DESCRIPTOR_RANGE1| {
                [r.RangeType.0 as u32, r.NumDescriptors, r.BaseShaderRegister, r.RegisterSpace, r.Flags.0 as u32, r.OffsetInDescriptorsFromTableStart]
            };
            Kind::Table(ranges.iter().map(of).collect())
        }
        D3D12_ROOT_PARAMETER_TYPE_CBV | D3D12_ROOT_PARAMETER_TYPE_SRV | D3D12_ROOT_PARAMETER_TYPE_UAV => {
            // SAFETY: the type names the descriptor arm.
            let d = unsafe { p.Anonymous.Descriptor };
            Kind::View([p.ParameterType.0 as u32, d.ShaderRegister, d.RegisterSpace, d.Flags.0 as u32])
        }
        _ => return None,
    };
    Some((p.ShaderVisibility.0 as u32, kind))
}

fn deserialized(blob: &[u8]) -> Option<ID3D12VersionedRootSignatureDeserializer> {
    let mut out: Option<ID3D12VersionedRootSignatureDeserializer> = None;
    // SAFETY: the blob lives for the call; the out pointer is a local
    // `Option<Interface>` of the IID passed.
    unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            blob.as_ptr().cast(),
            blob.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            std::ptr::from_mut(&mut out).cast(),
        )
    }
    .ok()?;
    out
}

impl Plain {
    /// The numbers of `root`; `None` when they would not make its bytes again:
    /// it holds something they do not say.
    pub(super) fn of(root: &Root) -> Option<Self> {
        let deserializer = deserialized(&root.blob)?;
        // SAFETY: the description lives as long as the deserializer.
        let desc = unsafe { deserializer.GetRootSignatureDescAtVersion(D3D_ROOT_SIGNATURE_VERSION_1_1) }.ok()?;
        // SAFETY: version 1.1 makes `Desc_1_1` the live arm.
        let desc = unsafe { &(*desc).Anonymous.Desc_1_1 };
        let params = if desc.NumParameters == 0 {
            &[][..]
        } else {
            // SAFETY: the deserializer's array of `NumParameters` entries.
            unsafe { std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize) }
        };
        let params = params.iter().map(param).collect::<Option<_>>()?;
        let plain = Self { node_mask: root.node_mask, flags: desc.Flags.0 as u32, params };
        (plain.root()? == *root).then_some(plain)
    }

    /// The record of this signature, serialized by this PC's runtime.
    pub(super) fn root(&self) -> Option<Root> {
        let ranges: Vec<Vec<D3D12_DESCRIPTOR_RANGE1>> = self
            .params
            .iter()
            .map(|(_, kind)| match kind {
                Kind::Table(ranges) => ranges.iter().map(|r| range(*r)).collect(),
                _ => Vec::new(),
            })
            .collect();
        let params: Vec<D3D12_ROOT_PARAMETER1> = self
            .params
            .iter()
            .zip(&ranges)
            .map(|((visibility, kind), ranges)| {
                let (of, body) = match *kind {
                    Kind::Constants([register, space, words]) => {
                        let constants = D3D12_ROOT_CONSTANTS { ShaderRegister: register, RegisterSpace: space, Num32BitValues: words };
                        (CONSTANTS, D3D12_ROOT_PARAMETER1_0 { Constants: constants })
                    }
                    Kind::View([of, register, space, flags]) => {
                        let view = D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: register, RegisterSpace: space, Flags: D3D12_ROOT_DESCRIPTOR_FLAGS(flags as i32) };
                        (of, D3D12_ROOT_PARAMETER1_0 { Descriptor: view })
                    }
                    Kind::Table(_) => {
                        let table = D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: ranges.len() as u32, pDescriptorRanges: ranges.as_ptr() };
                        (TABLE, D3D12_ROOT_PARAMETER1_0 { DescriptorTable: table })
                    }
                };
                D3D12_ROOT_PARAMETER1 {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE(of as i32),
                    Anonymous: body,
                    ShaderVisibility: D3D12_SHADER_VISIBILITY(*visibility as i32),
                }
            })
            .collect();
        let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
            Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
            Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                    NumParameters: params.len() as u32,
                    pParameters: params.as_ptr(),
                    NumStaticSamplers: 0,
                    pStaticSamplers: std::ptr::null(),
                    Flags: D3D12_ROOT_SIGNATURE_FLAGS(self.flags as i32),
                },
            },
        };
        let blob = serialize_versioned_root_signature(&desc).ok()?;
        Some(Root { key: xxhash_rust::xxh3::xxh3_128(&blob), node_mask: self.node_mask, blob })
    }

    pub(super) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for n in [self.node_mask, self.flags, self.params.len() as u32] {
            put(&mut out, n);
        }
        for (visibility, kind) in &self.params {
            put(&mut out, *visibility);
            match kind {
                Kind::Constants(numbers) => {
                    put(&mut out, CONSTANTS);
                    numbers.iter().for_each(|n| put(&mut out, *n));
                }
                Kind::View(numbers) => numbers.iter().for_each(|n| put(&mut out, *n)),
                Kind::Table(ranges) => {
                    put(&mut out, TABLE);
                    put(&mut out, ranges.len() as u32);
                    ranges.iter().flatten().for_each(|n| put(&mut out, *n));
                }
            }
        }
        out
    }

    pub(super) fn decode(r: &mut Reader<'_>) -> Option<Self> {
        let (node_mask, flags, count) = (r.number()?, r.number()?, r.count()?);
        let params = (0..count).map(|_| Some((r.number()?, kind(r)?))).collect::<Option<_>>()?;
        Some(Self { node_mask, flags, params })
    }
}

fn kind(r: &mut Reader<'_>) -> Option<Kind> {
    Some(match r.number()? {
        CONSTANTS => Kind::Constants(numbers(r)?),
        TABLE => {
            let n = r.count()?;
            Kind::Table((0..n).map(|_| numbers(r)).collect::<Option<_>>()?)
        }
        view => {
            let [register, space, flags] = numbers(r)?;
            Kind::View([view, register, space, flags])
        }
    })
}

fn numbers<const N: usize>(r: &mut Reader<'_>) -> Option<[u32; N]> {
    let mut out = [0; N];
    for n in &mut out {
        *n = r.number()?;
    }
    Some(out)
}

fn range([kind, count, register, space, flags, offset]: [u32; 6]) -> D3D12_DESCRIPTOR_RANGE1 {
    D3D12_DESCRIPTOR_RANGE1 {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE(kind as i32),
        NumDescriptors: count,
        BaseShaderRegister: register,
        RegisterSpace: space,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAGS(flags as i32),
        OffsetInDescriptorsFromTableStart: offset,
    }
}
