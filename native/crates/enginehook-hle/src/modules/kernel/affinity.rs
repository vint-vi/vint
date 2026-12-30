use super::*;

/// What happens to the processor masks the title asks for. `Free` ignores them
/// and lets the OS scheduler place threads: the default on a processor whose
/// cores are all alike, where a mask only keeps a ready thread off an idle
/// core. `Fast` turns them into this PC's best cores: the default
/// elsewhere (mixed cores, two caches, fewer than 16 threads). `Keep` passes
/// them through as asked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TitleAffinity {
    Fast,
    Free,
    Keep,
}

pub(super) fn title_affinity() -> TitleAffinity {
    static MODE: std::sync::OnceLock<TitleAffinity> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        match std::env::var("ENGINEHOOK_TITLE_AFFINITY")
            .ok()
            .as_deref()
            .map(str::trim)
        {
            Some("free") => TitleAffinity::Free,
            Some("keep") => TitleAffinity::Keep,
            Some("fast") => TitleAffinity::Fast,
            _ => by_topology(),
        }
    })
}

#[cfg(windows)]
fn by_topology() -> TitleAffinity {
    let free = enginehook_host::cpus::host_uniform();
    tracing::info!(free, "title threads: the processors they ask for are left to Windows (free) or renumbered");
    if free { TitleAffinity::Free } else { TitleAffinity::Fast }
}

#[cfg(not(windows))]
fn by_topology() -> TitleAffinity {
    TitleAffinity::Fast
}

// The topology lives in the host crate so our own threads take their ideal
// processor from the same order the title's masks are renumbered with.
#[cfg(windows)]
use enginehook_host::cpus::host_placement;

#[cfg(windows)]
pub extern "system" fn SetThreadGroupAffinity(
    thread: *mut c_void,
    affinity: *const windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY,
    previous: *mut windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY,
) -> i32 {
    use windows_sys::Win32::System::Threading::{
        GetThreadGroupAffinity, SetThreadGroupAffinity as host_set,
    };
    let mode = title_affinity();
    if affinity.is_null() || mode == TitleAffinity::Keep {
        return checked(unsafe { host_set(thread, affinity, previous) });
    }
    if mode == TitleAffinity::Free {
        // The title is told it got what it asked; it only reads `previous`
        // back to restore it later, which then is a no-op as well.
        if !previous.is_null() {
            let ok = unsafe { GetThreadGroupAffinity(thread, previous) };
            if ok == 0 {
                tracing::warn!(
                    error = %std::io::Error::last_os_error(),
                    "GetThreadGroupAffinity failed for a title thread"
                );
            }
            return ok;
        }
        return 1;
    }
    let mut asked = unsafe { *affinity };
    if asked.Group == 0
        && let Some(placement) = host_placement()
    {
        let mapped = placement.mask(asked.Mask);
        static SAID: super::seen::Seen<64> = super::seen::Seen::new(false);
        if SAID.first(asked.Mask as u64) {
            tracing::info!(
                asked = format_args!("{:#x}", asked.Mask),
                given = format_args!("{mapped:#x}"),
                "a title thread asks for these processors (logged once per mask)"
            );
        }
        asked.Mask = mapped;
    }
    checked(unsafe { host_set(thread, &asked, previous) })
}

#[cfg(windows)]
fn checked(ok: i32) -> i32 {
    if ok == 0 {
        tracing::warn!(
            error = %std::io::Error::last_os_error(),
            "SetThreadGroupAffinity failed for a title thread"
        );
    }
    ok
}
