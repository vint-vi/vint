use super::*;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_RENDER_TARGET_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC,
};

/// The engine's descriptor record width (hard-coded 32 in the fills, the
/// node builders and the translator). The native CBV/SRV/UAV increment must
/// be this, so an engine index is a native index.
pub const INCREMENT_BYTES: u32 = crate::descriptor::ENGINE_DESCRIPTOR_BYTES;

/// The native sampler increments the host may answer. The engine takes the
/// answer as the stride of its CPU sampler heap and gives programs an index,
/// never an address made with it.
pub const SAMPLER_INCREMENTS: [u32; 2] = crate::gpu_build::SAMPLER_SIZES;

/// The answer of `0x78 GetDescriptorHandleIncrementSize(heap_type)` given the
/// native increment of that type (`native`, ignored for type 4).
///
/// The engine strides every heap by this answer (the 3128-heap carve), and the heaps
/// are native, so types 0..=3 answer the native increment. Type 0 must be 32 (the
/// engine's hard-coded record width): any other value is `descriptor-increment`. Type 4
/// is no D3D12 heap type; its one call discards the answer, and it keeps the engine
/// record width. Any other type is `increment-size-type`.
pub fn increment_answer(heap_type: u32, native: u32) -> Result<u32> {
    match heap_type {
        0 if native == INCREMENT_BYTES => Ok(native),
        0 => Err(unsupported(Step::DescriptorHeap, "descriptor-increment")),
        // Another size than these: `sampler_word` was not checked for it.
        1 if SAMPLER_INCREMENTS.contains(&native) => Ok(native),
        1 => Err(unsupported(Step::DescriptorHeap, "sampler-increment")),
        2..=3 if native != 0 => Ok(native),
        4 => Ok(INCREMENT_BYTES),
        _ => Err(unsupported(Step::DescriptorHeap, "increment-size-type")),
    }
}

/// `GetDescriptorHandleIncrementSize(heap_type)` and the heap constructors: the
/// native increment (see [`increment_answer`]).
pub(super) extern "system" fn increment_size(this: This, heap_type: u32) -> u32 {
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    let native = match heap_type {
        // SAFETY: a live device; the type is one D3D12 defines.
        0..=3 => unsafe {
            device
                .device()
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE(heap_type as i32))
        },
        _ => 0,
    };
    match increment_answer(heap_type, native) {
        Ok(value) => {
            count_applied();
            value
        }
        Err(error) => {
            count_refused();
            stop_error(
                &error,
                &[("heap_type", heap_type.into()), ("native", native.into())],
            );
        }
    }
}

/// The safe body of `GetCustomHeapProperties(node_mask, heap_type)`.
///
/// The host owns every heap, so its own `D3D12_HEAP_PROPERTIES` is the native
/// answer. The struct is 20 bytes and returns through the caller's hidden
/// pointer. The call site fixes the order: `lea rcx,[rsp+0xd0]` (result),
/// `mov rdx,[device]` (`this`), `r8d=1` (node), `r9d=1/2/3` (type) — result
/// pointer first, `this` second, not the MSVC member order. A null out, a node
/// other than the documented 1, or a type outside 1..=3 is a named stop before
/// the host is asked.
pub(super) fn heap_properties_body(
    out: *mut D3D12_HEAP_PROPERTIES,
    this: This,
    node_mask: u32,
    heap_type: u32,
) -> *mut D3D12_HEAP_PROPERTIES {
    if out.is_null() {
        count_refused();
        stop("heap-properties-out");
    }
    if node_mask != 1 {
        count_refused();
        stop("heap-properties-node");
    }
    if !(1..=3).contains(&heap_type) {
        count_refused();
        stop("heap-properties-type");
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    // SAFETY: the host device is live for this object's lifetime and the out
    // pointer is non-null (checked above) and writable by the caller's ABI.
    let properties = unsafe {
        device
            .device()
            .GetCustomHeapProperties(node_mask, D3D12_HEAP_TYPE(heap_type as i32))
    };
    // SAFETY: the caller passes the 20-byte result slot this call fills.
    unsafe { out.write(properties) };
    count_applied();
    out
}

/// The native answer is the host device's own properties; this slot never
/// invents a console heap. The hidden result pointer is returned in `rax` as
/// the x64 member-sret convention requires.
pub(super) extern "system" fn heap_properties(
    out: *mut D3D12_HEAP_PROPERTIES,
    this: This,
    node_mask: u32,
    heap_type: u32,
) -> *mut D3D12_HEAP_PROPERTIES {
    heap_properties_body(out, this, node_mask, heap_type)
}

/// `CreateFence(initial, flags, iid, out)`.
///
/// The title creates one fence per queue wrapper with initial 0 and flags 1;
/// the answer is the console fence object over the native `ID3D12Fence`.
pub(super) extern "system" fn create_fence(
    this: This,
    initial: u64,
    flags: u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if let Err(error) = console_fence::create_shape(initial, flags) {
        count_refused();
        stop_error(&error, &[("this", ptr(this)), ("initial", initial.into()), ("flags", Value::Hex(flags.into()))]);
    }
    if !object::is(iid, &console_fence::FENCE_IIDS) {
        count_refused();
        stop("fence-iid");
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    match console_fence::create(device.device(), initial) {
        Ok(handle) => {
            let fence: This = handle as *const Object;
            let answer = object::answer(iid, Some(fence), out);
            // The installer's reference; the answer's reference is the
            // caller's. A refused answer frees the box through the last
            // release, never the counting one.
            object::release_boxed::<console_fence::ConsoleFence>(fence);
            if answer != object::S_OK {
                count_refused();
                stop("fence-answer");
            }
            count_applied();
            answer
        }
        Err(error) => {
            count_refused();
            stop_cause("fence-create", &error, &[("this", ptr(this)), ("initial", initial.into())]);
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConstantBufferViewDesc {
    pub location: u64,
    pub size: u32,
    pub _pad: u32,
}

/// `CreateConstantBufferView(desc, dst)` (`0x88`), reached with `+0x18 = 1`.
/// Writes the native CBV at the engine destination
/// ([`crate::descriptor::write`]); an unported shape stops by name.
pub(super) extern "system" fn create_constant_buffer_view(
    this: This,
    desc: *const ConstantBufferViewDesc,
    dst: usize,
) {
    constant_buffer_view_body(this, desc, dst)
}

/// [`create_constant_buffer_view`]'s body in safe Rust.
pub(super) fn constant_buffer_view_body(this: This, desc: *const ConstantBufferViewDesc, dst: usize) {
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    // A null desc is D3D12's null view.
    let (location, size) = unsafe { desc.as_ref() }.map_or((0, 0), |desc| (desc.location, desc.size));
    match crate::descriptor::write::create_cbv(device.device(), location, size, dst) {
        Ok(()) => count_applied(),
        Err(shape) => {
            count_refused();
            stop_cbv(shape, location, size, dst);
        }
    }
}

/// The CBV stop with the engine's desc, where the location lies against the
/// arena (a CPU address of R3 means the engine translated with its CPU base),
/// the destination and the title call chain. The hex fields also get the
/// book's report (which booked resource holds each address).
#[cold]
#[inline(never)]
#[track_caller]
fn stop_cbv(shape: &'static str, location: u64, size: u32, dst: usize) -> ! {
    use enginehook_contract::refusal::hex;
    let place = crate::descriptor::arena::place(location);
    let arena = crate::descriptor::arena::plan().map_or(0, |plan| plan.cpu_base as u64);
    let chain = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        shape,
        &[
            ("location", hex(location)),
            ("size", Value::U(u64::from(size))),
            ("location_mod_256", hex(location % 256)),
            ("place", Value::Name(place.name())),
            ("arena_offset", hex(place.offset())),
            ("arena_cpu", hex(arena)),
            ("arena_gpu", hex(crate::descriptor::arena::gpu_va().unwrap_or(0))),
            ("dst", hex(dst as u64)),
            ("title_frames", Value::Show(&chain)),
        ],
    )
}

/// `CopyDescriptorsSimple(count, dst, src, heap_type)` (`0xc0`). One native
/// copy between engine handles.
pub(super) extern "system" fn copy_descriptors_simple(
    this: This,
    count: u32,
    dst: usize,
    src: usize,
    heap_type: u32,
) {
    copy_descriptors_simple_body(this, count, dst, src, heap_type)
}

/// [`copy_descriptors_simple`]'s body in safe Rust.
pub(super) fn copy_descriptors_simple_body(this: This, count: u32, dst: usize, src: usize, heap_type: u32) {
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    match crate::descriptor::write::copy_simple(device.device(), count, dst, src, heap_type) {
        Ok(()) => count_applied(),
        Err(shape) => {
            count_refused();
            stop(shape);
        }
    }
}

// --- 0x90 / 0x98 / 0xa0 / 0xa8 view creates ---------------------------------

/// `CreateShaderResourceView(resource, desc, dst)` (`0x90`). Every texture and
/// buffer view reaches it once the seven state-slot `jb` are `jmp`.
pub(super) extern "system" fn create_shader_resource_view(
    this: This,
    resource: *mut c_void,
    desc: *const D3D12_SHADER_RESOURCE_VIEW_DESC,
    dst: usize,
) {
    shader_resource_view_body(this, resource, desc, dst)
}

/// [`create_shader_resource_view`]'s body in safe Rust.
pub(super) fn shader_resource_view_body(
    this: This,
    resource: *mut c_void,
    desc: *const D3D12_SHADER_RESOURCE_VIEW_DESC,
    dst: usize,
) {
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    if let Err(shape) = crate::descriptor::view::create_srv(device.device(), resource, desc, dst) {
        count_refused();
        stop_with(shape, &crate::descriptor::view::srv_fields(resource, desc));
    }
    count_applied();
}

/// `CreateUnorderedAccessView(resource, counter, desc, dst)` (`0x98`):
/// `rdx = rec+0x20`, `r8 = 0`, `r9 = &desc`, `[rsp+0x20] = dst`.
pub(super) extern "system" fn create_unordered_access_view(
    this: This,
    resource: *mut c_void,
    counter: *mut c_void,
    desc: *const D3D12_UNORDERED_ACCESS_VIEW_DESC,
    dst: usize,
) {
    unordered_access_view_body(this, resource, counter, desc, dst)
}

/// [`create_unordered_access_view`]'s body in safe Rust.
pub(super) fn unordered_access_view_body(
    this: This,
    resource: *mut c_void,
    counter: *mut c_void,
    desc: *const D3D12_UNORDERED_ACCESS_VIEW_DESC,
    dst: usize,
) {
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    if let Err(shape) = crate::descriptor::view::create_uav(device.device(), resource, counter, desc, dst) {
        count_refused();
        stop_with(shape, &crate::descriptor::view::uav_fields(resource, desc));
    }
    count_applied();
}

/// `CreateRenderTargetView(resource, desc, dst)` (`0xa0`): `dst` popped from
/// the engine's RTV free list (engine RAM handle).
pub(super) extern "system" fn create_render_target_view(
    this: This,
    resource: *mut c_void,
    desc: *const D3D12_RENDER_TARGET_VIEW_DESC,
    dst: usize,
) {
    render_target_view_body(this, resource, desc, dst)
}

/// [`create_render_target_view`]'s body in safe Rust.
pub(super) fn render_target_view_body(
    this: This,
    resource: *mut c_void,
    desc: *const D3D12_RENDER_TARGET_VIEW_DESC,
    dst: usize,
) {
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    if let Err(shape) = crate::descriptor::view::create_rtv(device.device(), resource, desc, dst) {
        count_refused();
        stop_with(shape, &crate::descriptor::view::rtv_fields(dst, resource, desc));
    }
    count_applied();
}

/// `CreateDepthStencilView(resource, desc, dst)` (`0xa8`): `dst` popped from
/// the engine's DSV free list (engine RAM handle).
pub(super) extern "system" fn create_depth_stencil_view(
    this: This,
    resource: *mut c_void,
    desc: *const D3D12_DEPTH_STENCIL_VIEW_DESC,
    dst: usize,
) {
    depth_stencil_view_body(this, resource, desc, dst)
}

/// [`create_depth_stencil_view`]'s body in safe Rust.
pub(super) fn depth_stencil_view_body(
    this: This,
    resource: *mut c_void,
    desc: *const D3D12_DEPTH_STENCIL_VIEW_DESC,
    dst: usize,
) {
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    if let Err(shape) = crate::descriptor::view::create_dsv(device.device(), resource, desc, dst) {
        count_refused();
        stop_with(shape, &crate::descriptor::view::dsv_fields(dst, resource, desc));
    }
    count_applied();
}
