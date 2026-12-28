//! Deterministic triangles and a translated instance for each 8-bit mask.
//! No title BVHs, resources or real-time queue overlap are required.
use crate::{host::Host, hostmem::Pool};
use anyhow::{Context, Result, ensure};
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::Common::*},
    core::Interface,
};

pub(super) fn upload<const N: usize>(host: &Host, rows: &[[u32; N]]) -> Result<ID3D12Resource> {
    let (resource, mapped) = host
        .upload_buffer(Pool::Upload, std::mem::size_of_val(rows) as u64)
        .context("ray replay upload")?;
    // SAFETY: source and destination have the same full row extent.
    unsafe {
        mapped
            .cast::<[u32; N]>()
            .copy_from_nonoverlapping(rows.as_ptr(), rows.len());
        resource.Unmap(0, None);
    }
    Ok(resource)
}

fn storage(host: &Host, bytes: u64, state: D3D12_RESOURCE_STATES) -> Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes.max(256).next_multiple_of(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut result = None;
    // SAFETY: a default-heap UAV or ray-tracing structure in its build state.
    unsafe {
        host.device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            state,
            None,
            &mut result,
        )?;
    }
    result.context("ray replay buffer")
}

/// Caller keeps all referenced geometry and instance data alive and valid
/// through synchronous submission of this build.
unsafe fn build(
    host: &Host,
    inputs: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
) -> Result<ID3D12Resource> {
    let device = host.device.cast::<ID3D12Device5>()?;
    let list = host.new_list()?;
    let cmd = list.list.cast::<ID3D12GraphicsCommandList4>()?;
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    // SAFETY: the same fully initialized inputs are used for both calls.
    unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info) };
    ensure!(info.ResultDataMaxSizeInBytes > 0, "invalid ray prebuild");
    let result = storage(
        host,
        info.ResultDataMaxSizeInBytes,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
    )?;
    let scratch = storage(
        host,
        info.ScratchDataSizeInBytes,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    )?;
    // SAFETY: the AS is 256-byte aligned, sized by the device and lives
    // through execution. Order structures before subsequent builds/queries.
    unsafe {
        cmd.BuildRaytracingAccelerationStructure(
            &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: result.GetGPUVirtualAddress(),
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
                Inputs: inputs,
                ..Default::default()
            },
            None,
        );
        cmd.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: std::mem::ManuallyDrop::new(None),
                }),
            },
        }]);
        list.close();
        host.execute(&[&list]);
        host.device.GetDeviceRemovedReason()?;
    }
    Ok(result)
}

pub(super) struct Scene {
    // TLAS refers to the BLAS even after the instance upload can retire.
    pub(super) top: ID3D12Resource,
    _bottom: ID3D12Resource,
}

impl Scene {
    pub(super) fn new(host: &Host) -> Result<Self> {
        // Three columns: all one winding, reversed winding, alternating.
        // A fourth column has no triangles. Tracing in -Z reverses facing.
        let mut vertices = Vec::new();
        for column in 0..3 {
            for i in 0..6 {
                let x = (column * 2) as f32;
                let z = (i + 1) as f32;
                let mut face = [[x - 0.75, -0.75, z], [x + 0.75, -0.75, z], [x, 0.75, z]];
                if column == 1 || (column == 2 && i % 2 == 0) {
                    face.swap(0, 1);
                }
                vertices.extend(face.map(|v| v.map(f32::to_bits)));
            }
        }
        let verts = upload(host, &vertices)?;
        // SAFETY: uploaded non-indexed float3 vertices, one valid triangle
        // for every three records, all backing memory live through build.
        let bottom = unsafe {
            let desc = D3D12_RAYTRACING_GEOMETRY_DESC {
                Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_NONE,
                Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                        VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                        VertexCount: vertices.len() as u32,
                        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                            StartAddress: verts.GetGPUVirtualAddress(),
                            StrideInBytes: 12,
                        },
                        ..Default::default()
                    },
                },
            };
            build(
                host,
                D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                    Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
                    NumDescs: 1,
                    DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                    Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                        pGeometryDescs: &desc,
                    },
                    ..Default::default()
                },
            )?
        };
        // A D3D12 instance is a row-major float3x4 followed by the packed
        // ID/mask and contribution/flags words and a 64-bit BLAS address.
        // SAFETY: bottom stays alive for the lifetime of this Scene.
        let address = unsafe { bottom.GetGPUVirtualAddress() };
        let rows: Vec<_> = (0..256u32)
            .map(|mask| {
                let mut row = [0u32; 16];
                for at in [0, 5, 10] {
                    row[at] = 1f32.to_bits();
                }
                row[3] = ((mask * 8) as f32).to_bits();
                row[12] = (mask << 24) | (0x1000 + mask);
                row[14] = address as u32;
                row[15] = (address >> 32) as u32;
                row
            })
            .collect();
        let instances = upload(host, &rows)?;
        // SAFETY: the instance upload and referenced BLAS are live.
        let top = unsafe {
            build(
                host,
                D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                    Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
                    NumDescs: rows.len() as u32,
                    DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                    Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                        InstanceDescs: instances.GetGPUVirtualAddress(),
                    },
                    ..Default::default()
                },
            )?
        };
        Ok(Self {
            top,
            _bottom: bottom,
        })
    }
}
