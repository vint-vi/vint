//! The arena's heaps on the software device: the sizes the title asks for, the
//! memory types, the bytes both ways through each buffer over both memories,
//! and the refusals.
//! With `--features test-debug-layer` the debug layer checks every call.

use enginehook_contract::plan::{ArenaPlan, BufferFlags, Lifetime};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::*;

use super::arena_heap::{self, ArenaHost, CPU_ALIGNMENT, Run, VIEW_BASES, VIEW_LEAD, runs, supported};
use crate::texture::gpu_detile::tests::{print_debug_messages, warp_device};

const UAV: BufferFlags = BufferFlags { unordered_access: true, deny_shader_resource: false };

fn plan(before: u64, ram: u64) -> ArenaPlan {
    ArenaPlan::new(before, ram, UAV, Lifetime::Process).expect("a plan")
}

/// Runs `record` on a direct queue and waits for its end.
fn run(device: &ID3D12Device, record: impl FnOnce(&ID3D12GraphicsCommandList)) {
    // SAFETY: plain creates on a live device; the wait ends the only work.
    unsafe {
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        record(&list);
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, HANDLE::default()).unwrap();
        device.GetDeviceRemovedReason().unwrap();
    }
}

fn readback(device: &ID3D12Device, bytes: u64) -> (ID3D12Resource, *const u32) {
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let mut buffer: Option<ID3D12Resource> = None;
    let mut at = std::ptr::null_mut();
    // SAFETY: a complete description, local out slots; mapped for the test.
    unsafe {
        let desc = arena_heap::buffer_desc(bytes, BufferFlags::default());
        device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer).unwrap();
        let buffer = buffer.unwrap();
        buffer.Map(0, None, Some(&mut at)).unwrap();
        (buffer, at as *const u32)
    }
}

fn word(host: &ArenaHost, offset: usize) -> *mut u32 {
    (host.cpu + offset) as *mut u32
}

#[test]
fn the_cards_reads_and_writes_are_the_bytes_the_cpu_sees() {
    let device = warp_device();
    // The title's own sizes: 21 MiB ahead of R3, 230 MiB and the tail from it,
    // 16 MiB on the card.
    let plan = plan(0x150_0000, 0xE60_0000 + 0x1_0000).with_video(16 << 20).unwrap();
    let host = arena_heap::make(&device, &plan).expect("the arena");
    assert_eq!((host.cpu - plan.before() as usize) % CPU_ALIGNMENT, 0);
    assert_eq!(host.gpu_va % 0x1_0000, 0, "constants are aligned from the arena's start");
    // SAFETY: a live heap.
    let desc = unsafe { host.ram().GetDesc() };
    assert_eq!(desc.SizeInBytes, plan.ram_heap());
    assert_eq!(desc.Properties.CPUPageProperty, D3D12_CPU_PAGE_PROPERTY_WRITE_BACK);
    assert_eq!(desc.Properties.MemoryPoolPreference, D3D12_MEMORY_POOL_L0);
    // SAFETY: a live heap.
    let desc = unsafe { host.video().expect("the card's part").GetDesc() };
    assert_eq!((desc.SizeInBytes, desc.Properties.Type), (plan.video(), D3D12_HEAP_TYPE_GPU_UPLOAD));
    assert_eq!(host.video_cpu() % CPU_ALIGNMENT, 0);
    // Fresh memory reads zero, from R1 to the tail and on the card.
    let first = host.cpu - plan.before() as usize;
    for (from, bytes) in [(first, plan.ram_heap()), (host.video_cpu(), plan.video())] {
        for at in (from..from + bytes as usize).step_by(0x1000) {
            // SAFETY: inside a mapped heap.
            assert_eq!(unsafe { (at as *const u64).read_volatile() }, 0);
        }
    }
    let last = plan.ram() as usize - 4;
    let card = |offset: usize| (host.video_cpu() + offset) as *mut u32;
    // First and last word of each memory as the buffer shows them.
    let places = [0x100, last as u64, plan.ram(), plan.buffer() - 4];
    // SAFETY: inside the mapped heap, before the work below is submitted.
    unsafe {
        word(&host, 0x100).write_volatile(11);
        word(&host, last).write_volatile(12);
        card(0).write_volatile(14);
        card(plan.video() as usize - 4).write_volatile(15);
    }
    let (out, seen) = readback(&device, 0x1_0000);
    let buffers = [&host.resource, &host.offset_views[0], &host.offset_views[1]];
    run(&device, |list| {
        // SAFETY: a recording list and offsets inside the buffers.
        unsafe {
            for (n, (buffer, lead)) in buffers.into_iter().zip(VIEW_BASES).enumerate() {
                for (k, at) in places.into_iter().enumerate() {
                    list.CopyBufferRegion(&out, (n * 4 + k) as u64 * 4, buffer, lead + at, 4);
                }
            }
        }
    });
    for n in 0..3 {
        // SAFETY: inside the mapped readback buffer; the work is over.
        let words: [u32; 4] = std::array::from_fn(|k| unsafe { seen.add(n * 4 + k).read_volatile() });
        assert_eq!(words, [11, 12, 14, 15], "buffer {n}");
    }
    // The card's own writes (draw counts, culled lists) are read by the CPU.
    // SAFETY: as above.
    unsafe { word(&host, 0x9_0000).write_volatile(13) };
    let source = committed_source(&device, 77);
    run(&device, |list| {
        // SAFETY: a recording list and offsets inside the buffers.
        unsafe {
            list.CopyBufferRegion(&host.resource, 0x9_0000, &source, 0, 4);
            list.CopyBufferRegion(&host.resource, plan.ram() + 0x9_0000, &source, 0, 4);
        }
    });
    // SAFETY: inside the mapped heap; the work is over.
    assert_eq!(unsafe { [word(&host, 0x9_0000).read_volatile(), card(0x9_0000).read_volatile()] }, [77, 77]);
    drop(host);
    print_debug_messages(&device);
}

/// The queue that maps the tiles lives until its work is over, and nothing else
/// in the making of an arena is against the rules.
#[test]
#[ignore = "makes its own device factory with the debug layer: run alone"]
fn the_making_of_an_arena_is_clean_on_the_warp_debug_layer() {
    let (device, info) = crate::texture::tests_first_use::debug_warp();
    let plan = plan(VIEW_LEAD, 0x20_0000).with_video(1 << 20).unwrap();
    let host = arena_heap::make(&device, &plan).expect("the arena");
    assert_eq!(crate::texture::tests_first_use::problems(&info), Vec::<String>::new());
    drop(host);
}

/// An upload buffer that starts with `value`.
fn committed_source(device: &ID3D12Device, value: u32) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
    let mut buffer: Option<ID3D12Resource> = None;
    let mut at = std::ptr::null_mut();
    // SAFETY: a complete description, local out slots, a write inside it.
    unsafe {
        let desc = arena_heap::buffer_desc(256, BufferFlags::default());
        device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut buffer).unwrap();
        let buffer = buffer.unwrap();
        buffer.Map(0, None, Some(&mut at)).unwrap();
        (at as *mut u32).write_volatile(value);
        buffer
    }
}

#[test]
fn a_shape_or_size_the_device_cannot_make_is_named() {
    let device = warp_device();
    let refused = |plan| arena_heap::make(&device, &plan).err();
    assert_eq!(refused(plan(VIEW_LEAD - 0x1_0000, 0x1_0000)), Some(arena_heap::SHAPE));
    assert_eq!(refused(plan(VIEW_LEAD, 1 << 46)), Some(arena_heap::MEMORY));
    assert_eq!(refused(plan(VIEW_LEAD, 0x1_0000).with_video(1 << 46).unwrap()), Some(arena_heap::VIDEO));
}

#[test]
fn a_card_without_the_tiles_or_without_writable_memory_is_named() {
    let (ram, card) = (plan(VIEW_LEAD, 0x1_0000), plan(VIEW_LEAD, 0x1_0000).with_video(0x1_0000).unwrap());
    assert_eq!(supported(&card, D3D12_TILED_RESOURCES_TIER_1, true), Err(arena_heap::TILED_TIER));
    assert_eq!(supported(&card, D3D12_TILED_RESOURCES_TIER_2, false), Err(arena_heap::GPU_UPLOAD));
    assert_eq!(supported(&card, D3D12_TILED_RESOURCES_TIER_2, true), Ok(()));
    assert_eq!(supported(&ram, D3D12_TILED_RESOURCES_TIER_4, false), Ok(()));
}

#[test]
fn every_buffer_shows_the_ram_from_its_start_and_then_the_card_memory() {
    let plan = plan(0x5_0000, 0x4_0000).with_video(0x3_0000).unwrap();
    let ram = |tile, from, tiles| Run { video: false, tile, from, tiles };
    let card = |tile| Run { video: true, tile, from: 0, tiles: 3 };
    assert_eq!(runs(&plan, VIEW_BASES[0]), [ram(0, 5, 4), card(4)]);
    assert_eq!(runs(&plan, VIEW_BASES[1]), [ram(0, 3, 6), card(6)]);
    assert_eq!(runs(&plan, VIEW_BASES[2]), [ram(0, 4, 5), card(5)]);
}

#[test]
fn a_plan_is_whole_granules_with_an_arena_in_it() {
    let new = |before, ram| ArenaPlan::new(before, ram, UAV, Lifetime::Process);
    assert_eq!(new(0x2_0000, 0x3_0000).map(|p| p.size()), Some(0x5_0000));
    assert_eq!(new(0x2_0001, 0x3_0000), None);
    assert_eq!(new(0x2_0000, 0x3_0010), None);
    assert_eq!(new(0x2_0000, 0), None);
    assert_eq!(new(u64::MAX & !0xFFFF, 0x1_0000), None);
    let card = |video| new(0x2_0000, 0x3_0000).unwrap().with_video(video);
    assert_eq!(card(0x1_0000).map(|p| (p.ram_heap(), p.buffer(), p.size())), Some((0x5_0000, 0x4_0000, 0x6_0000)));
    assert_eq!((card(0x1_0001), card(u64::MAX & !0xFFFF)), (None, None));
}
