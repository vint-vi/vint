//! A WARP device whose descriptor calls do nothing, for the CPU benches of
//! the descriptor paths: what remains of a call's time is this layer's own.
//!
//! WARP's view descriptors are not the 32 bytes the identity heap needs, so
//! the paths cannot run on it as it is; here the device answers 32 and the
//! view creates and copies return at once. Nothing is ever executed.

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Device_Vtbl};
use windows::core::Interface;

/// Entries copied from the device's own table: past the last slot of the
/// newest device interface these benches reach through `QueryInterface`-free
/// casts, inside the runtime's read-only data.
const ENTRIES: usize = 96;

extern "system" fn nothing() {}

extern "system" fn increment(_this: usize, _kind: i32) -> u32 {
    32
}

/// Gives `object` its own copy of its table with the methods at the byte
/// offsets `silent` replaced by ones that return at once.
pub(crate) fn silence<T: Interface>(object: &T, silent: &[usize]) {
    let raw = object.as_raw().cast::<*const [usize; ENTRIES]>();
    // SAFETY: a live COM object: its first word is its table, whose entries
    // are copied; the object keeps its own state and every other method. The
    // copy is leaked: benches make few objects.
    unsafe {
        let table = Box::leak(Box::new(**raw));
        for at in silent {
            table[at / 8] = nothing as *const () as usize;
        }
        *raw = table;
    }
}

/// The process's WARP device with the stubbed table, for the rest of the
/// process: the benches that take it run alone.
pub(crate) fn device() -> ID3D12Device {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let device = crate::texture::gpu_detile::tests::warp_device();
    ONCE.call_once(|| {
        use std::mem::offset_of;
        silence(
            &device,
            &[
                offset_of!(ID3D12Device_Vtbl, CreateConstantBufferView),
                offset_of!(ID3D12Device_Vtbl, CreateShaderResourceView),
                offset_of!(ID3D12Device_Vtbl, CopyDescriptors),
                offset_of!(ID3D12Device_Vtbl, CopyDescriptorsSimple),
            ],
        );
        let table = device.as_raw().cast::<*mut [usize; ENTRIES]>();
        // SAFETY: the table [`silence`] just gave the device.
        unsafe { (**table)[offset_of!(ID3D12Device_Vtbl, GetDescriptorHandleIncrementSize) / 8] = increment as *const () as usize };
    });
    device
}
