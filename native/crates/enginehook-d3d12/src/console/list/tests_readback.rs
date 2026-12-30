//! The readback copy at the barrier that ends a texture's write.
//! The device test enables the process-wide debug layer, so it runs alone:
//! `cargo test -p enginehook-d3d12 --lib console::list::tests_readback -- --ignored`.

use super::barrier_groups::ConsoleTexture;
use super::barrier_readback::{ends_write, holds_first, record};
use crate::texture::readback::{self, Taken};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

const UA: u32 = D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS.0 as u32;
const RT: u32 = D3D12_BARRIER_LAYOUT_RENDER_TARGET.0 as u32;
const SR: u32 = D3D12_BARRIER_LAYOUT_SHADER_RESOURCE.0 as u32;

#[test]
fn only_a_barrier_that_leaves_a_write_layout_copies() {
    assert!(ends_write([UA, SR]));
    assert!(ends_write([RT, SR]));
    assert!(!ends_write([SR, UA]), "entering a write");
    assert!(!ends_write([UA, UA]), "between writes");
    assert!(!ends_write([UA, RT]), "from one write layout to another");
    assert!(!ends_write([SR, SR]));
    assert!(holds_first([u32::MAX, 0, 0, 0, 0, 0]));
    assert!(holds_first([0, 1, 0, 1, 0, 1]));
    assert!(!holds_first([1, 0, 0, 0, 0, 0]), "another subresource");
    assert!(!holds_first([1, 1, 0, 1, 0, 1]), "a range from mip 1");
}

/// The write-ending barrier of a texture with a readback child passes on a
/// compute list (the copy goes on the list that ends the write; its queue's
/// fence proves it), except for a latest-completed child, read against the
/// direct queue alone: `barrier-readback-list`, with its fields.
#[test]
fn a_compute_list_ends_a_write_with_its_own_copy_but_not_a_latest_child() {
    use super::barrier_groups::{ConsoleGroup, GROUP_TEXTURE, check};
    let one = 0x7D00_0000usize as *mut std::ffi::c_void;
    let latest = 0x7D00_1000usize as *mut std::ffi::c_void;
    let child = readback::Child {
        buffer: 0x7E00_0000usize as *mut _,
        format: 41,
        width: 256,
        height: 256,
        row_pitch: 1024,
        at_write_end: false,
        slot_stride: 0,
        offset: 0,
        mapped: 0,
    };
    readback::register(one, child).unwrap();
    readback::register_latest(latest, readback::Child { slot_stride: 0x4_0000, ..child }, true).unwrap();
    // The live stop's shape: ALL_SHADING both sides, UAV -> SRV, every
    // subresource.
    let end = |resource| ConsoleTexture {
        sync: [0x1000, 0x1000],
        access: [0x10, 0x80],
        layout: [UA, SR],
        resource,
        range: [u32::MAX, 0, 0, 0, 0, 0],
        flags: 0,
    };
    let checked = |barrier: ConsoleTexture, direct: bool| {
        let group = ConsoleGroup { kind: GROUP_TEXTURE, count: 1, barriers: std::ptr::from_ref(&barrier).cast() };
        // SAFETY: the group names its one record.
        unsafe { check(std::slice::from_ref(&group), direct) }.map(|split| split.readback)
    };
    assert_eq!(checked(end(one), false), Ok(true), "compute list: recorded with its copy");
    assert_eq!(checked(end(one), true), Ok(true), "direct list");
    let refused = checked(end(latest), false).expect_err("a latest child on a compute list");
    assert_eq!((refused.shape, refused.layout, refused.sync), ("barrier-readback-list", [UA, SR], [0x1000, 0x1000]));
    assert_eq!(checked(end(latest), true), Ok(true));
    // Not a write end: recorded as it is on any list.
    assert_eq!(checked(ConsoleTexture { layout: [UA, UA], ..end(latest) }, false), Ok(true));
    let ranged = ConsoleTexture { range: [1, 1, 0, 1, 0, 1], ..end(one) };
    assert_eq!(checked(ranged, false).expect_err("range").shape, "barrier-readback-range");
    assert!(readback::unregister(one));
    assert!(readback::unregister(latest));
}

/// A debug device; the info queue's errors and warnings are the test.
fn debug_device() -> (ID3D12Device, ID3D12InfoQueue) {
    enginehook_contract::test_card::warp().gpu_validation().device_and_messages()
}

fn messages(queue: &ID3D12InfoQueue) -> Vec<String> {
    let mut out = Vec::new();
    for index in 0..unsafe { queue.GetNumStoredMessages() } {
        let mut len = 0usize;
        let _ = unsafe { queue.GetMessage(index, None, &mut len) };
        let mut storage = vec![0u64; len.div_ceil(8)];
        let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
        if unsafe { queue.GetMessage(index, Some(message), &mut len) }.is_ok() {
            let message = unsafe { &*message };
            // 820: ClearRenderTargetView without an optimized clear value (a speed hint).
            if message.ID.0 == 820 || message.Severity.0 > D3D12_MESSAGE_SEVERITY_WARNING.0 {
                continue;
            }
            let text =
                unsafe { std::slice::from_raw_parts(message.pDescription, message.DescriptionByteLength.saturating_sub(1)) };
            out.push(format!("id={} {}", message.ID.0, String::from_utf8_lossy(text)));
        }
    }
    unsafe { queue.ClearStoredMessages() };
    out
}

fn committed(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let heap = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let mut out: Option<ID3D12Resource> = None;
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut out) }.unwrap();
    out.unwrap()
}

fn texture_desc(width: u32, format: DXGI_FORMAT) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: 64,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

/// The engine's slot write (a render-target clear of a 256-wide R32G32_FLOAT
/// texture), its end barrier `RENDER_TARGET -> SHADER_RESOURCE` recorded by
/// `barrier_readback::record` (copy into the child), executed and fenced:
/// the child holds the cleared texels at the engine's pitch, the table hands
/// the gate the submit value, and the debug layer reports nothing. A 100-wide
/// R32_FLOAT texture (400-byte rows, 512-byte copy pitch) is refused.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn the_end_barrier_copies_the_write_into_the_child_on_the_debug_layer() {
    let (device, info) = debug_device();
    let narrow = committed(&device, D3D12_HEAP_TYPE_DEFAULT, &texture_desc(100, DXGI_FORMAT_R32_FLOAT), D3D12_RESOURCE_STATE_COMMON);
    assert_eq!(readback::footprint(&device, &narrow, readback::Rows::Packed).unwrap_err(), readback::PITCH);
    let texture = committed(&device, D3D12_HEAP_TYPE_DEFAULT, &texture_desc(256, DXGI_FORMAT_R32G32_FLOAT), D3D12_RESOURCE_STATE_COMMON);
    let (child, size) = readback::footprint(&device, &texture, readback::Rows::Packed).unwrap();
    assert_eq!((child.row_pitch, size), (256 * 8, 256 * 8 * 64), "rows of width * texel bytes");
    let buffer_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let buffer = committed(&device, D3D12_HEAP_TYPE_READBACK, &buffer_desc, D3D12_RESOURCE_STATE_COPY_DEST);
    let parent = texture.as_raw();
    readback::register(parent, readback::Child { buffer: buffer.as_raw(), ..child }).unwrap();
    let (at, child) = readback::of(parent).unwrap();

    let heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
    }
    .unwrap();
    let rtv = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateRenderTargetView(&texture, None, rtv) };
    let queue: ID3D12CommandQueue = unsafe {
        device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
    }
    .unwrap();
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList7 =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None) }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let barrier = |layout: [u32; 2], sync: [u32; 2], access: [u32; 2]| ConsoleTexture {
        sync,
        access,
        layout,
        resource: parent,
        range: [u32::MAX, 0, 0, 0, 0, 0],
        flags: 0,
    };
    let (none, rt_sync, ps) = (D3D12_BARRIER_SYNC_NONE.0 as u32, D3D12_BARRIER_SYNC_RENDER_TARGET.0 as u32, D3D12_BARRIER_SYNC_PIXEL_SHADING.0 as u32);
    let (no_access, rt_access, sr_access) = (
        D3D12_BARRIER_ACCESS_NO_ACCESS.0 as u32,
        D3D12_BARRIER_ACCESS_RENDER_TARGET.0 as u32,
        D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0 as u32,
    );
    // Enter the write: COMMON -> RENDER_TARGET (no copy), clear.
    record(&list, &barrier([0, RT], [none, rt_sync], [no_access, rt_access]), at, child, 0xC000, 1, true);
    unsafe { list.ClearRenderTargetView(rtv, &[0.5, -2.0, 0.0, 0.0], None) };
    assert_eq!(readback::take(parent), Taken::NotRecorded, "entering a write copies nothing");
    assert_eq!(readback::write_open(parent), Some(false), "a barrier alone opens no write");
    // End the write: RENDER_TARGET -> SHADER_RESOURCE, copied into the child.
    record(&list, &barrier([RT, SR], [rt_sync, ps], [rt_access, sr_access]), at, child, 0xC000, 1, true);
    assert_eq!(readback::write_open(parent), Some(false));
    assert_eq!(readback::take(parent), Taken::NotSubmitted);
    unsafe { list.Close() }.unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]) };
    unsafe { queue.Signal(&fence, 7) }.unwrap();
    readback::stamp(at, 0xC000, 1, 7);
    assert_eq!(readback::take(parent), Taken::Submitted(7));
    let event = unsafe { windows::Win32::System::Threading::CreateEventW(None, false, false, None) }.unwrap();
    unsafe { fence.SetEventOnCompletion(7, event) }.unwrap();
    unsafe { windows::Win32::System::Threading::WaitForSingleObject(event, u32::MAX) };
    assert_eq!(messages(&info), Vec::<String>::new(), "record and execute");
    let mut at: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&mut at)) }.unwrap();
    let texels = unsafe { std::slice::from_raw_parts(at.cast::<f32>(), (size / 4) as usize) };
    let last = (63 * 256 + 255) * 2;
    assert_eq!((texels[0], texels[1], texels[last], texels[last + 1]), (0.5, -2.0, 0.5, -2.0));
    unsafe { buffer.Unmap(0, None) };
    // Mode 0, first use of the texture in the context: the engine records the
    // clear with no barrier on this list; its transition into RENDER_TARGET is a
    // first-use record that the submission resolves on the fixup context,
    // recorded after this list and executed before it. The clear-end copy
    // brackets the copy with its own barriers and leaves the texture in
    // RENDER_TARGET, where the engine tracks it.
    unsafe { alloc.Reset() }.unwrap();
    unsafe { list.Reset(&alloc, None) }.unwrap();
    let (entry, _) = readback::of(parent).unwrap();
    unsafe { list.ClearRenderTargetView(rtv, &[1.5, 3.0, 0.0, 0.0], None) };
    super::readback_write_end::emit_clear_copy(&list, parent, &child);
    readback::recorded(entry, 0xC000, 2);
    assert_eq!(readback::write_open(parent), Some(false));
    // A second clear in the same layout: the engine records no barrier.
    unsafe { list.ClearRenderTargetView(rtv, &[4.0, 5.0, 0.0, 0.0], None) };
    super::readback_write_end::emit_clear_copy(&list, parent, &child);
    // The fixup list, recorded now: SHADER_RESOURCE -> RENDER_TARGET.
    let fixup_alloc: ID3D12CommandAllocator =
        unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let fixup: ID3D12GraphicsCommandList7 =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &fixup_alloc, None) }.unwrap();
    let to_target = barrier([SR, RT], [ps, rt_sync], [sr_access, rt_access]);
    super::barrier_groups::emit_textures(&fixup, std::slice::from_ref(&super::barrier_groups::host_texture(&to_target)));
    unsafe { fixup.Close() }.unwrap();
    unsafe { list.Close() }.unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(fixup.cast().unwrap()), Some(list.cast().unwrap())]) };
    unsafe { queue.Signal(&fence, 8) }.unwrap();
    unsafe { fence.SetEventOnCompletion(8, event) }.unwrap();
    unsafe { windows::Win32::System::Threading::WaitForSingleObject(event, u32::MAX) };
    assert_eq!(messages(&info), Vec::<String>::new(), "the clear-end copies");
    let mut at: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&mut at)) }.unwrap();
    let texels = unsafe { std::slice::from_raw_parts(at.cast::<f32>(), (size / 4) as usize) };
    assert_eq!((texels[0], texels[1], texels[last], texels[last + 1]), (4.0, 5.0, 4.0, 5.0));
    unsafe { buffer.Unmap(0, None) };
    assert!(readback::unregister(parent));
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
}

/// The live stop's shape on an async compute list: a UAV write (a UAV clear
/// of a 256-wide R32_FLOAT texture), then `UNORDERED_ACCESS ->
/// SHADER_RESOURCE` (`ALL_SHADING` both sides, every subresource) recorded by
/// `barrier_readback::record` on the compute list, executed on a compute
/// queue and fenced there: the child holds the cleared texels, the take
/// names the compute clock, and the debug layer (GPU-based validation on)
/// reports nothing for the barriers and the copy on a compute queue.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn a_compute_list_ends_the_write_with_the_copy_on_the_debug_layer() {
    let (device, info) = debug_device();
    let texture = committed(&device, D3D12_HEAP_TYPE_DEFAULT, &texture_desc(256, DXGI_FORMAT_R32_FLOAT), D3D12_RESOURCE_STATE_COMMON);
    let (child, size) = readback::footprint(&device, &texture, readback::Rows::Packed).unwrap();
    let buffer_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let buffer = committed(&device, D3D12_HEAP_TYPE_READBACK, &buffer_desc, D3D12_RESOURCE_STATE_COPY_DEST);
    let parent = texture.as_raw();
    readback::register(parent, readback::Child { buffer: buffer.as_raw(), ..child }).unwrap();
    let (at, child) = readback::of(parent).unwrap();
    let heap_desc = |flags| D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        Flags: flags,
        ..Default::default()
    };
    let visible: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&heap_desc(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE)) }.unwrap();
    let cpu_only: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&heap_desc(D3D12_DESCRIPTOR_HEAP_FLAG_NONE)) }.unwrap();
    let (gpu, cpu) = unsafe { (visible.GetGPUDescriptorHandleForHeapStart(), cpu_only.GetCPUDescriptorHandleForHeapStart()) };
    let visible_cpu = unsafe { visible.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateUnorderedAccessView(&texture, None, None, visible_cpu) };
    unsafe { device.CreateUnorderedAccessView(&texture, None, None, cpu) };
    let kind = D3D12_COMMAND_LIST_TYPE_COMPUTE;
    let queue: ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }) }.unwrap();
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(kind) }.unwrap();
    let list: ID3D12GraphicsCommandList7 = unsafe { device.CreateCommandList(0, kind, &alloc, None) }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let barrier = |layout: [u32; 2], sync: [u32; 2], access: [u32; 2]| ConsoleTexture {
        sync,
        access,
        layout,
        resource: parent,
        range: [u32::MAX, 0, 0, 0, 0, 0],
        flags: 0,
    };
    let (none, all_shading) = (D3D12_BARRIER_SYNC_NONE.0 as u32, D3D12_BARRIER_SYNC_ALL_SHADING.0 as u32);
    let clear = D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW.0 as u32;
    let (no_access, uav, sr_access) = (
        D3D12_BARRIER_ACCESS_NO_ACCESS.0 as u32,
        D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32,
        D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0 as u32,
    );
    // Enter the write: COMMON -> UNORDERED_ACCESS (no copy), clear.
    record(&list, &barrier([0, UA], [none, clear], [no_access, uav]), at, child, 0xC800, 1, false);
    unsafe { list.SetDescriptorHeaps(&[Some(visible.clone())]) };
    unsafe { list.ClearUnorderedAccessViewFloat(gpu, cpu, &texture, &[0.25, 0.0, 0.0, 0.0], &[]) };
    // The live shape: ALL_SHADING both sides, UAV -> SRV.
    let ends = barrier([UA, SR], [clear | all_shading, all_shading], [uav, sr_access]);
    assert!(record(&list, &ends, at, child, 0xC800, 1, false), "the write end records the copy");
    unsafe { list.Close() }.unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]) };
    unsafe { queue.Signal(&fence, 3) }.unwrap();
    readback::stamp_on(at, 0xC800, 1, 1, 3);
    assert_eq!(readback::take(parent), Taken::Compute { clock: 1, value: 3 });
    let event = unsafe { windows::Win32::System::Threading::CreateEventW(None, false, false, None) }.unwrap();
    unsafe { fence.SetEventOnCompletion(3, event) }.unwrap();
    unsafe { windows::Win32::System::Threading::WaitForSingleObject(event, u32::MAX) };
    assert_eq!(messages(&info), Vec::<String>::new(), "record and execute on a compute queue");
    let mut at: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&mut at)) }.unwrap();
    let texels = unsafe { std::slice::from_raw_parts(at.cast::<f32>(), (size / 4) as usize) };
    assert_eq!((texels[0], texels[63 * 256 + 255]), (0.25, 0.25));
    unsafe { buffer.Unmap(0, None) };
    assert!(readback::unregister(parent));
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
}

/// The slot textures' shape with async compute on: a UAV write on the
/// engine's compute context (here a UAV clear of a 128x128 R16G16_UINT
/// texture in the UAV layout), then the write-end copy
/// (`readback_write_end::emit_copy`) on the same compute list, executed on a
/// compute queue and fenced there: the child holds the written texels, the
/// take names the compute clock, the texture is back in the UAV layout (a
/// second write and copy follow), and the debug layer reports nothing.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn the_write_end_copy_on_a_compute_list_on_the_debug_layer() {
    let (device, info) = debug_device();
    let mut desc = texture_desc(128, DXGI_FORMAT_R16G16_UINT);
    desc.Height = 128;
    let texture = committed(&device, D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COMMON);
    let (child, size) = readback::footprint(&device, &texture, readback::Rows::Packed).unwrap();
    let buffer_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let buffer = committed(&device, D3D12_HEAP_TYPE_READBACK, &buffer_desc, D3D12_RESOURCE_STATE_COPY_DEST);
    let parent = texture.as_raw();
    readback::register(parent, readback::Child { buffer: buffer.as_raw(), at_write_end: true, ..child }).unwrap();
    let (at, child) = readback::at_write_end(parent).unwrap();
    let heap_desc = |flags| D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        Flags: flags,
        ..Default::default()
    };
    let visible: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&heap_desc(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE)) }.unwrap();
    let cpu_only: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&heap_desc(D3D12_DESCRIPTOR_HEAP_FLAG_NONE)) }.unwrap();
    let (gpu, cpu) = unsafe { (visible.GetGPUDescriptorHandleForHeapStart(), cpu_only.GetCPUDescriptorHandleForHeapStart()) };
    unsafe { device.CreateUnorderedAccessView(&texture, None, None, visible.GetCPUDescriptorHandleForHeapStart()) };
    unsafe { device.CreateUnorderedAccessView(&texture, None, None, cpu) };
    let kind = D3D12_COMMAND_LIST_TYPE_COMPUTE;
    let queue: ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }) }.unwrap();
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(kind) }.unwrap();
    let list: ID3D12GraphicsCommandList7 = unsafe { device.CreateCommandList(0, kind, &alloc, None) }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    // Enter the write layout: COMMON -> UNORDERED_ACCESS.
    let enter = ConsoleTexture {
        sync: [
            D3D12_BARRIER_SYNC_NONE.0 as u32,
            (D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW.0 | D3D12_BARRIER_SYNC_COMPUTE_SHADING.0) as u32,
        ],
        access: [D3D12_BARRIER_ACCESS_NO_ACCESS.0 as u32, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32],
        layout: [0, UA],
        resource: parent,
        range: [u32::MAX, 0, 0, 0, 0, 0],
        flags: 0,
    };
    super::barrier_groups::emit_textures(&list, std::slice::from_ref(&enter));
    unsafe { list.SetDescriptorHeaps(&[Some(visible.clone())]) };
    // Two writes, each with its write-end copy: the second proves the first
    // left the texture in the layout the next write needs.
    for value in [3u32, 7] {
        unsafe { list.ClearUnorderedAccessViewUint(gpu, cpu, &texture, &[value, value + 1, 0, 0], &[]) };
        super::readback_write_end::emit_copy(&list, parent, &child);
    }
    readback::recorded(at, 0xC900, 1);
    unsafe { list.Close() }.unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]) };
    unsafe { queue.Signal(&fence, 5) }.unwrap();
    readback::stamp_on(at, 0xC900, 1, 1, 5);
    assert_eq!(readback::take(parent), Taken::Compute { clock: 1, value: 5 });
    let event = unsafe { windows::Win32::System::Threading::CreateEventW(None, false, false, None) }.unwrap();
    unsafe { fence.SetEventOnCompletion(5, event) }.unwrap();
    unsafe { windows::Win32::System::Threading::WaitForSingleObject(event, u32::MAX) };
    assert_eq!(messages(&info), Vec::<String>::new(), "record and execute on a compute queue");
    let mut at: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&mut at)) }.unwrap();
    // Packed rows: 128 texels of two u16 per row.
    let texels = unsafe { std::slice::from_raw_parts(at.cast::<u16>(), (size / 2) as usize) };
    assert_eq!((texels[0], texels[1], texels[2 * (127 * 128 + 127)], texels[2 * (127 * 128 + 127) + 1]), (7, 8, 7, 8));
    unsafe { buffer.Unmap(0, None) };
    assert!(readback::unregister(parent));
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(event) };
}

/// The write-end copy's two barriers bracket the copy and return the texture
/// to the layout the engine tracks (UAV), on subresource 0 only; a pointer
/// that is not a console list is refused before anything is read from it.
#[test]
fn the_write_end_copy_returns_the_texture_to_its_write_layout() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_LAYOUT_COPY_SOURCE,
        D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS, D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COPY,
    };
    let texture = 0x7700_0000usize as *mut std::ffi::c_void;
    let [to_copy, back] = super::readback_write_end::barriers(texture);
    let (ua, source) = (D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS.0 as u32, D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32);
    assert_eq!(to_copy.layout, [ua, source]);
    assert_eq!(back.layout, [source, ua]);
    assert_eq!(to_copy.sync, [D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32, D3D12_BARRIER_SYNC_COPY.0 as u32]);
    assert_eq!(to_copy.access, [D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32]);
    assert_eq!(back.sync, [to_copy.sync[1], to_copy.sync[0]]);
    assert_eq!(to_copy.range, [0, 1, 0, 1, 0, 1]);
    assert_eq!((to_copy.flags, back.flags, back.resource), (0, 0, texture));
    let foreign = [0usize; 4];
    let refused = unsafe { super::record_write_end_copy(foreign.as_ptr() as *mut _, texture) };
    assert_eq!(refused, Err(super::readback_write_end::LIST_FOREIGN));
    let refused = unsafe { super::record_write_end_copy(std::ptr::null_mut(), texture) };
    assert_eq!(refused, Err(super::readback_write_end::LIST_FOREIGN));
    let refused = unsafe { super::record_produced_copy(foreign.as_ptr() as *mut _, texture) };
    assert_eq!(refused, Err(super::readback_write_end::LIST_FOREIGN));
    assert_eq!(super::readback_write_end::NO_PRODUCED_CHILD.name(), "texture-readback-produced-no-child");
}

/// The write-end copy's barriers are legal on a compute list (Enhanced
/// Barriers spec): both layouts are ones a compute queue may transition (no
/// `RENDER_TARGET`, depth or `DIRECT_QUEUE_*` layout) and every sync scope is
/// a compute-queue one (no draw, pixel or render-target stage).
#[test]
fn the_write_end_copy_barriers_are_compute_queue_ones() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COMMON,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_GENERIC_READ, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_UNORDERED_ACCESS,
        D3D12_BARRIER_LAYOUT_COPY_DEST, D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_GENERIC_READ,
        D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS, D3D12_BARRIER_SYNC_ALL,
        D3D12_BARRIER_SYNC_ALL_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COPY,
        D3D12_BARRIER_SYNC_NON_PIXEL_SHADING,
    };
    let compute_layouts = [
        D3D12_BARRIER_LAYOUT_COMMON,
        D3D12_BARRIER_LAYOUT_GENERIC_READ,
        D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
        D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
        D3D12_BARRIER_LAYOUT_COPY_SOURCE,
        D3D12_BARRIER_LAYOUT_COPY_DEST,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_COMMON,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_GENERIC_READ,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_UNORDERED_ACCESS,
    ]
    .map(|l| l.0 as u32);
    let compute_syncs = (D3D12_BARRIER_SYNC_ALL.0
        | D3D12_BARRIER_SYNC_ALL_SHADING.0
        | D3D12_BARRIER_SYNC_NON_PIXEL_SHADING.0
        | D3D12_BARRIER_SYNC_COMPUTE_SHADING.0
        | D3D12_BARRIER_SYNC_COPY.0) as u32;
    let texture = 0x7750_0000usize as *mut std::ffi::c_void;
    let [to_copy, back] = super::readback_write_end::barriers(texture);
    for barrier in [to_copy, back] {
        for layout in barrier.layout {
            assert!(compute_layouts.contains(&layout), "layout {layout} on a compute queue");
        }
        for sync in barrier.sync {
            assert!(sync != 0 && sync & !compute_syncs == 0, "sync {sync:#x} on a compute queue");
        }
    }
    // The pair leaves the texture where it found it: the next Dispatch on
    // the same compute list writes it as a UAV.
    assert_eq!(to_copy.layout[0], back.layout[1]);
    assert_eq!(to_copy.layout[0], D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS.0 as u32);
}

/// Mode 0's clear-end copy: the barriers leave and return to
/// `RENDER_TARGET` around the copy (render-target writes before the copy's
/// read), subresource 0 only; the console entry refuses a foreign list.
#[test]
fn the_clear_end_copy_leaves_and_returns_to_the_render_target_layout() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_RENDER_TARGET, D3D12_BARRIER_LAYOUT_COPY_SOURCE,
        D3D12_BARRIER_SYNC_COPY,
    };
    let texture = 0x7760_0000usize as *mut std::ffi::c_void;
    let [to_copy, back] = super::readback_write_end::clear_barriers(texture);
    let source = D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32;
    assert_eq!((to_copy.layout, back.layout), ([RT, source], [source, RT]));
    let (target, copy) = (D3D12_BARRIER_SYNC_RENDER_TARGET.0 as u32, D3D12_BARRIER_SYNC_COPY.0 as u32);
    assert_eq!((to_copy.sync, back.sync), ([target, copy], [copy, target]));
    let (written, read) = (D3D12_BARRIER_ACCESS_RENDER_TARGET.0 as u32, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);
    assert_eq!((to_copy.access, back.access), ([written, read], [read, written]));
    assert_eq!((to_copy.range, to_copy.flags, back.resource), ([0, 1, 0, 1, 0, 1], 0, texture));
    let refused = unsafe { super::record_clear_end_copy(std::ptr::null_mut(), texture) };
    assert_eq!(refused, Err(super::readback_write_end::LIST_FOREIGN));
}

/// A write-end buffer child: before any copy the read takes the create's
/// content; a copy in an open recording leaves the previous submitted copy
/// as the one to wait for; a submitted copy is the one; a copy recorded
/// while the previous one sits in another unsubmitted recording is refused.
#[test]
fn a_buffer_child_read_waits_for_the_copy_the_child_holds() {
    use readback::Settled;
    let parent = 0x7710_0000usize as *mut std::ffi::c_void;
    readback::register(parent, readback::buffer_child(0x7720_0000usize as *mut _, 0x1000)).unwrap();
    let (at, child) = readback::at_write_end(parent).expect("a write-end child");
    assert_eq!((child.format, child.width, child.height, child.row_pitch), (0, 0x1000, 1, 0x1000));
    assert_eq!(readback::of(parent), None, "never copied at a texture barrier");
    assert_eq!(readback::settled(parent), Settled::Initial);
    readback::recorded_buffer(at, 0xD000, 1).unwrap();
    assert_eq!(readback::settled(parent), Settled::Initial, "the GPU has not seen the copy");
    readback::stamp(at, 0xD000, 1, 11);
    assert_eq!(readback::settled(parent), Settled::Wait(11));
    readback::recorded_buffer(at, 0xD000, 2).unwrap();
    assert_eq!(readback::settled(parent), Settled::Wait(11), "the open copy: the previous one");
    assert_eq!(readback::recorded_buffer(at, 0xD000, 3), Err(readback::OVERLAP));
    readback::recorded_buffer(at, 0xD000, 2).unwrap();
    readback::stamp(at, 0xD000, 2, 12);
    assert_eq!(readback::settled(parent), Settled::Wait(12));
    assert!(readback::unregister(parent));
    assert_eq!(readback::settled(parent), Settled::Unregistered);
}

/// The buffer barriers around the write-end copy: UAV writes of the Dispatch
/// to the copy read, then back to UAV; whole buffer.
#[test]
fn the_write_end_buffer_copy_returns_the_buffer_to_uav() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        D3D12_BARRIER_SYNC_COPY,
    };
    let buffer = 0x7730_0000usize as *mut std::ffi::c_void;
    let [to_copy, back] = super::readback_write_end::buffer_barriers(buffer);
    let (compute, copy) = (D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32, D3D12_BARRIER_SYNC_COPY.0 as u32);
    let (uav, read) = (D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);
    assert_eq!((to_copy.sync, to_copy.access), ([compute, copy], [uav, read]));
    assert_eq!((back.sync, back.access), ([copy, compute], [read, uav]));
    assert_eq!((to_copy.offset, to_copy.size, back.resource), (0, u64::MAX, buffer));
    let refused = unsafe { super::record_write_end_buffer_copy(std::ptr::null_mut(), buffer) };
    assert_eq!(refused, Err(super::readback_write_end::LIST_FOREIGN));
}

/// The engine's copy into a latest-completed readback lands in the next target;
/// a copy on a compute list or past one target is refused by name; any other
/// destination is left as it is.
#[test]
fn a_copy_into_a_latest_readback_takes_its_next_target() {
    use super::copy_readback::{FOOTPRINT, LIST_KIND, retarget};
    use super::copy_texture::{ConsoleFootprint, CopyEnd, TextureCopy};
    // Its own address: the child table is the process's, shared by every test.
    let staging = 0x6900_0000usize;
    let footprint = ConsoleFootprint { offset: 0, format: 2, width: 5, height: 1, depth: 1, row_pitch: 256 };
    let copy = |f: ConsoleFootprint| TextureCopy {
        dst: CopyEnd::Footprint { resource: staging, footprint: f },
        at: [0; 3],
        src: CopyEnd::Subresource { resource: 0x7A00_0000, index: 0 },
        src_box: None,
    };
    let child = readback::Child {
        buffer: staging as *mut _,
        format: 2,
        width: 5,
        height: 1,
        row_pitch: 256,
        at_write_end: false,
        slot_stride: 512,
        offset: 0,
        mapped: 0x1000,
    };
    let mut plain = copy(footprint);
    assert_eq!(retarget(&mut plain, true), Ok(None), "not a latest readback");
    readback::register_latest(staging as *mut _, child, false).unwrap();
    let offset = |c: &TextureCopy| match c.dst {
        CopyEnd::Footprint { footprint, .. } => footprint.offset,
        CopyEnd::Subresource { .. } => u64::MAX,
    };
    let mut first = copy(footprint);
    let (at, target) = retarget(&mut first, true).unwrap().expect("a latest readback");
    assert_eq!((offset(&first), target), (0, 0));
    readback::recorded_target(at, target, 0xF000, 1);
    let mut second = copy(footprint);
    retarget(&mut second, true).unwrap();
    assert_eq!(offset(&second), 512, "the other target");
    assert_eq!(retarget(&mut copy(footprint), false), Err(LIST_KIND));
    let past = ConsoleFootprint { height: 3, ..footprint };
    assert_eq!(retarget(&mut copy(past), true), Err(FOOTPRINT));
    assert!(readback::unregister(staging as *mut _));
}

/// The photo's order on one direct list, on WARP: the target is drawn (a
/// clear), the engine's request moves it to `COPY_SOURCE`, the copy with no
/// barrier of its own lands in the child at the padded footprint rows.
#[test]
fn the_requested_copy_follows_the_draw_into_padded_rows_on_warp() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let mut desc = texture_desc(100, DXGI_FORMAT_R8G8B8A8_UNORM);
    desc.Height = 60;
    desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    let texture = committed(&device, D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COMMON);
    let (child, size) = readback::footprint(&device, &texture, readback::Rows::Footprint).unwrap();
    assert_eq!((child.row_pitch, child.height), (512, 60));
    let buffer_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let buffer = committed(&device, D3D12_HEAP_TYPE_READBACK, &buffer_desc, D3D12_RESOURCE_STATE_COPY_DEST);
    let child = readback::Child { buffer: buffer.as_raw(), at_write_end: true, ..child };
    let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
    let heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: 1,
            ..Default::default()
        })
    }
    .unwrap();
    let rtv = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateRenderTargetView(&texture, None, rtv) };
    let queue: ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }) }.unwrap();
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(kind) }.unwrap();
    let list: ID3D12GraphicsCommandList7 = unsafe { device.CreateCommandList(0, kind, &alloc, None) }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let (none, target, copy) =
        (D3D12_BARRIER_SYNC_NONE.0 as u32, D3D12_BARRIER_SYNC_RENDER_TARGET.0 as u32, D3D12_BARRIER_SYNC_COPY.0 as u32);
    let (no, written, read) = (
        D3D12_BARRIER_ACCESS_NO_ACCESS.0 as u32,
        D3D12_BARRIER_ACCESS_RENDER_TARGET.0 as u32,
        D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32,
    );
    let enter = ConsoleTexture {
        sync: [none, target],
        access: [no, written],
        layout: [0, RT],
        resource: texture.as_raw(),
        range: [u32::MAX, 0, 0, 0, 0, 0],
        flags: 0,
    };
    let request = ConsoleTexture {
        sync: [target, copy],
        access: [written, read],
        layout: [RT, D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32],
        ..enter
    };
    super::barrier_groups::emit_textures(&list, std::slice::from_ref(&enter));
    unsafe { list.ClearRenderTargetView(rtv, &[1.0, 0.0, 0.2, 1.0], None) };
    super::barrier_groups::emit_textures(&list, std::slice::from_ref(&request));
    super::readback_write_end::emit_requested_copy(&list, texture.as_raw(), &child);
    unsafe { list.Close() }.unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]) };
    unsafe { queue.Signal(&fence, 1) }.unwrap();
    // A null event: the call returns once the value completed.
    unsafe { fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()) }.unwrap();
    let mut at: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&mut at)) }.unwrap();
    let bytes = unsafe { std::slice::from_raw_parts(at.cast::<u8>(), size as usize) };
    let last = 59 * 512 + 99 * 4;
    assert_eq!((&bytes[..4], &bytes[last..last + 4]), (&[255, 0, 51, 255][..], &[255, 0, 51, 255][..]));
    unsafe { buffer.Unmap(0, None) };
}

/// A pointer that is no console list is refused before anything is read.
#[test]
fn the_requested_copy_refuses_a_foreign_list() {
    let texture = 0x7D00_2000usize as *mut std::ffi::c_void;
    let refused = unsafe { super::record_requested_copy(std::ptr::null_mut(), texture) };
    assert_eq!(refused, Err(super::readback_write_end::LIST_FOREIGN));
}
