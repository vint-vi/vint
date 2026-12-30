use super::*;
use super::seen::Seen;

/// The console scheduler gives a title its cores to itself, so the title parks
/// helper threads at idle/lowest priority and they still run. On a shared PC
/// those threads starve behind every other process and the frame waits on
/// them: they are raised to below normal.
pub(super) fn title_priority(asked: i32) -> i32 {
    const IDLE: i32 = -15;
    const LOWEST: i32 = -2;
    const BELOW_NORMAL: i32 = -1;
    match asked {
        IDLE..=LOWEST => BELOW_NORMAL,
        other => other,
    }
}

pub extern "system" fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32 {
    static ASKED: Seen<64> = Seen::new(false);
    let given = title_priority(priority);
    if ASKED.first(priority as u32 as u64) {
        tracing::info!(
            asked = priority,
            given,
            "a title thread asks for this priority (logged once per value)"
        );
    }
    let ok = unsafe { windows_sys::Win32::System::Threading::SetThreadPriority(thread, given) };
    if ok == 0 {
        tracing::warn!(
            asked = priority,
            given,
            error = %std::io::Error::last_os_error(),
            "SetThreadPriority failed for a title thread"
        );
    }
    ok
}
