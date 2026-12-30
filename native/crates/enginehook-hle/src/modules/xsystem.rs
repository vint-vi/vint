#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;

use super::xgameruntime::{
    Guid, HRESULT, Interface, Methods, Object, S_OK, add_ref, missing, put_string, with_spare,
};

pub const PROVIDER: Guid = Guid::new(
    0xe349_bd1a,
    0xfc20,
    0x4e40,
    [0xb9, 0x9c, 0x41, 0x78, 0xcc, 0x6b, 0x40, 0x9f],
);

pub const IID: Guid = Guid::new(
    0x6fd7_1f09,
    0x7513,
    0x49f0,
    [0x89, 0xbc, 0xbf, 0xaf, 0x5d, 0xf6, 0xf8, 0x52],
);

pub const ANALYTICS: Guid = Guid::new(
    0xb884_675d,
    0xb738,
    0x4a9c,
    [0x81, 0x5d, 0x9a, 0x9a, 0x1e, 0x0c, 0x6c, 0x9b],
);

const CONSOLE_ID: &str = "00000000000000000000000000000000000001";
const SANDBOX: &str = "RETAIL";
const DEVICE_ID: &str = "VkljdG9yeSBvZmZsaW5lIGRldmljZSBpZGVudGl0eSE=";

pub static OBJECT: Object = Object::new("system", &VTABLE);
pub static ANALYTICS_OBJECT: Object = Object::new("analytics", &ANALYTICS_VTABLE);

pub const IID_2026: Guid = Guid::new(
    0x1861_cf2e,
    0xe18b,
    0x4834,
    [0xa9, 0xf5, 0xb4, 0xa4, 0xe6, 0xef, 0xb4, 0xcf],
);

pub const INTERFACES: &[Interface] = &[
    (PROVIDER, IID, &OBJECT),
    (PROVIDER, IID_2026, &OBJECT),
    (ANALYTICS, ANALYTICS, &ANALYTICS_OBJECT),
];

type This = *const Object;

extern "system" fn console_id(_: This, size: usize, buffer: *mut u8, used: *mut usize) -> HRESULT {
    put_string(CONSOLE_ID, size, buffer, used)
}
extern "system" fn sandbox_id(_: This, size: usize, buffer: *mut u8, used: *mut usize) -> HRESULT {
    put_string(SANDBOX, size, buffer, used)
}
extern "system" fn device_id(_: This, size: usize, buffer: *mut u8, used: *mut usize) -> HRESULT {
    put_string(DEVICE_ID, size, buffer, used)
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
    pub build: u16,
    pub revision: u16,
}

#[repr(C)]
pub struct AnalyticsInfo {
    pub os: Version,
    pub hosting_os: Version,
    pub family: [u8; 64],
    pub form: [u8; 64],
}

/// `XSystemGetAnalyticsInfo`: the port presents itself as a Series X (the
/// same console the texture layouts and the upscaler default assume), on the
/// console system version. Struct return: the buffer in `out`.
extern "system" fn analytics_info(_: This, out: *mut AnalyticsInfo) -> *mut AnalyticsInfo {
    fn text(value: &str) -> [u8; 64] {
        let mut bytes = [0u8; 64];
        bytes[..value.len()].copy_from_slice(value.as_bytes());
        bytes
    }
    let os = Version { major: 10, minor: 0, build: 26100, revision: 0 };
    if !out.is_null() {
        // SAFETY: the title passes its own result buffer of this layout.
        unsafe {
            out.write(AnalyticsInfo {
                os,
                hosting_os: os,
                family: text("Windows.Xbox"),
                form: text("Xbox Series X"),
            })
        };
    }
    out
}

extern "system" fn handle_track(_: This, _callback: *const (), _context: *mut c_void) -> HRESULT {
    tracing::debug!("XSystemHandleTrack: runtime handles are not reported");
    S_OK
}

extern "system" fn is_handle_valid(_: This, _handle: *const c_void) -> bool {
    true
}

extern "system" fn allow_full_download_bandwidth(_: This, _enable: bool) {}

static VTABLE: Methods<17> = with_spare([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    console_id as *const (),
    sandbox_id as *const (),
    device_id as *const (),
    handle_track as *const (),
    is_handle_valid as *const (),
    allow_full_download_bandwidth as *const (),
]);

static ANALYTICS_VTABLE: Methods<12> = with_spare([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    analytics_info as *const (),
]);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::xgameruntime::{S_OK, method};

    #[test]
    fn the_system_table_has_room_after_its_last_method() {
        crate::modules::xgameruntime::assert_room(&super::VTABLE, 9);
    }

    #[test]
    fn the_analytics_table_has_room_after_its_last_method() {
        crate::modules::xgameruntime::assert_room(&super::ANALYTICS_VTABLE, 4);
    }

    #[test]
    fn identity_strings_fit_the_documented_sizes() {
        type Get = extern "system" fn(This, usize, *mut u8, *mut usize) -> HRESULT;
        let this: This = &OBJECT;
        let mut buffer = [0u8; 64];
        let mut used = 0;
        for (slot, size) in [(0x18, 39), (0x20, 16), (0x28, 45)] {
            let get = method::<Get>(&OBJECT, slot);
            assert_eq!(get(this, size, buffer.as_mut_ptr(), &mut used), S_OK);
            assert!(used <= size && buffer[used - 1] == 0, "slot {slot:#x}");
        }
        assert_eq!(&buffer[..7], b"VkljdG9");
    }
}
