//! The native create and release on a real device owner and fake engine
//! records in plain memory. No title is involved.

use enginehook_contract::plan::{Plan, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::console::queue::{FrameOrder, RetireClocks};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAGS, D3D12_HEAP_PROPERTIES, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    ID3D12Resource,
};
use windows::core::Interface;

use super::native::{Released, create, release};
use super::record::{TAG_TEXTURE, off, req_off};
use crate::device::DeviceOwner;
pub(crate) use crate::device::tests_host::TestHost as Fixture;

/// A 0x50-byte texture record: 2D RGBA8, `w`x`h`, `mips`, bind `bind`,
/// class 0, tag 19, `+0x18` poisoned.
pub(super) fn record(w: u16, h: u16, mips: u8, bind: u16, flags_c: u8) -> Vec<u64> {
    let mut words = vec![0u64; 10];
    words[off::BACKING / 8] = 0xDEAD;
    let b = words.as_mut_ptr().cast::<u8>();
    // SAFETY: 0x50 writable bytes.
    unsafe {
        b.add(off::BIND).cast::<u16>().write_unaligned(bind);
        b.add(off::FLAGS).cast::<u16>().write_unaligned(TAG_TEXTURE << 7);
        b.add(off::WIDTH).cast::<u16>().write_unaligned(w);
        b.add(off::HEIGHT).cast::<u16>().write_unaligned(h);
        b.add(off::DEPTH_OR_ARRAY).cast::<u16>().write_unaligned(1);
        b.add(off::KIND).write(1);
        b.add(off::FORMAT).write(28);
        b.add(off::MIPS).write(mips);
        b.add(off::FLAGS_C).write(flags_c);
    }
    words
}

fn request(src: &[u8], window: u64) -> Vec<u64> {
    let mut words = vec![0u64; 5];
    words[req_off::SRC / 8] = if src.is_empty() { 0 } else { src.as_ptr() as u64 };
    words[req_off::WINDOW / 8] = window;
    words
}

pub(super) fn do_create(owner: &DeviceOwner, rec: &mut [u64], req: Option<&[u64]>) -> Result<(), Refusal> {
    let req_ptr = req.map_or(std::ptr::null(), |r| r.as_ptr().cast::<u8>());
    // SAFETY: `rec` has 0x50 writable bytes, `req` 0x28 readable and its
    // source slice outlives the call.
    unsafe { create(owner, rec.as_mut_ptr().cast::<u8>(), req_ptr) }
}

pub(super) fn resource_of(rec: &[u64]) -> u64 {
    rec[off::RESOURCE / 8]
}

/// The engine drops its reference to `+0x20` (what its release does).
pub(super) fn drop_engine_reference(rec: &[u64]) {
    // SAFETY: `+0x20` holds the one reference `create` gave the engine.
    drop(unsafe { ID3D12Resource::from_raw(resource_of(rec) as *mut _) });
}

pub(super) fn wait<F: Fn() -> bool>(what: &str, done: F) {
    for _ in 0..5000 {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("{what} never completed");
}

#[test]
fn a_linear_source_is_placed_uploaded_once_and_ready_after_its_fence() {
    let f = Fixture::new();
    let content = vec![0x5Au8; (64 * 32 + 32 * 16 + 16 * 8) * 4];
    let mut rec = record(64, 32, 3, 0x08, 0);
    let req = request(&content, 0);
    do_create(&f.owner, &mut rec, Some(&req)).expect("created");
    assert_eq!(rec[off::BACKING / 8], 0, "+0x18 is cleared");
    let resource = resource_of(&rec);
    assert_ne!(resource, 0);
    let key = f.owner.keys().get(resource as usize).expect("the pointer is mapped");
    let plan = f.owner.book().with(key, |_, plan| *plan).unwrap();
    assert_eq!(plan.purpose(), Purpose::GpuOnly);
    assert!(matches!(plan, Plan::Texture(_)));
    // SAFETY: the engine's reference, borrowed for the query.
    let raw = resource as *mut std::ffi::c_void;
    // SAFETY: `raw` is a live resource whose reference the engine holds for the whole borrow.
    let texture = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.unwrap();
    let mut heap = D3D12_HEAP_PROPERTIES::default();
    let mut flags = D3D12_HEAP_FLAGS::default();
    // SAFETY: valid out slots on a live resource.
    let placed = unsafe { texture.GetHeapProperties(Some(&mut heap), Some(&mut flags)) };
    assert!(placed.is_ok(), "a placed resource reports its heap");
    wait("the upload fence", || f.owner.book().ready(key).unwrap());
    drop_engine_reference(&rec);
}

#[test]
fn a_resource_file_window_is_detiled_once_and_ready_after_its_fence() {
    use enginehook_contract::plan::{Decode, Dimension as PlanDimension};
    use enginehook_contract::texture::{Desc, Dimension, Layout, Linear, Swizzle};
    let f = Fixture::new();
    // RGBA8 64x32, 3 mips, selector 0xFF, arm F: the console image is SW_4KB_S.
    let mut rec = record(64, 32, 3, 0x08, 0);
    // SAFETY: the record's own bytes.
    unsafe { rec.as_mut_ptr().cast::<u8>().add(off::SELECTOR).write(0xFF) };
    let layout = Layout::new(&Desc { dimension: Dimension::Tex2d, width: 64, height: 32, depth: 1, mips: 3,
        element_bytes: 4, block: 1, samples: 1, swizzle: Swizzle::SW_4KB_S }).unwrap();
    let subresources = layout.linear_footprint().unwrap();
    let total = subresources.last().map_or(0, |s| s.offset + s.bytes());
    let linear = Linear { bytes: (0..total).map(|i| i as u8).collect(), subresources };
    let image = layout.tile_resource(&linear).unwrap();
    let mut req = request(&[], image.as_ptr() as u64);
    req[req_off::WINDOW_LEN / 8] = image.len() as u64;
    do_create(&f.owner, &mut rec, Some(&req)).expect("created");
    let key = f.owner.keys().get(resource_of(&rec) as usize).unwrap();
    let plan = f.owner.book().with(key, |_, plan| *plan).unwrap();
    let Plan::Texture(t) = plan else { panic!("a texture plan") };
    assert_eq!(t.decode, Decode::Detile { swizzle: Swizzle::SW_4KB_S });
    assert_eq!((t.shape.dimension, t.shape.mips), (PlanDimension::Texture2D, 3));
    wait("the upload fence", || f.owner.book().ready(key).unwrap());
    drop_engine_reference(&rec);
}

#[test]
fn a_render_target_has_no_content_and_is_never_ready() {
    let f = Fixture::new();
    // A display target: an ordinary DEFAULT render target.
    let mut rec = record(128, 64, 1, 0x28, 0x08);
    do_create(&f.owner, &mut rec, None).expect("created");
    let resource = resource_of(&rec);
    let key = f.owner.keys().get(resource as usize).unwrap();
    assert!(!f.owner.book().ready(key).unwrap(), "allocation is not content");
    // SAFETY: as above.
    let raw = resource as *mut std::ffi::c_void;
    // SAFETY: `raw` is a live resource, borrowed as above.
    let texture = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.unwrap();
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    assert_ne!(desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0, 0);
    drop_engine_reference(&rec);
}

#[test]
fn a_refusal_writes_nothing_and_books_nothing() {
    let f = Fixture::new();
    let mut rec = record(64, 32, 1, 0x08, 0);
    let before = rec.clone();
    // A window shorter than the console image the layout needs.
    let mut req = request(&[], 0x1000);
    req[req_off::WINDOW_LEN / 8] = 16;
    assert_eq!(
        do_create(&f.owner, &mut rec, Some(&req)).unwrap_err().name(),
        "texture-detile-source-size"
    );
    assert_eq!(rec, before);
    assert!(f.owner.book().is_empty() && f.owner.keys().is_empty());
}

#[test]
fn release_goes_through_the_pointer_map_and_collects_after_the_queue_fence() {
    let f = Fixture::new();
    let mut rec = record(64, 64, 1, 0xA8, 0);
    do_create(&f.owner, &mut rec, None).unwrap();
    // The target's first-use discard is on the upload batch (the copy clock
    // its release also waits): let it complete, so only the queue fence
    // decides below.
    let uploader = f.owner.backend().uploader();
    assert!(uploader.open_value() != 0, "the create recorded the target's discard");
    let discard = uploader.flush().unwrap();
    wait("the first-use discard", || uploader.completed().direct >= discard);
    let resource = resource_of(&rec);
    let last_use =
        FrameOrder::signal_next(&**f.owner.order()).expect("an empty submission");
    let released = [resource, 0, 0];
    // SAFETY: a live release record.
    assert_eq!(unsafe { release(&f.owner, released.as_ptr()) }, Ok(Released::Booked));
    assert!(f.owner.keys().is_empty());
    drop_engine_reference(&rec);
    // SAFETY: as above.
    let again = unsafe { release(&f.owner, released.as_ptr()) };
    assert_eq!(again.unwrap_err().name(), "texture-unknown-key");
    wait("the engine queue", || f.owner.order().completed() >= last_use);
    assert_eq!(f.owner.book().collect(), 0, "not collected at the old value");
    let next = FrameOrder::signal_next(&**f.owner.order()).expect("an empty submission");
    assert!(next > last_use);
    wait("the next submission", || f.owner.order().completed() >= next);
    assert_eq!(f.owner.book().collect(), 1);
    assert!(f.owner.book().is_empty());
}

#[test]
fn owned_backing_and_nothing_are_named() {
    let f = Fixture::new();
    // SAFETY: live release records.
    unsafe {
        assert_eq!(release(&f.owner, [0u64, 0, 0].as_ptr()), Ok(Released::Nothing));
        assert_eq!(
            release(&f.owner, [0x1234u64, 0x1000, 0].as_ptr()).unwrap_err().name(),
            "texture-record-unreleased-owned"
        );
        assert_eq!(
            release(&f.owner, [0x1234u64, 0, 0].as_ptr()).unwrap_err().name(),
            "texture-unknown-key"
        );
    }
}
