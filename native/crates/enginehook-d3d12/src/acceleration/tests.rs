use super::*;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_UPLOAD, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
    D3D12_RAYTRACING_INSTANCE_FLAG_FORCE_OPAQUE,
    D3D12_RAYTRACING_INSTANCE_FLAG_TRIANGLE_CULL_DISABLE, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_GENERIC_READ, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32_FLOAT,
    DXGI_FORMAT_UNKNOWN,
};
use crate::device::DeviceInfo;
use crate::error::{Error, Result, Step};
use super::desc::*;
use super::resource::*;

/// The diagnostics build's stand-in buffers of one test thread: each is a
/// live range of the address check (`va_check::block_created`) until the
/// thread ends, which removes the range and only then releases the buffer.
/// A test's unbooked buffer otherwise gets the GPU address of a booked
/// buffer another test destroyed and is refused as that destroyed buffer.
#[cfg(feature = "diagnostics")]
struct TestBuffers(Vec<ID3D12Resource>);

#[cfg(feature = "diagnostics")]
impl Drop for TestBuffers {
    fn drop(&mut self) {
        self.0.iter().for_each(crate::measure::va_check::block_destroyed);
    }
}

#[cfg(feature = "diagnostics")]
thread_local! {
    static TEST_BUFFERS: std::cell::RefCell<TestBuffers> = const { std::cell::RefCell::new(TestBuffers(Vec::new())) };
}

/// [`super::resource::create_buffer`] for a test's unbooked stand-in of a
/// title or host buffer (vertices, destinations, scratch): the same buffer,
/// known to the diagnostics build's address check for the test's life.
pub(super) fn create_buffer(
    device: &ID3D12Device,
    heap: windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE,
    state: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
    flags: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAGS,
    bytes: u64,
) -> Result<ID3D12Resource> {
    let resource = super::resource::create_buffer(device, heap, state, flags, bytes)?;
    #[cfg(feature = "diagnostics")]
    {
        crate::measure::va_check::block_created(&resource, 0);
        TEST_BUFFERS.with_borrow_mut(|made| made.0.push(resource.clone()));
    }
    Ok(resource)
}

/// Held by a test while a list it recorded with the decode pass may still run.
/// The pass keeps the pipelines of one device (`decode::PIPELINES`; the
/// product has one device), and a command list holds no reference to them:
/// a test on another device that asks for them releases them under that list.
pub(super) fn decode_pipelines() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn unsupported<T>(result: Result<T>) -> &'static str {
    match result {
        Err(Error::Unsupported {
            step: Step::AccelerationStructure,
            shape,
        }) => shape,
        Err(other) => panic!("expected Unsupported at AccelerationStructure, got {other:?}"),
        Ok(_) => panic!("expected Unsupported at AccelerationStructure, got Ok"),
    }
}

/// The software device, which has ray tracing, and its facts.
fn ray_device() -> (ID3D12Device, DeviceInfo) {
    with_facts(enginehook_contract::test_card::warp().device())
}

fn with_facts(device: ID3D12Device) -> (ID3D12Device, DeviceInfo) {
    let info = DeviceInfo::from_device(&device).expect("the device reports its facts");
    (device, info)
}

/// A tiny three-triangle BLAS buildable with `ALLOW_COMPACTION`, plus the
/// vertex buffer that must outlive its build.
fn compactable_blas(device: &ID3D12Device) -> (ID3D12Resource, AccelerationPlan) {
    let vertices = create_buffer(
        device,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_RESOURCE_FLAG_NONE,
        36,
    )
    .expect("the vertex upload");
    let mut bytes = Vec::new();
    for value in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    upload_bytes(&vertices, &bytes).expect("the vertices land");
    let vertex_buffer = unsafe { vertices.GetGPUVirtualAddress() };
    let plan = AccelerationPlan::BottomLevel(BottomLevelPlan {
        geometries: vec![GeometryPlan::Triangles(TrianglesPlan {
            vertex_buffer,
            vertex_stride: 12,
            vertex_count: 3,
            vertex_format: DXGI_FORMAT_R32G32B32_FLOAT,
            index: None,
            transform: None,
            flags: GeometryFlags::default(),
        })],
        build_flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION,
    });
    (vertices, plan)
}

mod validation;
mod blocks;
mod copies;
mod plans;
mod encode;
mod native;
mod rehydrate_dest;
fn triangles() -> TrianglesPlan {
    TrianglesPlan {
        vertex_buffer: 0x1000,
        vertex_stride: 12,
        vertex_count: 3,
        vertex_format: DXGI_FORMAT_R32G32B32_FLOAT,
        index: None,
        transform: None,
        flags: GeometryFlags {
            opaque: true,
            no_duplicate_any_hit: false,
        },
    }
}

fn instance() -> InstancePlan {
    InstancePlan {
        transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        instance_id: 7,
        instance_mask: 0xFF,
        contribution_to_hit_group_index: 3,
        flags: InstanceFlags {
            triangle_cull_disable: true,
            force_opaque: false,
        },
        blas_gpu_va: 0x2000,
    }
}

