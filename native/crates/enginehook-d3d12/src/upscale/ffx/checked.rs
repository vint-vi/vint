//! `FFX_UPSCALE_ENABLE_DEBUG_CHECKING`: the SDK looks at the values of every
//! dispatch and says in words what it doubts. AMD asks for it in development
//! builds only, so this is the diagnostics build's.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

/// `FFX_UPSCALE_ENABLE_DEBUG_CHECKING`.
pub const FLAG: u32 = 1 << 7;
/// Different messages logged in one run: some carry a number of the frame.
const MOST: usize = 32;

/// The `ffxApiMessage` of a create.
pub fn receiver() -> usize {
    said as *const () as usize
}

/// Whether `text` is new and there is room for it.
fn first(seen: &mut BTreeSet<String>, text: &str) -> bool {
    seen.len() < MOST && seen.insert(text.to_owned())
}

/// `void (*)(uint32_t type, const wchar_t* message)`.
extern "C" fn said(kind: u32, message: *const u16) {
    static SEEN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if message.is_null() {
        return;
    }
    let message = windows::core::PCWSTR(message);
    // SAFETY: the SDK's terminated text, live for this call.
    let text = String::from_utf16_lossy(unsafe { message.as_wide() });
    if first(&mut SEEN.lock().unwrap_or_else(PoisonError::into_inner), &text) {
        tracing::warn!(kind, text = text.trim_end(), "upscale: AMD's check of the inputs");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_told_once_and_only_so_many_are() {
        let mut seen = BTreeSet::new();
        assert!(first(&mut seen, "a"));
        assert!(!first(&mut seen, "a"));
        assert_eq!((0..100).filter(|n| first(&mut seen, &n.to_string())).count(), MOST - 1);
    }

    #[test]
    fn the_receiver_reads_a_wide_text_and_nothing() {
        said(1, std::ptr::null());
        let text: Vec<u16> = "frameTimeDelta is less than 1.0f\n\0".encode_utf16().collect();
        said(1, text.as_ptr());
    }
}
