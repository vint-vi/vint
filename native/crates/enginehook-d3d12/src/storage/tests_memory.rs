//! VINT, 2026-12-31. Synthetic WARP Direct texture pressure and shutdown.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Condvar;
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

use super::*;
use super::tests::{DLL_DIR, STAGING, serial, texture_128};

/// With a BC job stalled, the other queue must still dispatch a new
/// request. The time bounds only prevent the test itself from hanging.
#[test]
fn a_new_request_wakes_the_pump_while_a_bc_job_is_blocked() {
    use std::sync::mpsc::channel;
    let _serial = serial();
    let device = crate::resource::tests::ring_test_device();
    let (slow, fast) = (texture_128(&device), texture_128(&device));
    let storage = GpuStorage::open_mode(Path::new(DLL_DIR), &device, STAGING, 128, true).unwrap();
    let dst = Dst::Texture { first: 0, count: 1, top: 0 };
    let (began, started) = channel();
    let (release, gate) = channel();
    let gate = Mutex::new(gate);
    let first = storage.direct_texture(65536, dst, true, false, move |out| {
        began.send(()).map_err(|_| memory::INVALID)?;
        gate.lock().unwrap().recv_timeout(Duration::from_secs(10)).map_err(|_| memory::INVALID)?;
        out.fill(1);
        Ok(())
    }).unwrap();
    let value = storage.load(first.load(), Target::of(&slow, dst)).unwrap();
    storage.flush();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    // Leave time for the pump to see an empty queue after its first dispatch.
    std::thread::sleep(Duration::from_millis(20));
    let (began, started) = channel();
    let next = storage.direct_texture(65536, dst, false, true, move |out| {
        out.fill(2);
        began.send(()).map_err(|_| memory::INVALID)
    }).unwrap();
    let other = storage.load(next.load(), Target::of(&fast, dst)).unwrap();
    storage.flush();
    let independent = started.recv_timeout(Duration::from_secs(3));
    release.send(()).unwrap();
    storage.wait(LoadLane::TextureBc, value).unwrap();
    storage.wait(LoadLane::Textures, other).unwrap();
    assert!(independent.is_ok(), "the new request waited for an unrelated BC decode");
}

#[test]
fn a_persistent_memory_failure_names_the_recipe_in_the_middle() {
    let _serial = serial();
    let device = crate::resource::tests::ring_test_device();
    let textures = [texture_128(&device), texture_128(&device), texture_128(&device)];
    let storage = GpuStorage::open_mode(Path::new(DLL_DIR), &device, STAGING, 128, true).unwrap();
    let dst = Dst::Texture { first: 0, count: 1, top: 0 };
    let mut failed = 0;
    for (i, texture) in textures.iter().enumerate() {
        let guard = storage.direct_texture(65536, dst, true, false, move |out| {
            if i == 1 { return Err(memory::INVALID) }
            out.fill(3);
            Ok(())
        }).unwrap();
        if i == 1 {
            failed = guard.load().offset;
        }
        assert_eq!(storage.load(guard.load(), Target::of(texture, dst)), Ok(1));
    }
    storage.flush();
    let stop = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| storage.wait(LoadLane::TextureBc, 1))).expect_err("two failures");
    let line = stop.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(line.contains(&format!("failed_recipe={failed} ")), "{line}");
    assert!(line.contains(&format!("failed_resource={:#x}", textures[1].as_raw() as u64)), "{line}");
    assert!(!line.contains("failed_offset="), "{line}");
    assert_eq!(storage.proven_seen(LoadLane::TextureBc), 0);
}

#[test]
fn memory_sources_survive_deferral_and_queue_shutdown() {
    let _serial = serial();
    const N: u32 = 257;
    let device = crate::resource::tests::ring_test_device();
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 64,
        Height: 16,
        DepthOrArraySize: N as u16,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: valid descriptors and output slot.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut texture) }.unwrap();
    let texture = texture.unwrap();
    let storage = GpuStorage::open_mode(Path::new(DLL_DIR), &device, STAGING, 128, true).unwrap();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let count = Arc::new(AtomicUsize::new(0));
    let dst = Dst::Texture { first: 0, count: 1, top: 0 };
    let raw = 64 * 4 * 16;
    assert!(matches!(storage.direct_texture(STAGING + 1, dst, false, false, |_| Ok(())), Err(LOAD_SIZE)));
    let stale = *storage.direct_texture(raw, dst, false, false, |_| Ok(())).unwrap().load();
    assert_eq!(storage.load(&stale, Target::of(&texture, dst)), Err(memory::INVALID));
    for first in 0..N {
        let dst = Dst::Texture { first, count: 1, top: 0 };
        let wait = Arc::clone(&gate);
        let calls = Arc::clone(&count);
        let guard = storage.direct_texture(raw, dst, true, false, move |out| {
            let (lock, changed) = &*wait;
            let (_lock, result) = changed.wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(10), |ready| !*ready).unwrap();
            if result.timed_out() { return Err(memory::INVALID) }
            out.fill(first as u8);
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }).unwrap();
        storage.load(guard.load(), Target::of(&texture, dst)).unwrap();
    }
    assert!(!storage.lane(LoadLane::TextureBc).lock().backlog.is_empty());
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    // No manual submit. The queue owner must close the open batch.
    drop(storage);
    assert_eq!(count.load(Ordering::SeqCst), N as usize);
}
