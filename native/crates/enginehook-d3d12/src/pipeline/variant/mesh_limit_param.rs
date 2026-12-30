//! The root SRV of a limited mesh draw's record (`super::limited`).
//!
//! A limited mesh program (`enginehook_decompiler::engine::MeshForm`) reads
//! the group count of its draw's record at root SRV `REGISTER` in
//! [`ROOT_VIEW_SPACE`] (2 DWORDs, the record's GPU address). Like the
//! quad-mask constant ([`super::mask_param`]) it is appended to the derived
//! host signature at the create, after every parameter already there, so no
//! index moves.
//!
//! Not appended (the index is [`NO_MESH_LIMIT_PARAM`], the blob unchanged): a
//! local root signature, one that denies its mesh stage root access, and one
//! without 2 DWORDs left. Pipelines on such a signature have no limited
//! variant: their records are drawn with `ExecuteIndirect`, decided when the
//! pipeline is made.

use enginehook_decompiler::engine::layout::ROOT_VIEW_SPACE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12CreateVersionedRootSignatureDeserializer, ID3D12VersionedRootSignatureDeserializer, D3D12_ROOT_DESCRIPTOR1,
    D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE, D3D12_ROOT_PARAMETER1, D3D12_ROOT_PARAMETER1_0, D3D12_ROOT_PARAMETER_TYPE_SRV,
    D3D12_ROOT_SIGNATURE_DESC1, D3D12_ROOT_SIGNATURE_FLAG_DENY_MESH_SHADER_ROOT_ACCESS,
    D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE, D3D12_SHADER_VISIBILITY_MESH, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0, D3D_ROOT_SIGNATURE_VERSION_1_1,
};
use windows::core::Interface;

use super::super::make::root_layout::{Binding, Class, RootLayout, ANY_STAGE};
use super::super::make::table_cbv_param::{cost, MAX_ROOT_DWORDS};
use crate::error::{Error, Result, Step};

/// The parameter index of a signature that carries no record address.
pub const NO_MESH_LIMIT_PARAM: u32 = u32::MAX;

/// The register of the record's root SRV ([`ROOT_VIEW_SPACE`]).
pub(in crate::pipeline) const REGISTER: u32 = 248;

/// The highest parameter count a translated stage's layout can name.
const MAX_PARAMS: usize = u8::MAX as usize + 1;

/// The derived signature `blob` with the record's root SRV appended, and its
/// index ([`NO_MESH_LIMIT_PARAM`] and the blob unchanged when it is not).
/// Called after the quad-mask constant took its DWORD.
pub fn append_mesh_limit_param(blob: &[u8]) -> Result<(Vec<u8>, u32)> {
    let named = |shape: &'static str| Error::Unsupported { step: Step::RootSignature, shape };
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
    .map_err(|_| named("root-signature-deserialize-failed"))?;
    let deserializer = out.ok_or(named("root-signature-deserialize-failed"))?;
    // SAFETY: the description lives as long as the deserializer; version 1.1
    // makes `Desc_1_1` the live arm.
    let desc = unsafe { deserializer.GetRootSignatureDescAtVersion(D3D_ROOT_SIGNATURE_VERSION_1_1) }
        .map_err(|_| named("root-signature-deserialize-failed"))?;
    // SAFETY: as above.
    let desc = unsafe { &(*desc).Anonymous.Desc_1_1 };
    if desc.Flags.contains(D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE)
        || desc.Flags.contains(D3D12_ROOT_SIGNATURE_FLAG_DENY_MESH_SHADER_ROOT_ACCESS)
    {
        return Ok((blob.to_vec(), NO_MESH_LIMIT_PARAM));
    }
    let mut params: Vec<D3D12_ROOT_PARAMETER1> = if desc.NumParameters == 0 {
        Vec::new()
    } else {
        // SAFETY: the deserializer's array of `NumParameters` entries.
        unsafe { std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize) }.to_vec()
    };
    if params.len() >= MAX_PARAMS || cost(&params) + 2 > MAX_ROOT_DWORDS {
        return Ok((blob.to_vec(), NO_MESH_LIMIT_PARAM));
    }
    if desc.NumStaticSamplers != 0 {
        // The derivation moved them to the heap: one left here would be lost.
        return Err(named("root-signature-static-samplers-left"));
    }
    let index = params.len() as u32;
    params.push(D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: REGISTER,
                RegisterSpace: ROOT_VIEW_SPACE,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_MESH,
    });
    let host = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: desc.Flags,
            },
        },
    };
    Ok((super::super::serialize_versioned_root_signature(&host)?, index))
}

/// Whether the host signature `blob` declares the record's root SRV: the
/// pipelines on it have a limited variant.
pub(in crate::pipeline) fn carried(blob: &[u8]) -> bool {
    let limit = Binding { class: Class::Srv, space: ROOT_VIEW_SPACE, register: REGISTER };
    RootLayout::from_blob(blob).is_some_and(|layout| layout.covers(limit, ANY_STAGE))
}

#[cfg(test)]
#[path = "tests/mesh_limit_param.rs"]
pub(in crate::pipeline) mod tests;
