//! The host root signature derived from the title's, once, at its create.
//!
//! The title binds root arguments by parameter index; the translated stages
//! read each parameter at a register the translator derives from that index
//! alone (`enginehook_decompiler::engine`). So the host signature
//! keeps the title's parameters, their order, types (but one), sizes,
//! visibilities and descriptor flags (but the NVIDIA flavour's,
//! `descriptor_flags`), and only re-declares where each one is
//! read:
//!
//! | title parameter `i` | host parameter `i` |
//! |---|---|
//! | 32-bit constants, `n` words | 32-bit constants, `n` words, `b<i>` in [`ROOT_CONSTANT_SPACE`] |
//! | root CBV / SRV / UAV | the same, `b/t/u<i>` in [`ROOT_VIEW_SPACE`] |
//! | descriptor table | **one 32-bit constant**, `b<i>` in [`TABLE_SPACE`]: the table's byte offset in its shader-visible heap, which the list writes at `SetGraphics/ComputeRootDescriptorTable` (the SM 6.6 bindless form; the stage indexes the heap directly) |
//!
//! Plus `CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED | SAMPLER_HEAP_DIRECTLY_INDEXED`.
//! A table and a one-word constant both cost one DWORD, so the signature's
//! size does not change. The title's static samplers are not kept: the
//! translated stage carries its own immediate samplers at registers the title
//! signature does not know, so a stage that reads one is refused at the PSO
//! create (`immediate-sampler-unported`) rather than bound to the wrong one.
//!
//! After the view words come the table constant views: one descriptor table
//! per title view table (CBV/SRV/UAV ranges) while DWORDs last
//! ([`super::table_cbv_param`]).
//!
//! One host parameter follows the title's: the view words (root SRV
//! `t255` in [`ROOT_VIEW_SPACE`], `descriptor/view_word.rs`), at index
//! `title count`, set by the list with every root-signature bind. It costs 2
//! DWORDs; a title signature already over 62 gets none
//! ([`NO_WORDS_PARAM`]) and a stage reading the words through it is the
//! named refusal `view-words-root-signature-full` at the PSO create.
//!
//! After the view words comes the AMD driver-extension table: one UAV range
//! at `u0` in `AMD_EXT_SPACE` (1 DWORD, never bound), which every stage that
//! uses an AGS intrinsic declares ([`append_amd_ext`]); the standard
//! flavour has none.
//!
//! A local root signature (ray tracing, never bound on a list) passes
//! unchanged.
//!
//! Cost: one deserialize and one serialize per title root signature (the
//! engine caches them); nothing per bind beyond the table's subtraction.

use enginehook_decompiler::engine::layout::{ROOT_VIEW_SPACE, ROOT_CONSTANT_SPACE, TABLE_SPACE, VIEW_WORDS};
use windows::Win32::Graphics::Direct3D12::{
    D3D12CreateVersionedRootSignatureDeserializer, ID3D12VersionedRootSignatureDeserializer,
    D3D12_ROOT_CONSTANTS, D3D12_ROOT_DESCRIPTOR1, D3D12_ROOT_PARAMETER1, D3D12_ROOT_PARAMETER1_0,
    D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_PARAMETER_TYPE_CBV,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER_TYPE_SRV,
    D3D12_ROOT_PARAMETER_TYPE_UAV, D3D12_ROOT_SIGNATURE_DESC1, D3D12_DESCRIPTOR_RANGE1, D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
    D3D12_DESCRIPTOR_RANGE_FLAG_NONE, D3D12_ROOT_DESCRIPTOR_TABLE1, D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE, D3D12_ROOT_DESCRIPTOR_FLAGS,
    D3D12_SHADER_VISIBILITY_ALL,
    D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
    D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE,
    D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0, D3D_ROOT_SIGNATURE_VERSION_1_1,
};
use windows::core::Interface;

use super::table_cbv_param::TableCbvParams;
use crate::error::{Error, Result, Step};

/// The register space the AMD driver reads its extension intrinsics from.
pub(crate) const AMD_EXT_SPACE: u32 = 0x7FFF_0ADE;

/// The highest parameter index a translated stage can name (its root layout
/// carries the index in a byte).
const MAX_PARAMETER: usize = u8::MAX as usize;

/// The index of a signature that carries no view-words parameter.
pub const NO_WORDS_PARAM: u32 = u32::MAX;

/// The D3D12 root-signature size limit, in DWORDs.
const MAX_ROOT_DWORDS: u32 = 64;

/// The host signature for the title's serialized `blob`, the index of its
/// view-words root SRV ([`NO_WORDS_PARAM`] when it has none) and the host
/// parameters of its table constant views ([`super::table_cbv_param`]).
pub fn derive_root_signature(blob: &[u8]) -> Result<(Vec<u8>, u32, TableCbvParams)> {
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
    // SAFETY: the description is owned by the deserializer, read before it
    // drops; version 1.1 makes `Desc_1_1` the live arm.
    let desc = unsafe { deserializer.GetRootSignatureDescAtVersion(D3D_ROOT_SIGNATURE_VERSION_1_1) }
        .map_err(|_| named("root-signature-deserialize-failed"))?;
    // SAFETY: as above.
    let desc = unsafe { &(*desc).Anonymous.Desc_1_1 };
    if desc.Flags.contains(D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE) {
        return Ok((blob.to_vec(), NO_WORDS_PARAM, TableCbvParams::EMPTY));
    }
    let title = if desc.NumParameters == 0 {
        &[][..]
    } else {
        // SAFETY: the deserializer's array of `NumParameters` entries.
        unsafe { std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize) }
    };
    let mut params = host_parameters(title)?;
    let words_param = append_words(&mut params);
    #[cfg(feature = "amd")]
    append_amd_ext(&mut params);
    let ranges = super::table_cbv_param::plan(title, &params);
    let tables = super::table_cbv_param::append(title, &mut params, &ranges);
    let host = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: if params.is_empty() { std::ptr::null() } else { params.as_ptr() },
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: desc.Flags
                    | D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
                    | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED,
            },
        },
    };
    Ok((super::super::serialize_versioned_root_signature(&host)?, words_param, tables))
}

/// Appends the view-words root SRV when the signature has 2 DWORDs left;
/// answers its index or [`NO_WORDS_PARAM`]. Data volatile: the CPU writes
/// words of other slots while a list that reads this buffer executes.
pub(in crate::pipeline) fn append_words(params: &mut Vec<D3D12_ROOT_PARAMETER1>) -> u32 {
    let cost: u32 = params
        .iter()
        // SAFETY: the type names the constants arm.
        .map(|p| match p.ParameterType {
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => unsafe { p.Anonymous.Constants.Num32BitValues },
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => 1,
            _ => 2,
        })
        .sum();
    if cost + 2 > MAX_ROOT_DWORDS {
        return NO_WORDS_PARAM;
    }
    let index = params.len() as u32;
    params.push(D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: VIEW_WORDS.index,
                RegisterSpace: ROOT_VIEW_SPACE,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    });
    index
}

/// The AMD driver-extension UAV range (`u0` in `AMD_EXT_SPACE`,
/// [`AMD_EXT_SPACE`]): no real resource, never bound; the
/// AGS device's compiler consumes every access to it.
#[cfg(feature = "amd")]
static AMD_EXT_RANGE: D3D12_DESCRIPTOR_RANGE1 = D3D12_DESCRIPTOR_RANGE1 {
    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
    NumDescriptors: 1,
    BaseShaderRegister: 0,
    RegisterSpace: AMD_EXT_SPACE,
    Flags: D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
    OffsetInDescriptorsFromTableStart: 0,
};

/// Appends the driver-extension table (1 DWORD) after the view words while
/// the signature keeps the quad-mask DWORD; answers whether it did. A stage
/// that uses an intrinsic on a signature without it is the named refusal
/// `amd-ext-root-signature-full` at the PSO create (`root_layout.rs`).
#[cfg(feature = "amd")]
pub(in crate::pipeline) fn append_amd_ext(params: &mut Vec<D3D12_ROOT_PARAMETER1>) -> bool {
    use super::table_cbv_param::{MASK_RESERVE, cost};
    if cost(params) + 1 + MASK_RESERVE > MAX_ROOT_DWORDS {
        return false;
    }
    params.push(D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: &AMD_EXT_RANGE },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    });
    true
}

/// The data promise of a root descriptor: the title's own. On NVIDIA none
/// (`DATA_VOLATILE`): that driver may read the data of a promise early and keep
/// it, and the title's were only ever held against a GPU that does not. Every
/// project that runs the title on those cards binds them so (seen in LarpCity
/// and Leonida, whose notes name constants the GPU writes while they are bound).
const fn descriptor_flags(title: D3D12_ROOT_DESCRIPTOR_FLAGS) -> D3D12_ROOT_DESCRIPTOR_FLAGS {
    if crate::gpu_build::ROOT_DATA_VOLATILE { D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE } else { title }
}

/// The host parameter of each title parameter, same index, same order.
pub(in crate::pipeline) fn host_parameters(title: &[D3D12_ROOT_PARAMETER1]) -> Result<Vec<D3D12_ROOT_PARAMETER1>> {
    let named = |shape: &'static str| Error::Unsupported { step: Step::RootSignature, shape };
    if title.len() > MAX_PARAMETER + 1 {
        return Err(named("root-signature-parameter-count"));
    }
    let constants = |register: u32, space: u32, words: u32| D3D12_ROOT_PARAMETER1_0 {
        Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: register, RegisterSpace: space, Num32BitValues: words },
    };
    title
        .iter()
        .enumerate()
        .map(|(index, p)| {
            let register = index as u32;
            let (kind, body) = match p.ParameterType {
                D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => {
                    // SAFETY: the type names the constants arm.
                    let words = unsafe { p.Anonymous.Constants.Num32BitValues };
                    (p.ParameterType, constants(register, ROOT_CONSTANT_SPACE, words))
                }
                D3D12_ROOT_PARAMETER_TYPE_CBV | D3D12_ROOT_PARAMETER_TYPE_SRV | D3D12_ROOT_PARAMETER_TYPE_UAV => {
                    // SAFETY: the type names the descriptor arm.
                    let flags = descriptor_flags(unsafe { p.Anonymous.Descriptor.Flags });
                    let descriptor = D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: register, RegisterSpace: ROOT_VIEW_SPACE, Flags: flags };
                    (p.ParameterType, D3D12_ROOT_PARAMETER1_0 { Descriptor: descriptor })
                }
                D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => {
                    (D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, constants(register, TABLE_SPACE, 1))
                }
                _ => return Err(named("root-signature-parameter-type")),
            };
            Ok(D3D12_ROOT_PARAMETER1 { ParameterType: kind, Anonymous: body, ShaderVisibility: p.ShaderVisibility })
        })
        .collect()
}

#[cfg(test)]
#[path = "tests/derived_root.rs"]
mod tests;
