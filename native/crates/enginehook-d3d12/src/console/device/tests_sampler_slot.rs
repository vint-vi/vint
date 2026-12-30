//! Slot `0x1E8` is installed as the sampler create, claims no unported stop
//! name, and refuses a call without the console device by name.

use super::super::super::{TABLE, refusal_name, slot};
use super::super::super::tests::stopped;
use super::{create_sampler_x, sampler_x_body};

#[test]
fn the_sampler_slot_is_the_sampler_create() {
    assert_eq!(slot::SAMPLER_X, 0x1E8);
    assert_eq!(TABLE.0[slot::SAMPLER_X / 8], create_sampler_x as *const ());
    assert_eq!(refusal_name(slot::SAMPLER_X), None);
}

#[test]
fn a_sampler_without_the_console_device_is_named() {
    let text = stopped(|| sampler_x_body(std::ptr::null(), std::ptr::null(), 0));
    assert!(text.contains("console-device"), "{text}");
}
