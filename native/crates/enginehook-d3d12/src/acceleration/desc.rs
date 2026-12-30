use super::INSTANCE_DESC_BYTES;
use super::INSTANCE_FIELD_MAX;
use super::geometry::GeometryPlan;
use super::instance::InstancePlan;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE, D3D12_RAYTRACING_GEOMETRY_AABBS_DESC,
    D3D12_RAYTRACING_GEOMETRY_DESC, D3D12_RAYTRACING_GEOMETRY_DESC_0,
    D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC,
    D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS,
    D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;

/// Encodes one instance as its 64-byte `D3D12_RAYTRACING_INSTANCE_DESC`.
///
/// The packed words are the descriptor's own layout: `InstanceID` occupies the
/// low 24 bits of the first word and `InstanceMask` the top 8;
/// `InstanceContributionToHitGroupIndex` occupies the low 24 bits of the
/// second word and `Flags` the top 8.
pub(super) fn encode_instance(instance: &InstancePlan) -> [u8; INSTANCE_DESC_BYTES] {
    let mut out = [0u8; INSTANCE_DESC_BYTES];
    let mut at = 0;
    for value in instance.transform {
        out[at..at + 4].copy_from_slice(&value.to_le_bytes());
        at += 4;
    }
    let word1 =
        (instance.instance_id & INSTANCE_FIELD_MAX) | (u32::from(instance.instance_mask) << 24);
    out[48..52].copy_from_slice(&word1.to_le_bytes());
    let word2 = (instance.contribution_to_hit_group_index & INSTANCE_FIELD_MAX)
        | ((instance.flags.bits() & 0xFF) << 24);
    out[52..56].copy_from_slice(&word2.to_le_bytes());
    out[56..64].copy_from_slice(&instance.blas_gpu_va.to_le_bytes());
    out
}

/// Maps one validated plan geometry to its D3D12 descriptor.
///
/// `transform_offset` is the offset inside the upload resource of the 3x4
/// transform when the geometry has one; the descriptor points at the uploaded
/// copy.
pub(super) fn geometry_desc(
    geometry: &GeometryPlan,
    upload_va: u64,
    transform_offset: Option<u64>,
) -> D3D12_RAYTRACING_GEOMETRY_DESC {
    match geometry {
        GeometryPlan::Triangles(triangles) => {
            let (index_format, index_count, index_buffer) = match triangles.index {
                Some(index) => (index.format, index.count, index.buffer),
                None => (DXGI_FORMAT_UNKNOWN, 0, 0),
            };
            let transform = transform_offset.map_or(0, |offset| upload_va + offset);
            D3D12_RAYTRACING_GEOMETRY_DESC {
                Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                Flags: triangles.flags.dxr(),
                Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                        Transform3x4: transform,
                        IndexFormat: index_format,
                        VertexFormat: triangles.vertex_format,
                        IndexCount: index_count,
                        VertexCount: triangles.vertex_count,
                        IndexBuffer: index_buffer,
                        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                            StartAddress: triangles.vertex_buffer,
                            StrideInBytes: triangles.vertex_stride,
                        },
                    },
                },
            }
        }
        GeometryPlan::Aabbs(aabbs) => D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS,
            Flags: aabbs.flags.dxr(),
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                AABBs: D3D12_RAYTRACING_GEOMETRY_AABBS_DESC {
                    AABBCount: aabbs.count,
                    AABBs: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: aabbs.buffer,
                        StrideInBytes: aabbs.stride,
                    },
                },
            },
        },
    }
}
