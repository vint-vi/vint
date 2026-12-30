//! Diagnostics builds only: the name of a host object, as the debug layer and
//! DRED print it. An unnamed object is only a pointer in their messages.

use std::fmt::Arguments;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12Object;
use windows::core::{HSTRING, Interface};

/// Names `object` `what`, with its creation number: two objects of one shape
/// stay apart, and so does a new object at a freed one's pointer. A second
/// call replaces the name.
pub fn set<T: Interface>(object: &T, what: Arguments<'_>) {
    static CREATED: AtomicU64 = AtomicU64::new(1);
    let name = HSTRING::from(format!("{what} #{}", CREATED.fetch_add(1, Ordering::Relaxed)));
    if let Ok(object) = object.cast::<ID3D12Object>() {
        // SAFETY: a live object and a terminated string the call copies.
        let _ = unsafe { object.SetName(&name) };
    }
}
