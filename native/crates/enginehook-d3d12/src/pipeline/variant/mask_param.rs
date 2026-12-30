//! The quad-mask root constant of the masked pixel variant.
//!
//! The engine owns its root signatures: the engine serializes them and the
//! list binds root arguments by the engine's parameter indices. The masked
//! pixel variant (`OMSetSampleMaskX`, list slot `0x470`) reads one host value
//! the engine never binds: the 4-bit pixel mask of each 2x2 quad, at `b0` in
//! [`QUAD_MASK_SPACE`]. So every engine root signature is created with one
//! 32-bit root constant **appended after** the engine's parameters, at the
//! create. The engine's parameters keep their indices and contents; the
//! appended index is the old parameter count.
//!
//! Why on every root signature, not on a second one built for the masked
//! variant: a list that switches root signature for a masked draw loses every
//! root argument the engine already bound (D3D12 invalidates them), and
//! putting them back would need a record of the engine's root bindings. With
//! the constant in the one signature the engine binds, the masked draw costs
//! the pipeline switch and a 4-byte root constant write, nothing else, and the
//! plain pipeline simply does not read the constant.
//!
//! Not appended (the index is [`NO_MASK_PARAM`]): a local root signature (ray
//! tracing, never bound on a graphics list), and a signature whose cost is
//! already 64 DWORDs. A masked draw on such a signature is the named refusal
//! `sample-mask-root-signature-full` at the list; the create itself does not
//! stop, because most signatures never meet a masked draw. A signature that
//! already binds `b0` in [`QUAD_MASK_SPACE`] is refused by name at the create.

use enginehook_decompiler::engine::layout::QUAD_MASK_SPACE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_RANGE, D3D12_DESCRIPTOR_RANGE1, D3D12_ROOT_CONSTANTS, D3D12_ROOT_PARAMETER,
    D3D12_ROOT_PARAMETER_0, D3D12_ROOT_PARAMETER1, D3D12_ROOT_PARAMETER1_0,
    D3D12_ROOT_PARAMETER_TYPE, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE,
    D3D12_SHADER_VISIBILITY, D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_PIXEL, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D_ROOT_SIGNATURE_VERSION_1_0, D3D_ROOT_SIGNATURE_VERSION_1_1, D3D_ROOT_SIGNATURE_VERSION_1_2,
    D3D12CreateVersionedRootSignatureDeserializer, ID3D12VersionedRootSignatureDeserializer,
};
use windows::core::Interface;

use crate::error::{Error, Result, Step};

/// The parameter index of a root signature that carries no mask constant.
pub const NO_MASK_PARAM: u32 = u32::MAX;

/// The D3D12 root-signature size limit, in DWORDs.
const MAX_ROOT_DWORDS: u32 = 64;

/// The engine root signature `blob` with the mask constant appended, and the
/// constant's parameter index ([`NO_MASK_PARAM`] and the blob unchanged when
/// it is not appended). Runs once per root-signature create.
pub fn append_mask_param(blob: &[u8]) -> Result<(Vec<u8>, u32)> {
    let named = |shape: &'static str| Error::Unsupported { step: Step::RootSignature, shape };
    let mut raw = std::ptr::null_mut();
    // SAFETY: `blob` is the serialized signature the title passed, alive for
    // this call; the out slot receives one owned interface.
    unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            blob.as_ptr().cast(),
            blob.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            &mut raw,
        )
    }
    .map_err(|_| named("root-signature-deserialize-failed"))?;
    // SAFETY: the call succeeded and handed out one reference.
    let deserializer = unsafe { ID3D12VersionedRootSignatureDeserializer::from_raw(raw) };
    // SAFETY: the description lives as long as the deserializer.
    let desc = unsafe { deserializer.GetUnconvertedRootSignatureDesc() };
    // SAFETY: the description the deserializer owns, or null on failure.
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return Err(named("root-signature-deserialize-failed"));
    };
    // SAFETY: the version tag selects the union arm.
    let (count, flags) = unsafe {
        match desc.Version {
            D3D_ROOT_SIGNATURE_VERSION_1_0 => (desc.Anonymous.Desc_1_0.NumParameters, desc.Anonymous.Desc_1_0.Flags),
            D3D_ROOT_SIGNATURE_VERSION_1_1 => (desc.Anonymous.Desc_1_1.NumParameters, desc.Anonymous.Desc_1_1.Flags),
            D3D_ROOT_SIGNATURE_VERSION_1_2 => (desc.Anonymous.Desc_1_2.NumParameters, desc.Anonymous.Desc_1_2.Flags),
            _ => return Err(named("root-signature-version-unknown")),
        }
    };
    let params = Params::of(desc);
    if params.binds_mask() {
        return Err(named("root-signature-mask-space-taken"));
    }
    if flags.contains(D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE) || params.cost() >= MAX_ROOT_DWORDS {
        return Ok((blob.to_vec(), NO_MASK_PARAM));
    }
    let out = append(desc)?;
    Ok((out, count))
}

/// The engine's parameters, in either layout.
enum Params<'a> {
    V0(&'a [D3D12_ROOT_PARAMETER]),
    V1(&'a [D3D12_ROOT_PARAMETER1]),
}

impl<'a> Params<'a> {
    fn of(desc: &'a D3D12_VERSIONED_ROOT_SIGNATURE_DESC) -> Self {
        // SAFETY: the version selects the arm; the array has `NumParameters`
        // entries owned by the deserializer (null only when empty).
        unsafe {
            match desc.Version {
                D3D_ROOT_SIGNATURE_VERSION_1_0 => {
                    let d = &desc.Anonymous.Desc_1_0;
                    Params::V0(ranges(d.pParameters, d.NumParameters))
                }
                D3D_ROOT_SIGNATURE_VERSION_1_1 => {
                    let d = &desc.Anonymous.Desc_1_1;
                    Params::V1(ranges(d.pParameters, d.NumParameters))
                }
                _ => {
                    let d = &desc.Anonymous.Desc_1_2;
                    Params::V1(ranges(d.pParameters, d.NumParameters))
                }
            }
        }
    }

    /// The signature's cost in DWORDs: a table 1, a root descriptor 2, a
    /// constant block its count.
    fn cost(&self) -> u32 {
        let one = |ty: D3D12_ROOT_PARAMETER_TYPE, constants: u32| match ty {
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => 1,
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => constants,
            _ => 2,
        };
        // SAFETY: the parameter type selects the union arm read.
        unsafe {
            match self {
                Params::V0(p) => p.iter().map(|p| one(p.ParameterType, p.Anonymous.Constants.Num32BitValues)).sum(),
                Params::V1(p) => p.iter().map(|p| one(p.ParameterType, p.Anonymous.Constants.Num32BitValues)).sum(),
            }
        }
    }

    /// True when a parameter already reaches `b0` in [`QUAD_MASK_SPACE`]
    /// (any register in that space for a table range).
    fn binds_mask(&self) -> bool {
        // SAFETY: the parameter type selects the union arm; a table's ranges
        // are `NumDescriptorRanges` entries owned by the deserializer.
        unsafe {
            match self {
                Params::V0(p) => p.iter().any(|p| match p.ParameterType {
                    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => {
                        let t = p.Anonymous.DescriptorTable;
                        ranges::<D3D12_DESCRIPTOR_RANGE>(t.pDescriptorRanges, t.NumDescriptorRanges)
                            .iter()
                            .any(|r| r.RegisterSpace == QUAD_MASK_SPACE)
                    }
                    D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => p.Anonymous.Constants.RegisterSpace == QUAD_MASK_SPACE,
                    _ => p.Anonymous.Descriptor.RegisterSpace == QUAD_MASK_SPACE,
                }),
                Params::V1(p) => p.iter().any(|p| match p.ParameterType {
                    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => {
                        let t = p.Anonymous.DescriptorTable;
                        ranges::<D3D12_DESCRIPTOR_RANGE1>(t.pDescriptorRanges, t.NumDescriptorRanges)
                            .iter()
                            .any(|r| r.RegisterSpace == QUAD_MASK_SPACE)
                    }
                    D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => p.Anonymous.Constants.RegisterSpace == QUAD_MASK_SPACE,
                    _ => p.Anonymous.Descriptor.RegisterSpace == QUAD_MASK_SPACE,
                }),
            }
        }
    }
}

/// # Safety
/// `p` names `n` entries (or is anything when `n` is 0).
unsafe fn ranges<'a, T>(p: *const T, n: u32) -> &'a [T] {
    if n == 0 { &[] } else { unsafe { std::slice::from_raw_parts(p, n as usize) } }
}

const MASK: D3D12_ROOT_CONSTANTS =
    D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: QUAD_MASK_SPACE, Num32BitValues: 1 };

/// The stages that read it.
const READERS: D3D12_SHADER_VISIBILITY =
    if crate::gpu_build::MASK_IN_EVERY_STAGE { D3D12_SHADER_VISIBILITY_ALL } else { D3D12_SHADER_VISIBILITY_PIXEL };

/// Serializes `desc` with the mask constant as its last parameter.
fn append(desc: &D3D12_VERSIONED_ROOT_SIGNATURE_DESC) -> Result<Vec<u8>> {
    let mut copy = *desc;
    match Params::of(desc) {
        Params::V0(p) => {
            let mut params = p.to_vec();
            params.push(D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 { Constants: MASK },
                ShaderVisibility: READERS,
            });
            // The version arm the copy carries (a union field write).
            copy.Anonymous.Desc_1_0.NumParameters = params.len() as u32;
            copy.Anonymous.Desc_1_0.pParameters = params.as_ptr();
            super::super::serialize_versioned_root_signature(&copy)
        }
        Params::V1(p) => {
            let mut params = p.to_vec();
            params.push(D3D12_ROOT_PARAMETER1 {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER1_0 { Constants: MASK },
                ShaderVisibility: READERS,
            });
            // The version arm the copy carries (1.1 and 1.2 share the
            // parameter fields' type; union field writes).
            if desc.Version == D3D_ROOT_SIGNATURE_VERSION_1_1 {
                copy.Anonymous.Desc_1_1.NumParameters = params.len() as u32;
                copy.Anonymous.Desc_1_1.pParameters = params.as_ptr();
            } else {
                copy.Anonymous.Desc_1_2.NumParameters = params.len() as u32;
                copy.Anonymous.Desc_1_2.pParameters = params.as_ptr();
            }
            super::super::serialize_versioned_root_signature(&copy)
        }
    }
}
