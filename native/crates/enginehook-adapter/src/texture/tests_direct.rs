//! The page-in arm's argument map onto the engine's direct create.

use std::sync::Mutex;

use super::direct::{queued_arm_create, set_create_common};

static SEEN: Mutex<Vec<[u64; 10]>> = Mutex::new(Vec::new());

extern "system" fn fake_create_common(
    a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64, a7: u64, a8: u64, a9: u64, a10: u64,
) -> u64 {
    SEEN.lock().unwrap().push([a1, a2, a3, a4, a5, a6, a7, a8, a9, a10]);
    0x5150
}

#[test]
fn the_arm_runs_create_common_with_the_engines_own_map() {
    set_create_common(fake_create_common as *const () as usize);
    let key = 0xC62E_44A4_8F9D_1CEAu64;
    let desc = [0u8; 14];
    let view = [0u8; 16];
    let owner = 7i32;
    // New record: the key value, no request, no existing record.
    let rec = queued_arm_create(21, 130, &key, desc.as_ptr(), 2, 0x88, view.as_ptr(), &owner, 0);
    assert_eq!(rec, 0x5150);
    // In-place rebuild: the key is not read.
    let rec = queued_arm_create(22, 23, std::ptr::null(), desc.as_ptr(), 2, 0x88, view.as_ptr(), std::ptr::null(), 0xABC0);
    assert_eq!(rec, 0x5150);
    let seen = SEEN.lock().unwrap();
    let (d, v, o) = (desc.as_ptr() as u64, view.as_ptr() as u64, &owner as *const i32 as u64);
    assert_eq!(seen[0], [key, d, 1, 2, 0, 0x88, 0, v, o, 0]);
    assert_eq!(seen[1], [0, d, 1, 2, 0, 0x88, 0, v, 0, 0xABC0]);
}
