//! The Xbox list sync hints `SyncTopOfPipeX` (`+0x418`) and
//! `SyncBottomOfPipeX` (`+0x420`), decided once per call from the list kind
//! and the console's own flag words (`D3D12XBOX_SYNC_FLAGS` /
//! `D3D12XBOX_SYNC_CONTROL_FLAGS`).
//!
//! On PC the GPU caches belong to the driver: a D3D12 barrier, a fence and the
//! `ExecuteCommandLists` boundary make memory visible. A console cache
//! operation with no execution dependency therefore has no host command. A
//! bit that orders execution (a partial flush, idle, a command-processor
//! sync) or a block flush is not decided here and stops by name with its
//! fields.

/// `D3D12XBOX_SYNC_FLAG_KCACHE_INVALIDATE`: scalar (constant) cache.
pub(super) const KCACHE_INVALIDATE: u32 = 0x0000_0080;
/// `D3D12XBOX_SYNC_FLAG_VCACHE_INVALIDATE` (= `GL0_INVALIDATE`).
pub(super) const GL0_INVALIDATE: u32 = 0x0000_0100;
/// `D3D12XBOX_SYNC_FLAG_GL1_INVALIDATE`.
pub(super) const GL1_INVALIDATE: u32 = 0x0000_0200;
/// `D3D12XBOX_SYNC_FLAG_GL2_INVALIDATE`.
pub(super) const GL2_INVALIDATE: u32 = 0x0000_4000;
/// `D3D12XBOX_SYNC_FLAG_GL2_WRITEBACK`.
pub(super) const GL2_WRITEBACK: u32 = 0x0000_8000;

/// The cache-maintenance bits decided as host-free on a recording list: each
/// invalidates or writes back a GPU cache level and orders no work.
pub(super) const CACHE_ONLY: u32 =
    KCACHE_INVALIDATE | GL0_INVALIDATE | GL1_INVALIDATE | GL2_INVALIDATE | GL2_WRITEBACK;

/// `D3D12XBOX_SYNC_CONTROL_FLAG_GCR_SEQUENCE_FORWARD` / `_REVERSE`: the order
/// the cache levels are processed in, meaningful only to the cache operation.
pub(super) const GCR_SEQUENCE: u32 = 0x0001_0000 | 0x0002_0000;

/// What the host does for one sync hint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SyncAnswer {
    /// A frame list's creation-time pair before its sealing `Close`: nothing
    /// is recorded afterwards, so the hint orders nothing (`sync-xbox-noop`).
    SealedListNoop,
    /// A top-of-pipe cache operation on a recording list: driver-owned
    /// caches on PC, no host command (`sync-cache-maintenance`).
    CacheMaintenance,
}

/// The one decision. `pool` is the list kind the title recorded through
/// (`ConsoleList::pool`); `offset` the slot. A refusal names the shape; the
/// caller adds the fields.
pub(super) fn decide(pool: bool, offset: usize, flags: u32, control: u32) -> Result<SyncAnswer, &'static str> {
    if !pool {
        return Ok(SyncAnswer::SealedListNoop);
    }
    // Bottom of pipe runs after the earlier work drains: a wait for earlier work,
    // never seen on a recording list.
    if offset != super::console_slot::SYNC_TOP_OF_PIPE_X {
        return Err("sync-bottom-of-pipe-recording-unported");
    }
    if flags & !CACHE_ONLY != 0 {
        return Err("sync-recording-flags-unported");
    }
    if control & !GCR_SEQUENCE != 0 {
        return Err("sync-recording-control-unported");
    }
    Ok(SyncAnswer::CacheMaintenance)
}
