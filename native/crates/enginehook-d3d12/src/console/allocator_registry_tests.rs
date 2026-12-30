//! What the registry knows of an allocator, and that a released one is gone.

use std::sync::Arc;

use super::*;
use crate::console::allocator::{ConsoleAllocator, Natives, create, reset_body};
use crate::object::{self, This};

#[test]
fn a_frame_list_claims_its_allocator_once() {
    let live = Registry::default();
    live.enter(0x1000, 2);
    assert_eq!((live.list_type(0x1000), live.list_type(0x2000), live.list_type(0)), (Some(2), None, None));
    assert!(live.claim(0x1000) && !live.claim(0x1000) && !live.claim(0x2000));
    live.unclaim(0x1000);
    assert!(live.claim(0x1000));
    // A new allocator at the address of a freed one starts unclaimed.
    live.leave(0x1000);
    live.enter(0x1000, 0);
    assert_eq!(live.list_type(0x1000), Some(0));
    assert!(live.claim(0x1000));
}

/// The title releases 13 allocators at its start: nothing may keep them.
#[test]
fn an_allocator_the_title_released_is_freed_and_forgotten() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let info = crate::device::DeviceInfo::from_device(&device).expect("the device facts");
    let memory = Arc::new(crate::resource::alloc::Allocator::new(device.clone(), &info, Default::default()).expect("the memory"));
    let natives = Natives::new(&device, &Arc::default());
    let live = Arc::new(Registry::default());
    let make = || create(&natives, &memory, &live, 0).expect("a console allocator").cast_const();
    let release = |at: *const ConsoleAllocator| object::release_boxed::<ConsoleAllocator>(at as This);

    let idle = make();
    assert_eq!(live.list_type(idle as usize), Some(0));
    assert_eq!(release(idle), 0, "the title's reference is the only one");
    assert_eq!(live.len(), 0);

    // Released while a list records on it: freed at the list's close, though
    // the native allocator stays held until the submission.
    let recording = make();
    let mut lease = unsafe { &*recording }.lease().expect("a native allocator");
    assert_eq!(reset_body(recording as This), Err("allocator-reset"));
    assert_eq!(release(recording), 1);
    assert_eq!(live.len(), 1);
    lease.closed(1, 0);
    assert_eq!(live.len(), 0);
    lease.submitted(0, 1);

    // A list dropped while it records lets go of it too.
    let abandoned = make();
    let lease = unsafe { &*abandoned }.lease().expect("a native allocator");
    release(abandoned);
    drop(lease);
    assert_eq!(live.len(), 0);
}
