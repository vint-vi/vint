//! Host root signatures as this module needs them: what each root binding of
//! a program is bound through, and the small signature an instrumented
//! program runs under (only the parameters it reads, plus the record UAV: the
//! product's own signature can be full, 64 DWORDs).

use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D12_DESCRIPTOR_RANGE_TYPE_CBV, D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
    D3D12_DESCRIPTOR_RANGE1, D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE, D3D12_ROOT_DESCRIPTOR1, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_CBV, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER_TYPE_SRV, D3D12_ROOT_PARAMETER_TYPE_UAV,
    D3D12_ROOT_PARAMETER1, D3D12_ROOT_PARAMETER1_0, D3D12_ROOT_SIGNATURE_DESC1, D3D12_ROOT_SIGNATURE_FLAG_DENY_AMPLIFICATION_SHADER_ROOT_ACCESS,
    D3D12_ROOT_SIGNATURE_FLAG_DENY_MESH_SHADER_ROOT_ACCESS, D3D12_ROOT_SIGNATURE_FLAG_DENY_PIXEL_SHADER_ROOT_ACCESS,
    D3D12_ROOT_SIGNATURE_FLAG_DENY_VERTEX_SHADER_ROOT_ACCESS, D3D12_SHADER_VISIBILITY_ALL, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0, D3D12CreateVersionedRootSignatureDeserializer, ID3D12VersionedRootSignatureDeserializer,
};
use windows::core::Interface;

use super::instrument::{Binding, RECORD_SPACE};

/// The host root signature's bytes do not read back.
pub const ROOT_BLOB: &str = "capture-root-signature-unreadable";
/// A program declares a binding its root signature has no parameter for.
pub const BINDING_UNRESOLVED: &str = "capture-binding-unresolved";
/// The reduced signature could not be made.
pub const ROOT_BUILD: &str = "capture-root-signature-build";

/// What a root binding is bound through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Root constants of parameter `param`.
    Constants { param: u32 },
    /// A root view (its class is the binding's own).
    View { param: u32 },
    /// Descriptor `offset` of the table bound at parameter `param`.
    Table { param: u32, offset: u32 },
}

/// A signature reduced to the parameters some bindings use.
#[derive(Debug)]
pub struct Reduced {
    pub blob: Vec<u8>,
    /// The new index of each old parameter that was kept.
    pub map: Vec<Option<u32>>,
    /// The record UAV's parameter.
    pub record: u32,
    /// How each asked binding is bound (old parameter indices).
    pub sources: Vec<Source>,
}

fn matches(p: &D3D12_ROOT_PARAMETER1, bind: Binding) -> Option<Option<u32>> {
    // SAFETY (each union read): the parameter type names the live arm, and a
    // table's ranges are the deserializer's own array.
    unsafe {
        let view = |class: u8| {
            let d = p.Anonymous.Descriptor;
            (class == bind.class && d.ShaderRegister == bind.register && d.RegisterSpace == bind.space).then_some(None)
        };
        match p.ParameterType {
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => {
                let c = p.Anonymous.Constants;
                (bind.class == 2 && c.ShaderRegister == bind.register && c.RegisterSpace == bind.space).then_some(None)
            }
            D3D12_ROOT_PARAMETER_TYPE_SRV => view(0),
            D3D12_ROOT_PARAMETER_TYPE_UAV => view(1),
            D3D12_ROOT_PARAMETER_TYPE_CBV => view(2),
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => {
                let table = p.Anonymous.DescriptorTable;
                if table.NumDescriptorRanges == 0 {
                    return None;
                }
                let ranges: &[D3D12_DESCRIPTOR_RANGE1] = std::slice::from_raw_parts(table.pDescriptorRanges, table.NumDescriptorRanges as usize);
                let mut next = 0u32;
                for range in ranges {
                    let start = if range.OffsetInDescriptorsFromTableStart == u32::MAX { next } else { range.OffsetInDescriptorsFromTableStart };
                    next = start.saturating_add(range.NumDescriptors);
                    let class = match range.RangeType {
                        D3D12_DESCRIPTOR_RANGE_TYPE_SRV => 0,
                        D3D12_DESCRIPTOR_RANGE_TYPE_UAV => 1,
                        D3D12_DESCRIPTOR_RANGE_TYPE_CBV => 2,
                        _ => 3,
                    };
                    let inside = bind.register.checked_sub(range.BaseShaderRegister).filter(|at| *at < range.NumDescriptors);
                    if class == bind.class
                        && range.RegisterSpace == bind.space
                        && let Some(inside) = inside
                    {
                        return Some(Some(start + inside));
                    }
                }
                None
            }
            _ => None,
        }
    }
}

/// `blob` reduced to the parameters `bindings` and `unrecorded` use, plus the
/// record UAV. [`Reduced::sources`] follows `bindings`.
pub fn reduce(blob: &[u8], bindings: &[Binding], unrecorded: &[Binding]) -> Result<Reduced, String> {
    let mut out: Option<ID3D12VersionedRootSignatureDeserializer> = None;
    // SAFETY: the blob lives for the call; the out slot is of the IID passed.
    unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            blob.as_ptr().cast(),
            blob.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            std::ptr::from_mut(&mut out).cast(),
        )
    }
    .map_err(|e| format!("{ROOT_BLOB}: {e}"))?;
    let deserializer = out.ok_or(ROOT_BLOB)?;
    // SAFETY: owned by the deserializer, which outlives every use below.
    let desc = unsafe { deserializer.GetRootSignatureDescAtVersion(D3D_ROOT_SIGNATURE_VERSION_1_1) }.map_err(|e| format!("{ROOT_BLOB}: {e}"))?;
    // SAFETY: version 1.1 makes `Desc_1_1` the live arm.
    let desc = unsafe { &(*desc).Anonymous.Desc_1_1 };
    if desc.NumStaticSamplers != 0 {
        return Err(format!("{ROOT_BUILD}: static samplers"));
    }
    let old: &[D3D12_ROOT_PARAMETER1] =
        // SAFETY: the deserializer's array of `NumParameters` entries.
        if desc.NumParameters == 0 { &[] } else { unsafe { std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize) } };
    let mut sources = Vec::with_capacity(bindings.len());
    let mut used = vec![false; old.len()];
    for bind in bindings.iter().chain(unrecorded) {
        let (param, offset) = old
            .iter()
            .enumerate()
            .find_map(|(index, p)| matches(p, *bind).map(|offset| (index, offset)))
            .ok_or_else(|| format!("{BINDING_UNRESOLVED}: {bind:?}"))?;
        used[param] = true;
        let param32 = param as u32;
        sources.push(match (offset, old[param].ParameterType) {
            (Some(offset), _) => Source::Table { param: param32, offset },
            (None, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS) => Source::Constants { param: param32 },
            (None, _) => Source::View { param: param32 },
        });
    }
    sources.truncate(bindings.len());
    let mut map = vec![None; old.len()];
    let mut params = Vec::new();
    for (index, p) in old.iter().enumerate().filter(|(index, _)| used[*index]) {
        map[index] = Some(params.len() as u32);
        params.push(D3D12_ROOT_PARAMETER1 { ParameterType: p.ParameterType, Anonymous: p.Anonymous, ShaderVisibility: p.ShaderVisibility });
    }
    let record = params.len() as u32;
    params.push(D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: 0, RegisterSpace: RECORD_SPACE, Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    });
    let deny = D3D12_ROOT_SIGNATURE_FLAG_DENY_AMPLIFICATION_SHADER_ROOT_ACCESS
        | D3D12_ROOT_SIGNATURE_FLAG_DENY_MESH_SHADER_ROOT_ACCESS
        | D3D12_ROOT_SIGNATURE_FLAG_DENY_PIXEL_SHADER_ROOT_ACCESS
        | D3D12_ROOT_SIGNATURE_FLAG_DENY_VERTEX_SHADER_ROOT_ACCESS;
    let host = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: desc.Flags & !deny,
            },
        },
    };
    let blob = crate::pipeline::serialize_versioned_root_signature(&host).map_err(|e| format!("{ROOT_BUILD}: {e}"))?;
    Ok(Reduced { blob, map, record, sources })
}
