//! What a second DirectStorage queue costs: the D3D12 queues and the memory
//! the runtime makes, counted at the device's own calls.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};

use enginehook_contract::plan::{Dst, Load, StoredCodec};
use windows::Win32::Graphics::Direct3D12::{D3D12_COMMAND_QUEUE_DESC, ID3D12Device};
use windows::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
use windows::core::{GUID, HRESULT, Interface};

use std::ffi::c_void;

use super::*;

/// `CreateCommandQueue`, `CreateCommittedResource`, `CreateHeap`, `CreateCommandQueue1` (`ID3D12Device9`).
const SLOTS: [usize; 4] = [8, 27, 28, 75];
static TITLE: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// Queues by `D3D12_COMMAND_LIST_TYPE` (0 direct, 2 compute, 3 copy); resources and heaps made, and their bytes.
static QUEUES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static MADE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

unsafe extern "system" fn queue(this: *mut c_void, desc: *const D3D12_COMMAND_QUEUE_DESC, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: the runtime's own arguments, passed on.
    unsafe {
        QUEUES[(*desc).Type.0 as usize & 3].fetch_add(1, SeqCst);
        let call: unsafe extern "system" fn(*mut c_void, *const D3D12_COMMAND_QUEUE_DESC, *const GUID, *mut *mut c_void) -> HRESULT = std::mem::transmute(TITLE[0].load(SeqCst));
        call(this, desc, iid, out)
    }
}

unsafe extern "system" fn queue1(this: *mut c_void, desc: *const D3D12_COMMAND_QUEUE_DESC, creator: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: as above.
    unsafe {
        QUEUES[(*desc).Type.0 as usize & 3].fetch_add(1, SeqCst);
        let call: unsafe extern "system" fn(*mut c_void, *const D3D12_COMMAND_QUEUE_DESC, *const GUID, *const GUID, *mut *mut c_void) -> HRESULT = std::mem::transmute(TITLE[3].load(SeqCst));
        call(this, desc, creator, iid, out)
    }
}

type Committed = unsafe extern "system" fn(*mut c_void, *const c_void, i32, *const D3D12_RESOURCE_DESC, i32, *const c_void, *const GUID, *mut *mut c_void) -> HRESULT;
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn committed(this: *mut c_void, heap: *const c_void, flags: i32, desc: *const D3D12_RESOURCE_DESC, state: i32, clear: *const c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: as above.
    unsafe {
        MADE[0].fetch_add(1, SeqCst);
        MADE[1].fetch_add((*desc).Width, SeqCst);
        std::mem::transmute::<usize, Committed>(TITLE[1].load(SeqCst))(this, heap, flags, desc, state, clear, iid, out)
    }
}

unsafe extern "system" fn heap(this: *mut c_void, desc: *const u64, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: as above; `D3D12_HEAP_DESC` starts with its size.
    unsafe {
        MADE[0].fetch_add(1, SeqCst);
        MADE[1].fetch_add(*desc, SeqCst);
        let call: unsafe extern "system" fn(*mut c_void, *const u64, *const GUID, *mut *mut c_void) -> HRESULT = std::mem::transmute(TITLE[2].load(SeqCst));
        call(this, desc, iid, out)
    }
}

fn count(device: &ID3D12Device) {
    let ours = [queue as *const () as usize, committed as *const () as usize, heap as *const () as usize, queue1 as *const () as usize];
    // SAFETY: the vtable of a live device; one process runs this test.
    unsafe {
        let table = *(device.as_raw() as *const *mut usize);
        for i in 0..4 {
            let at = table.add(SLOTS[i]);
            let mut old = PAGE_PROTECTION_FLAGS(0);
            VirtualProtect(at.cast(), 8, PAGE_READWRITE, &mut old).unwrap();
            TITLE[i].store(at.read(), SeqCst);
            at.write(ours[i]);
            VirtualProtect(at.cast(), 8, old, &mut old).unwrap();
        }
    }
}

/// D3D12 queues made so far: direct, compute, copy.
fn queues() -> [u64; 3] {
    [0, 2, 3].map(|kind| QUEUES[kind].load(SeqCst))
}

/// The queues of one factory share DirectStorage's D3D12 queues and staging
/// memory (its developer guidance: "All of the queues on a device share these
/// resources"): a second one takes no compute lane from the engine.
#[test]
#[ignore = "patches the device's vtable: alone in its process"]
fn both_lanes_share_one_compute_and_one_copy_queue() {
    const RAW: usize = 256 << 10;
    const STAGING: u32 = 64 << 20;
    let dir = tempfile::tempdir().unwrap();
    let (path, entries) = super::tests::pack(dir.path(), 1, RAW);
    let device = crate::resource::tests::ring_test_device();
    count(&device);
    let buffer = super::tests::default_buffer(&device, RAW as u64);
    let before = MADE[1].load(SeqCst);
    let storage = GpuStorage::open(Path::new(super::tests::DLL_DIR), &device, STAGING, 0x2000).unwrap();
    let file = storage.open_file(&path).unwrap();
    let load = Load { file, offset: entries[0].0, stored_len: entries[0].1, raw_len: RAW as u32, codec: StoredCodec::GDeflate, dst: Dst::Buffer { offset: 0 } };
    storage.load(&load, Target::of(&buffer, load.dst)).unwrap();
    storage.wait(LoadLane::Buffers, 1).unwrap();
    assert_eq!(queues(), [0, 1, 1], "direct, compute, copy");
    let made = MADE[1].load(SeqCst) - before;
    assert!(made < 2 * u64::from(STAGING), "one staging heap for both, not one each: {made} bytes");
}
