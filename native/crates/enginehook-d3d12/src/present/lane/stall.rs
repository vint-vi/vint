//! Loading frames: what the lane shows before the title's first present.
//!
//! The lane's chain exists from the device seam on (the engine's shown hwnd,
//! [`PresentLane::create`]), but until the title presents nothing is shown:
//! boot loading and a cold shader cache keep the client black for a long
//! time, and the overlay (the compile notice, the F9 line) is drawn only
//! inside a present. So a helper thread, started once at [`super::install`],
//! watches the title's present count ([`super::title_fps::count`], one
//! relaxed load per tick). Once the title has been silent for [`STALL_AFTER`]
//! it presents a loading frame every [`STALL_TICK`]: the next image cleared
//! to black, then the overlay over it with the silence's length
//! ([`crate::overlay::record_stalled`]).
//!
//! A loading frame is a title present in every host respect: the lane's
//! lock, the image's own recording pair (reused only after its last list's
//! fence), one list ordered on the direct timeline, the same `Present`
//! arguments. It differs in two places:
//!
//! - it takes the chain's latency slot only when the slot is free (a 0 ms
//!   wait right before `Present`), so every loading present pairs with one
//!   wait and the title's own frame wait keeps its count; a busy slot skips
//!   the frame (`present/stall-busy`);
//! - it runs only while the title has never presented (checked under the
//!   lock). After the title's first frame the flip model keeps that frame on
//!   screen through any later stall, and the chain's images (`FLIP_DISCARD`)
//!   hold no defined content to show again, so the thread ends.
//!
//! The title's present is unaffected: it waits at most one loading frame's
//! record and submit for the lock, and its image index, fence order and
//! latency count are the chain's own. Per tick: no heap allocation in the
//! lane (the overlay source's text is its own).
//!
//! A device lost at a loading frame's `Present` stops as `device-lost`, like
//! the title's own. Any other refused loading frame is logged with its shape
//! and ends the thread (`present/stall-refused`).

use crate::measure::gpu_events::own;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandList, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_RESOURCE_STATE_PRESENT,
    D3D12_RESOURCE_STATE_RENDER_TARGET,
};
use windows::core::HRESULT;

use super::{answered, present_args, refuse, reset, title_fps, wait_copied, Pair, PresentLane, Presented, STALL_MS};
use crate::error::{hr, Result, Step};
use crate::fence::Submit;
use crate::present::transition;

/// Silence after which the lane shows a loading frame.
pub const STALL_AFTER: Duration = Duration::from_millis(250);
/// The loading frames' period (10 Hz).
pub const STALL_TICK: Duration = Duration::from_millis(100);

/// The title's silence from its present count, sampled once per tick. Pure.
#[derive(Clone, Copy, Debug)]
pub struct StallWatch {
    seen: u64,
    since: Instant,
}

impl StallWatch {
    /// Starts watching at `now` with the title's present count `count`.
    pub fn new(now: Instant, count: u64) -> Self {
        StallWatch { seen: count, since: now }
    }

    /// The silence at `now` when it reached [`STALL_AFTER`], else `None`. A
    /// changed count restarts the silence.
    pub fn observe(&mut self, count: u64, now: Instant) -> Option<Duration> {
        if count != self.seen {
            self.seen = count;
            self.since = now;
            return None;
        }
        let quiet = now.saturating_duration_since(self.since);
        (quiet >= STALL_AFTER).then_some(quiet)
    }
}

/// What one loading-frame attempt answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stalled {
    /// The loading frame was presented (or the client was occluded).
    Shown,
    /// The chain's latency slot was busy: nothing presented this tick.
    Busy,
    /// The title has presented: loading frames are over.
    TitleShown,
    /// The device was removed, reset or hung (the DXGI answer).
    DeviceLost(HRESULT),
}

impl PresentLane {
    /// Presents one loading frame (module doc) for a title silent for
    /// `quiet`: the next image cleared to black plus the overlay.
    pub fn present_stalled(&self, quiet: Duration) -> Result<Stalled> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.presented {
            return Ok(Stalled::TitleShown);
        }
        if let Some(code) = self.settled()? {
            return Ok(Stalled::DeviceLost(code));
        }
        let current = (state.chain.plan().width, state.chain.plan().height);
        let output = state.client.extent().unwrap_or(current);
        if current != output {
            self.resize(&mut state, output)?;
        }
        let index = state.chain.chain().current_index() as usize;
        let state = &mut *state;
        let rtv = state.composer.rtv_at(index as u32);
        let (Some(image), Some(pair)) = (state.images.get(index), state.pairs.get_mut(index)) else {
            return Err(refuse("present-back-buffer"));
        };
        if pair.last != 0 && self.timeline.completed()? < pair.last {
            wait_copied(&*self.timeline, &pair.allocator, pair.last, STALL_MS)?;
        }
        reset(pair)?;
        record_clear(pair, image, rtv);
        let quiet_ms = u32::try_from(quiet.as_millis()).unwrap_or(u32::MAX);
        if let Err(why) = crate::overlay::record_stalled(&pair.list, index as u32, image, output, quiet_ms) {
            // Closed (never executed), as for a refused title compose.
            // SAFETY: a recording list.
            let _ = unsafe { pair.list.Close() };
            return Err(why);
        }
        // SAFETY: a recording list.
        hr(Step::CommandListClose, unsafe { pair.list.Close() })?;
        let lists = [Some(<&ID3D12CommandList>::from(&pair.list).clone())];
        pair.last = self.timeline.submit(&Submit::Lists(&lists), &mut |_| {})?;
        // The latency slot last, so a refusal above never takes one.
        if !state.chain.wait_frame(0)? {
            enginehook_telemetry::count!(super::PRESENT_STALL_BUSY);
            return Ok(Stalled::Busy);
        }
        let (interval, tearing) = present_args((self.sync)(), self.tearing);
        let answer = state.chain.call(interval, tearing).and_then(|call| self.timeline.present(call));
        match answered(answer, "present-stall-failed")? {
            Presented::Shown => {
                enginehook_telemetry::count!(super::PRESENT_STALL_FRAMES);
                Ok(Stalled::Shown)
            }
            Presented::DeviceLost(code) => Ok(Stalled::DeviceLost(code)),
        }
    }
}

/// Clears `image` (in `PRESENT`) to opaque black through its RTV `rtv`.
fn record_clear(pair: &Pair, image: &windows::Win32::Graphics::Direct3D12::ID3D12Resource, rtv: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let open = [transition(image, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET)];
    let close = [transition(image, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT)];
    const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    let _event = own::scope(&pair.list, &own::LOADING_CLEAR);
    // SAFETY: a recording list; the image is live for the call, the RTV is
    // the composer's view of it, and the barriers borrow it without references.
    unsafe {
        pair.list.ResourceBarrier(&open);
        enginehook_telemetry::count!(enginehook_telemetry::zeroed::OUR_STALL_CLEAR);
        pair.list.ClearRenderTargetView(rtv, &BLACK, None);
        pair.list.ResourceBarrier(&close);
    }
}

/// Starts the helper (once, from [`super::install`]). A spawn the host
/// refuses is logged: the title still presents, only without loading frames.
pub(super) fn start() {
    let spawned = std::thread::Builder::new().name("enginehook-loading-frames".into()).spawn(run);
    if let Err(error) = spawned {
        tracing::warn!(%error, "present: loading-frame thread not started; the client stays black until the title presents");
    }
}

fn run() {
    let Some(lane) = super::installed() else { return };
    let mut watch = StallWatch::new(Instant::now(), title_fps::count());
    let mut shown = 0u64;
    loop {
        std::thread::sleep(STALL_TICK);
        let count = title_fps::count();
        if count != 0 {
            tracing::info!(shown, "present: the title presents; loading frames end");
            return;
        }
        let Some(quiet) = watch.observe(count, Instant::now()) else { continue };
        match lane.present_stalled(quiet) {
            Ok(Stalled::Shown) => {
                if shown == 0 {
                    tracing::info!(quiet_ms = quiet.as_millis() as u64, "present: no title frame yet; showing loading frames");
                }
                shown += 1;
            }
            Ok(Stalled::Busy) => {}
            Ok(Stalled::TitleShown) => {
                tracing::info!(shown, "present: the title presents; loading frames end");
                return;
            }
            Ok(Stalled::DeviceLost(code)) => {
                crate::removal::stop_present_lost(lane.stall_queue.raw(), code);
            }
            Err(error) => {
                enginehook_telemetry::count!(super::PRESENT_STALL_REFUSED);
                tracing::error!(%error, "present: loading frame refused; loading frames end");
                return;
            }
        }
    }
}
