//! The ledger's sums, lines and steps, and the destruction callback on the
//! software device.

use super::*;

const MIB: u64 = 1 << 20;

fn some() -> [Row; COUNT] {
    let mut rows = [Row::default(); COUNT];
    let mut put = |item: Item, live, bytes| rows[item as usize] = Row { live, made: live, bytes, ..Row::default() };
    put(Item::Arena, 1, 247 * MIB);
    put(Item::Staging, 1, 64 * MIB);
    put(Item::Storage, 1, 64 * MIB);
    put(Item::GpuUpload, 9, 256 * MIB);
    put(Item::TitleDirect, 300, 0);
    put(Item::Pipelines, 77_000, 0);
    put(Item::CpuHeaps, 5, 3 * MIB);
    rows
}

#[test]
fn the_table_of_items_is_in_the_order_of_the_enum() {
    assert!(ITEMS.iter().enumerate().all(|(i, (item, ..))| *item as usize == i));
    assert!(RISES.iter().enumerate().all(|(i, (rise, _))| *rise as usize == i));
    assert!(COUNT <= 256, "an item fits the callback's byte");
}

#[test]
fn the_line_splits_the_total() {
    assert_eq!(
        short(2242 * MIB, &some(), &[350 * MIB as i64, 0, 421 * MIB as i64, -(50 * MIB as i64)]),
        "shared memory 2242 MiB = known 375 (descriptor arena 247, staging ring 64, DirectStorage staging ~64) \
         + the driver's command memory and the rest 1867; held by the driver for: 300 title direct allocators, 77000 pipelines; \
         the rest rose 350 while only pipelines were made, 421 while both were made, -50 while neither was made"
    );
    let mut rows = some();
    rows[Item::CommandTitle as usize].bytes = 941 * MIB;
    let measured = short(2242 * MIB, &rows, &[0; 4]);
    assert!(measured.contains("command memory: title lists ~941) + without a name 926;"), "{measured}");
    assert_eq!(short(0, &[Row::default(); COUNT], &[0; 4]), "shared memory 0 MiB = known 0 + the driver's command memory and the rest 0");
}

#[test]
fn the_table_says_how_each_figure_is_known() {
    let mut rows = some();
    rows[Item::TitleDirect as usize].moved = 6 * MIB as i64;
    rows[Item::TitleDirect as usize].bracketed = 300;
    let text = table(&rows, 2);
    for part in [
        "[descriptor arena: live 1 made 1 KiB 252928 exact]",
        "[DirectStorage staging: live 1 made 1 KiB 65536 derived]",
        "[title direct allocators: live 300 made 300 total moved 6144 KiB around 300 count]",
        "[CPU-written card memory: live 9 made 9 KiB 262144 exact not in the sum]",
        "ends not told: 2",
    ] {
        assert!(text.contains(part), "{part} is not in\n{text}");
    }
    assert!(!text.contains("video planes"), "an item without a figure is left out");
}

#[test]
fn a_rise_is_booked_under_what_was_made() {
    let before = some();
    let with = |items: &[Item]| {
        let mut rows = before;
        items.iter().for_each(|&i| rows[i as usize].made += 1);
        Rise::of(&before, &rows)
    };
    assert_eq!(with(&[]), Rise::Neither);
    assert_eq!(with(&[Item::Pipelines]), Rise::Pipelines);
    assert_eq!(with(&[Item::UploadCopy]), Rise::Allocators);
    assert_eq!(with(&[Item::TitleCompute, Item::Pipelines]), Rise::Both);
    assert_eq!(with(&[Item::QueryHeaps]), Rise::Neither);
}

#[test]
fn a_line_at_each_step_and_then_only_on_growth() {
    let mut ledger = Ledger::default();
    let mut rows = some();
    let (pipelines, world) = (Step::Pipelines as u64, Step::World as u64);
    let mut step = |ms, mib: u64, rows: &[Row; COUNT], reached| ledger.step(ms, mib * MIB, rows, reached);
    assert_eq!(step(0, 400, &rows, 0).as_deref(), Some("after the device opened"));
    assert_eq!(step(1_000, 440, &rows, 0), None, "40 MiB are no news");
    assert_eq!(step(2_000, 800, &rows, pipelines).as_deref(), Some("after the pipelines were loaded"));
    assert_eq!(step(3_000, 864, &rows, pipelines), None, "64 MiB exactly are no news");
    assert_eq!(step(4_000, 1_300, &rows, pipelines | world).as_deref(), Some("after the first world frame"));
    assert_eq!(step(5_000, 1_365, &rows, pipelines | world).as_deref(), Some("grew: the part without an item"));
    assert_eq!(step(6_000, 900, &rows, pipelines | world), None, "it fell");
    assert_eq!(step(7_000, 1_365, &rows, pipelines | world), None, "back where it was told");
    assert_eq!(step(34_000, 1_365, &rows, pipelines | world).as_deref(), Some("30 s into the world"));
    assert_eq!(step(90_000, 1_365, &rows, pipelines | world), None);
    rows[Item::Staging as usize].bytes += 65 * MIB;
    assert_eq!(step(91_000, 1_430, &rows, pipelines | world).as_deref(), Some("grew: staging ring"));
}

/// The runtime tells when an object ends, whoever released it last.
#[test]
fn an_object_leaves_the_figures_when_it_is_destroyed() {
    use windows::Win32::Graphics::Direct3D12::*;
    let device = crate::texture::gpu_detile::tests::warp_device();
    let row = || rows()[Item::Upscaler as usize];
    let before = row();
    // SAFETY: a live device; the descriptions are complete.
    let made: [windows::core::IUnknown; 3] = unsafe {
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY).unwrap();
        object(Item::Upscaler, &allocator, 0);
        let desc = D3D12_DESCRIPTOR_HEAP_DESC { NumDescriptors: 4, ..Default::default() };
        let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&desc).unwrap();
        object(Item::Upscaler, &heap, 128);
        let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 8, NodeMask: 0 };
        let mut queries: Option<ID3D12QueryHeap> = None;
        device.CreateQueryHeap(&desc, &mut queries).unwrap();
        let queries = queries.unwrap();
        object(Item::Upscaler, &queries, 64);
        [allocator.cast().unwrap(), heap.cast().unwrap(), queries.cast().unwrap()]
    };
    assert_eq!((row().live, row().bytes), (before.live + 3, before.bytes + 192));
    let kept = made[1].clone();
    drop(made);
    assert_eq!((row().live, row().bytes), (before.live + 1, before.bytes + 128), "one reference is left");
    drop(kept);
    assert_eq!((row().live, row().bytes), (before.live, before.bytes));
    assert_eq!(UNWATCHED.load(Ordering::Relaxed), 0);
}

#[test]
fn a_loading_screen_that_ends_is_the_world_step() {
    // Its own memory: other tests put the process's loading screens up and down.
    let loaded = AtomicU64::new(0);
    assert!(!world_follows(&loaded, false), "no loading screen was up yet");
    assert!(!world_follows(&loaded, true));
    assert!(world_follows(&loaded, false));
}

/// Ignored micro-benchmark: one reading without its line.
#[test]
#[ignore = "benchmark"]
fn bench_reading() {
    let mut ledger = Ledger::default();
    let start = std::time::Instant::now();
    for i in 0..10_000 {
        std::hint::black_box(ledger.step(i, 0, &rows(), 0));
    }
    eprintln!("shared_ledger: {:.2} us a reading", start.elapsed().as_nanos() as f64 / 1e7);
}

#[test]
fn the_drivers_card_memory_rises_under_what_was_made() {
    let mut ledger = Ledger::default();
    let mut rows = [Row::default(); COUNT];
    rows[Item::SwapChain as usize].bytes = 42 * MIB;
    assert_eq!(ledger.step_card(1042 * MIB, 600 * MIB, &rows), [0; 4], "the first reading has no before");
    ledger.step(0, 0, &rows, 0);
    // 100 MiB more in the card, 30 of them in our own heaps.
    rows[Item::Pipelines as usize].made = 9;
    assert_eq!(ledger.step_card(1142 * MIB, 630 * MIB, &rows), [70 * MIB as i64, 0, 0, 0]);
}
