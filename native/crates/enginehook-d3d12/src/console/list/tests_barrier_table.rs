//! The one barrier/state table against every value the engine can produce.
//!
//! The three functions below give, for each resource state code, the barrier
//! words the engine sends: sync (`code, flag, variant`), access
//! (`code, variant`) and layout (`code, variant`). The state code is a 16-bit
//! word; codes outside `1..=33` take the switch default. Texture flags come
//! from the transition decision (`DISCARD` when the state before is 28 and the
//! state after is not 29 or 30). Replaying every code through the table proves
//! that no title barrier reaches `barrier-sync-bits`, `barrier-access-bits`,
//! `barrier-layout` or `barrier-texture-flags`.

use super::barrier_groups::{check, ConsoleBuffer, ConsoleGroup, ConsoleTexture, GROUP_BUFFER, GROUP_TEXTURE};
use super::barrier_table::*;
use std::ffi::c_void;

fn engine_sync(code: u16, flag: bool, variant: bool) -> u32 {
    match code {
        1 | 5 | 7 | 11 => 0x1000,
        2 => 0x80 + 8 * u32::from(flag),
        6 => 0x800,
        8 => 4,
        9 => 8,
        10 => 0x1004,
        14 | 29 => 0x40,
        15..=18 | 30 => 0x20,
        19 => 0x1020,
        20 => if variant { 0x20 } else { 0x1000 },
        21 => if variant { 0x1000 } else { 0x20 },
        22 | 28 => 0,
        23 => 0x10,
        24..=27 => 0x200,
        32 | 33 => 0x400,
        _ => 1,
    }
}

fn engine_access(code: u16, variant: bool) -> u32 {
    match code {
        1 | 2 => 0x80,
        5 => 0x10,
        6 => 0x200,
        7 => 2,
        8 => 4,
        9 => 1,
        10 => 0x84,
        11 => 0x81,
        14 | 29 => 8,
        15 | 30 => 0x20,
        16 => 0x40,
        17 => if variant { 0x20 } else { 0x40 },
        18 => if variant { 0x40 } else { 0x20 },
        19 => 0xC0,
        20 => if variant { 0x20 } else { 0xC0 },
        21 => if variant { 0xC0 } else { 0x20 },
        22 | 28 => ACCESS_NO_ACCESS,
        23 => 0x1_0000,
        24 | 26 => 0x800,
        25 | 27 => 0x400,
        32 => 0x2000,
        33 => 0x1000,
        _ => 0,
    }
}

fn engine_layout(code: u16, variant: bool) -> u32 {
    match code {
        1 | 2 => 6,
        5 => 3,
        14 | 29 => 2,
        15 | 30 => 4,
        16 => 5,
        17 => if variant { 4 } else { 5 },
        18 => if variant { 5 } else { 4 },
        19 => 19,
        20 => if variant { 4 } else { 19 },
        21 => if variant { 19 } else { 4 },
        22 => LAYOUT_CONSOLE_PRESENT,
        23 => 11,
        24 => 7,
        25 => 8,
        28 => LAYOUT_UNDEFINED,
        32 => 9,
        33 => 10,
        _ => 0,
    }
}

/// The texture flags of a transition.
fn engine_flags(before: u16, after: u16) -> u32 {
    u32::from(before == 28 && !matches!(after, 29 | 30))
}

/// Every state code the switches tell apart, plus the default.
fn codes() -> impl Iterator<Item = u16> + Clone {
    (0..=40).chain([0x3F, 0xFFFF])
}

fn resource() -> *mut c_void {
    std::ptr::dangling_mut::<u64>().cast()
}

#[test]
fn every_engine_state_pair_has_a_row() {
    let mut textures = Vec::new();
    let mut buffers = Vec::new();
    for before in codes() {
        for after in codes() {
            for (flag, variant) in [(false, false), (true, false), (false, true), (true, true)] {
                let sync = [engine_sync(before, flag, variant), engine_sync(after, flag, variant)];
                let access = [engine_access(before, variant), engine_access(after, variant)];
                let layout = [engine_layout(before, variant), engine_layout(after, variant)];
                let flags = engine_flags(before, after);
                // One access comes without its sync: the depth read of state
                // 20, or of state 21 with the variant (the two swap),
                // corrected on a texture.
                let read = if variant { 21 } else { 20 };
                let odd = before == read || after == read;
                assert_eq!(check_sync_access(sync, access), Ok(odd), "codes {before}/{after}");
                assert!(host_layout(layout[0]).is_some() && host_layout(layout[1]).is_some(), "{layout:?}");
                assert!(texture_flags_known(flags));
                textures.push(ConsoleTexture {
                    sync,
                    access,
                    layout,
                    resource: resource(),
                    range: [u32::MAX, 0, 0, 0, 0, 0],
                    flags,
                });
                // Such a state is a depth texture's.
                if !odd {
                    buffers.push(ConsoleBuffer { sync, access, resource: resource(), offset: 0, size: u64::MAX });
                }
            }
        }
    }
    let textures = textures.chunks(1024).map(|c| ConsoleGroup { kind: GROUP_TEXTURE, count: c.len() as u32, barriers: c.as_ptr().cast() });
    let buffers = buffers.chunks(1024).map(|c| ConsoleGroup { kind: GROUP_BUFFER, count: c.len() as u32, barriers: c.as_ptr().cast() });
    for group in textures.chain(buffers) {
        // SAFETY: the group names its own records.
        assert!(unsafe { check(&[group], true) }.is_ok());
    }
}

/// The arena merge ORs a new transition into the pending buffer barrier. Its
/// constant call sites pass states 1, 2, 5 and 6; every OR of their rows keeps
/// a row.
#[test]
fn the_arena_merges_keep_a_row() {
    let states = [1u16, 2, 5, 6];
    for a in states {
        for b in states {
            for c in states {
                for d in states {
                    let sync = [engine_sync(a, false, false) | engine_sync(c, false, false), engine_sync(b, false, false) | engine_sync(d, false, false)];
                    let access = [engine_access(a, false) | engine_access(c, false), engine_access(b, false) | engine_access(d, false)];
                    assert_eq!(check_sync_access(sync, access), Ok(false));
                }
            }
        }
    }
}

#[test]
fn layouts_map_to_the_host() {
    assert_eq!(host_layout(LAYOUT_CONSOLE_PRESENT), Some(LAYOUT_COMMON));
    assert_eq!(host_layout(LAYOUT_UNDEFINED), Some(LAYOUT_UNDEFINED));
    assert_eq!(host_layout(19), Some(19));
    assert_eq!(host_layout(LAYOUT_LAST_SHARED), Some(LAYOUT_LAST_SHARED));
    assert_eq!(host_layout(32), None);
    assert!(is_write(LAYOUT_UA) && is_write(LAYOUT_RT) && !is_write(6));
    assert!(!texture_flags_known(2));
}

/// The legacy slot: hints dropped, an unchanged state follows the engine's
/// own rule (nothing, or the UAV ordering barrier for unordered access).
#[test]
fn legacy_transitions_follow_the_engine_rule() {
    assert_eq!(legacy_transition(0x4, 0xC0), Ok(LegacyMove::Change { before: 0x4, after: 0xC0 }));
    assert_eq!(legacy_transition(0xC0, 0xC0), Ok(LegacyMove::Nothing));
    assert_eq!(legacy_transition(0x8, 0x8), Ok(LegacyMove::Uav));
    assert_eq!(legacy_transition(0x8000_0000, 0x4), Err("barrier-state"));
    for bit in 25..32 {
        assert_eq!(legacy_state(1 << bit | 0x4), Err("barrier-state"), "bit {bit}");
    }
}

/// `D3D12EnhancedBarriers.md`, "Access Bits Barrier Sync Compatibility": per
/// access bit, the single sync bits listed for it (`ALL` left out), and
/// `NON_PIXEL_SHADING`, the aggregate of vertex, compute and ray tracing shading,
/// where one of those is listed.
#[test]
fn each_access_goes_with_the_syncs_of_the_specification() {
    let rows: [(u32, &[u32]); 23] = [
        (0x1, &[0x8, 0x2, 0x1000, 0x2000]),
        (0x2, &[0x8, 0x10, 0x80, 0x2, 0x1000, 0x2000]),
        (0x4, &[0x4, 0x2]),
        (0x8, &[0x2, 0x40]),
        (0x10, &[0x8, 0x10, 0x80, 0x2, 0x1000, 0x8000, 0x4000, 0x100, 0x2000]),
        (0x20, &[0x2, 0x20]),
        (0x40, &[0x2, 0x20]),
        (0x80, &[0x8, 0x10, 0x80, 0x2, 0x1000, 0x80_0000, 0x100, 0x2000]),
        (0x100, &[0x8, 0x2, 0x1000, 0x2000]),
        (0x200, &[0x800]),
        (0x400, &[0x200]),
        (0x800, &[0x200]),
        (0x1000, &[0x400]),
        (0x2000, &[0x400]),
        (0x4000, &[0x80, 0x100, 0x1000, 0x80_0000, 0x100_0000, 0x4000, 0x2000]),
        (0x8000, &[0x80, 0x100, 0x1000, 0x80_0000, 0x100_0000, 0x2000]),
        (0x1_0000, &[0x10, 0x1000]),
        (0x2_0000, &[0x10_0000]),
        (0x4_0000, &[0x10_0000]),
        (0x8_0000, &[0x20_0000]),
        (0x10_0000, &[0x20_0000]),
        (0x20_0000, &[0x40_0000]),
        (0x40_0000, &[0x40_0000]),
    ];
    for (access, syncs) in rows {
        for sync in (0..32).map(|bit| 1u32 << bit).filter(|s| s & SYNC_KNOWN != 0) {
            let listed = syncs.contains(&sync) || sync == 1 || sync == 0x8000_0000;
            let expected = if listed {
                Ok(false)
            } else if access == 0x40 {
                Ok(true)
            } else {
                Err(ACCESS_WITHOUT_SYNC)
            };
            for (syncs, accesses) in [([sync, 1], [access, 0]), ([1, sync], [0, access])] {
                assert_eq!(check_sync_access(syncs, accesses), expected, "access {access:#x} sync {sync:#x}");
            }
            // The correction touches the depth read alone, and leaves it matched.
            let host = depth_read_sync(sync, access);
            assert_eq!(host, if expected == Ok(true) { sync | SYNC_DEPTH_STENCIL } else { sync });
        }
        assert_eq!(check_sync_access([0, 1], [access, 0]), Err(ACCESS_WITHOUT_SYNC), "NONE goes with NO_ACCESS alone");
    }
    assert_eq!(check_sync_access([0, 0x1000], [ACCESS_NO_ACCESS; 2]), Ok(false));
    assert_eq!(depth_read_sync(0, ACCESS_NO_ACCESS), 0);
    // A bit that is matched does not excuse one that is not.
    assert_eq!(check_sync_access([0x1000, 1], [0x80 | 0x400, 0]), Err(ACCESS_WITHOUT_SYNC));
    assert_eq!(check_sync_access([0x1000, 1], [0x80 | 0x40 | 0x400, 0]), Err(ACCESS_WITHOUT_SYNC));
}

/// The title's depth reads (state 20) reach the host with the depth sync, in
/// its order, one host call for a call that fits; everything else as it is.
#[test]
fn depth_reads_get_their_sync_and_nothing_else_changes() {
    use super::barrier_depth_read::corrected;
    let record = |before: u16, after: u16| ConsoleTexture {
        sync: [engine_sync(before, false, false), engine_sync(after, false, false)],
        access: [engine_access(before, false), engine_access(after, false)],
        layout: [engine_layout(before, false), engine_layout(after, false)],
        resource: resource(),
        range: [u32::from(before), 1, 0, 1, 0, 1],
        flags: 0,
    };
    let group = |records: &[ConsoleTexture]| ConsoleGroup { kind: GROUP_TEXTURE, count: records.len() as u32, barriers: records.as_ptr().cast() };
    let buffers = [ConsoleBuffer { sync: [0x1000; 2], access: [0x10, 0x80], resource: resource(), offset: 0, size: u64::MAX }];
    let buffer = ConsoleGroup { kind: GROUP_BUFFER, count: 1, barriers: buffers.as_ptr().cast() };
    let run = |title: &[ConsoleTexture]| {
        let groups = [buffer, group(title)];
        // SAFETY: each group names its own records.
        let split = unsafe { check(&groups, true) }.unwrap();
        assert!(split.depth_read);
        // SAFETY: as above.
        assert_eq!(unsafe { check(&groups, false) }.unwrap_err().shape, "barrier-depth-read-list");
        let (mut calls, mut out, mut kept) = (0, Vec::new(), 0);
        // SAFETY: as above; `corrected` hands out groups of the same kinds.
        unsafe {
            corrected(&groups, |groups| {
                calls += 1;
                assert!(!check(groups, true).unwrap().depth_read);
                for g in groups {
                    if g.kind == GROUP_TEXTURE {
                        out.extend_from_slice(std::slice::from_raw_parts(g.barriers.cast::<ConsoleTexture>(), g.count as usize));
                    } else {
                        assert_eq!(g.barriers, buffer.barriers);
                        kept += 1;
                    }
                }
            });
        }
        assert_eq!((out.len(), kept), (title.len(), 1));
        for (host, title) in out.iter().zip(title) {
            assert_eq!((host.access, host.layout, host.resource, host.range, host.flags), (title.access, title.layout, title.resource, title.range, title.flags));
            for side in 0..2 {
                let reads = title.access[side] == 0xC0 && title.sync[side] == 0x1000;
                assert_eq!(host.sync[side], if reads { 0x1020 } else { title.sync[side] });
            }
        }
        calls
    };
    // The five shapes the logs hold, with neighbours that stay as they are.
    let title = [record(1, 20), record(20, 1), record(20, 15), record(15, 20), record(20, 19), record(19, 1), record(5, 1), record(22, 14)];
    assert_eq!(run(&title), 1);
    // More records than the stack holds: runs, in order.
    let many: Vec<_> = title.iter().copied().cycle().take(70).collect();
    assert_eq!(run(&many), 1 + 3);
}
