//! Slot `0x188` answers the documented hint and names any other; slots
//! `0x1C8`/`0x218` decline with `E_NOTIMPL` and a null out, and name every
//! argument the call sites always pass.

use std::panic::catch_unwind;

use super::super::super::PIPELINE_IID;
use super::{
    CACHED_OUT, CACHED_RECORD_MISSING, DRIVER_HINT_SHAPE, cached_body, driver_hint_body, driver_hint_shape,
};
use crate::object::{self, This};

fn stop_text(result: std::thread::Result<()>) -> String {
    let payload = result.expect_err("a named stop");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

#[test]
fn the_documented_driver_hint_is_a_counted_success() {
    assert_eq!(driver_hint_shape(0x11F, 1), Ok(()));
    assert_eq!(driver_hint_body(0x11F, 1), object::S_OK);
}

#[test]
fn any_other_driver_hint_is_named() {
    assert_eq!(driver_hint_shape(0x11F, 0), Err(DRIVER_HINT_SHAPE));
    assert_eq!(driver_hint_shape(0x120, 1), Err(DRIVER_HINT_SHAPE));
    let text = stop_text(catch_unwind(|| {
        driver_hint_body(0x11F, 2);
    }));
    assert!(text.contains(DRIVER_HINT_SHAPE), "{text}");
}

#[test]
fn a_cache_request_declines_with_e_notimpl_and_a_null_out() {
    let record = [0u8; 0x108];
    let mut out: This = 1usize as This;
    let answer = cached_body(record.as_ptr(), &PIPELINE_IID, &mut out);
    assert_eq!(answer, object::E_NOTIMPL);
    assert!(answer < 0, "the call sites branch on `< 0`");
    assert!(out.is_null(), "a declined create publishes nothing");
}

#[test]
fn cache_request_arguments_are_named() {
    let record = [0u8; 0x48];
    let text = stop_text(catch_unwind(|| {
        let mut out: This = std::ptr::null();
        cached_body(std::ptr::null(), &PIPELINE_IID, &mut out);
    }));
    assert!(text.contains(CACHED_RECORD_MISSING), "{text}");
    let foreign = [0x11u8; 16];
    let text = stop_text(catch_unwind(|| {
        let mut out: This = std::ptr::null();
        cached_body(record.as_ptr(), &foreign, &mut out);
    }));
    assert!(text.contains("pipeline-iid"), "{text}");
    let text = stop_text(catch_unwind(|| {
        cached_body(record.as_ptr(), &PIPELINE_IID, std::ptr::null_mut());
    }));
    assert!(text.contains(CACHED_OUT), "{text}");
}
