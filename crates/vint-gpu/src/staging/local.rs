//! Budgeted GPU_UPLOAD backing for owned staging arenas. Only the source of
//! CopyBufferRegion moves. Never overwrite a live destination from the CPU.
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::ARENA;
use crate::host::Host;
use crate::hostmem::Pool;

// The existing arenas persist for the entire run. Keep the experimental
// allocation bounded, including spares made by racing producers.
const HEADROOM: u64 = 1 << 30;
const MAX_MIB: u64 = 512;

fn limit(raw: Option<&str>) -> u64 {
    raw.unwrap_or("128")
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|v| *v <= MAX_MIB)
        .map_or(0, |v| (v << 20) / ARENA * ARENA)
}

fn fits(used: u64, cap: u64, memory: Option<[u64; 4]>) -> bool {
    used.checked_add(ARENA).is_some_and(|n| n <= cap)
        && memory.is_some_and(|[budget, allocated, ..]| {
            budget.saturating_sub(allocated) >= ARENA + HEADROOM
        })
}

pub(super) fn arena(host: &Host) -> Option<(ID3D12Resource, *mut u8)> {
    static CAP: OnceLock<u64> = OnceLock::new();
    static USED: Mutex<u64> = Mutex::new(0);
    let cap = *CAP.get_or_init(|| {
        let wanted = limit(std::env::var("VINT_LOCAL_UPLOAD_MIB").ok().as_deref());
        if wanted == 0 {
            return 0;
        }
        let supported = host.gpu_upload_supported();
        tracing::info!(wanted, supported, "Vint local upload staging");
        if supported { wanted } else { 0 }
    });
    if cap == 0 {
        return None;
    }
    // This lock only serializes growth. No user lock is held and the
    // common case of reusing an arena never enters this function.
    let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
    if *used >= cap || !fits(*used, cap, host.video_memory()) {
        return None;
    }
    let local = host.card_mapped_buffer(Pool::Upload, ARENA)?;
    *used += ARENA;
    tracing::info!(bytes = *used, "Vint local staging arena allocated");
    Some(local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_staging_uses_whole_arenas_and_defaults_to_128_mib() {
        assert_eq!(limit(None), 128 << 20);
        for val in [Some("0"), Some("-1"), Some("inf"), Some("15"), Some("513")] {
            assert_eq!(limit(val), 0);
        }
        assert_eq!(limit(Some("31")), ARENA);
        assert_eq!(limit(Some(" 128 ")), 8 * ARENA);
        assert_eq!(limit(Some("512")), MAX_MIB << 20);
    }

    #[test]
    fn local_staging_needs_both_capacity_and_vram() {
        let room = Some([HEADROOM + 2 * ARENA, ARENA, 0, 0]);
        assert!(fits(ARENA, 2 * ARENA, room));
        assert!(!fits(ARENA, ARENA, room));
        assert!(!fits(0, 2 * ARENA, None));
        assert!(!fits(0, 2 * ARENA, Some([HEADROOM + ARENA, 1, 0, 0])));
        assert!(!fits(0, 2 * ARENA, Some([0, 50, 0, 0])));
        assert!(!fits(u64::MAX, u64::MAX, room));
    }
}
