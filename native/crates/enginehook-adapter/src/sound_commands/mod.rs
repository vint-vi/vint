//! Seam `policy/sound-commands`: the game's update has four buffers of sound
//! commands in place of two.
//!
//! Each turn the update waits until its current buffer is free, fills it and
//! hands it over; the title's mixer takes a buffer three sound blocks (16 ms)
//! after the block count noted with it, and frees it. With two buffers an
//! update shorter than about 9 ms waits for its own sound. The title's rule,
//! its order and its wait stay; only the ring is longer.
//!
//! The title reaches a buffer through a signed index: slot = client + index x
//! 40 bytes. The client's allocation is made longer and the two added slots
//! lie behind the title's fields, at the indices 6 and 7, so every reader of
//! the index works as it is. Four places know that there are two, and are
//! ours for this one client: making it, handing over, taking, freeing.

mod install;
mod ring;
#[cfg(test)]
mod tests;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, Value, stop, stop_with};

pub use install::{audit, install, install_table};
use ring::{Calls, Client};

/// Seam of the game update's sound command buffers.
pub const SEAM: &str = "policy/sound-commands";

/// The game update's client was made twice without a shutdown between.
const SECOND_CLIENT: Refusal = Refusal::new("sound-commands-second-client");

/// The title's functions and numbers, set before any byte is patched.
static CALLS: OnceLock<Calls> = OnceLock::new();
/// The game update's client while it lives, else 0. The mixer's loop compares
/// each client with it ([`install`]'s stub).
static GAME: AtomicUsize = AtomicUsize::new(0);

fn calls() -> &'static Calls {
    CALLS.get().expect("set before the first patch")
}

/// In place of the title's call that makes the update's client: the title
/// makes it, then its two added buffers are made. The update hands over
/// nothing before this returns, so the mixer finds only empty slots until the
/// client is named in [`GAME`].
extern "system" fn create(id: u32, bytes: u32) -> u32 {
    let calls = calls();
    let index = (calls.create)(id, bytes);
    // SAFETY: the title's list holds the client it just made at `index`. The
    // list moves only when a 1st or 17th client is added; three are.
    let client = Client(unsafe { *(*(calls.clients as *const *const usize)).add(index as usize) });
    // SAFETY: a client made by the title in an allocation of `ring::BYTES`.
    if let Err(refusal) = unsafe { client.widen(id, bytes, calls) } {
        stop_with(SEAM, refusal, &[("bytes", Value::U(bytes.into()))]);
    }
    if GAME.swap(client.0, Ordering::AcqRel) != 0 {
        stop(SEAM, SECOND_CLIENT);
    }
    tracing::info!(buffers = ring::RING.len(), title_buffers = 2, bytes, "sound-commands: the game update's client is made");
    index
}

/// In place of the title's hand-over, at the one call where the client is the
/// game update's. `noted` is the block count the update read.
extern "system" fn hand_over(noted: u32) {
    let client = GAME.load(Ordering::Acquire);
    if client == 0 {
        // No client yet: the title's index is -1 and its hand-over returns.
        return;
    }
    // SAFETY: a live client this seam widened; only its update hands over.
    if let Err(index) = unsafe { Client(client).hand_over(noted) } {
        stop_with(SEAM, ring::BAD_INDEX, &[("index", Value::I(index.into()))]);
    }
}

/// The mixer's turn at the game update's client; the title's loop does the
/// other clients itself.
extern "system" fn collect(mixer: usize, client: usize) {
    let calls = calls();
    // SAFETY: the title's mixer and its live client, on the mixer's thread.
    unsafe {
        let blocks = ((mixer + calls.block_count) as *const u32).read();
        Client(client).collect(mixer, blocks, calls);
    }
}

/// In place of the free of a client's first slot, in the mixer's shutdown;
/// the title frees the client itself right after.
extern "system" fn free(client: usize) {
    let calls = calls();
    if GAME.compare_exchange(client, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        // SAFETY: a client this seam widened, at the end of its life.
        unsafe { Client(client).close(calls) };
    }
    (calls.slot_free)(client);
}
