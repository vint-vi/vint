//! In-flight translation claims: one translation per key at a time.
//!
//! Two threads (the title's PSO creates, the precompile's workers) can miss the
//! stage store on the same key at once. The first caller claims the key and translates; a second
//! caller waits for the first result instead of translating again
//! (`pipeline/stage-inflight-wait`), and the first one runs at its priority meanwhile.
//!
//! The map is sharded by the key's first byte (a BLAKE3 output, so uniform);
//! a claim locks one shard for a map probe. The hit path (the process stage
//! map) never reaches this module.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

use super::super::prepare::scheduler::lane::{self, Held, Lane};
use super::stages::HostStage;
use super::translator::Stopped;

const SHARDS: usize = 16;

type Answer = Result<HostStage, Stopped>;

enum State {
    Pending,
    Done(Answer),
    /// The claimer unwound without an answer: waiters claim again.
    Abandoned,
}

struct Slot {
    state: Mutex<State>,
    ready: Condvar,
    /// The thread that translates.
    maker: Arc<Lane>,
}

// Keys are BLAKE3 outputs: a fast hasher loses nothing.
type Shard = Mutex<HashMap<[u8; 32], Arc<Slot>, foldhash::fast::RandomState>>;

fn shards() -> &'static [Shard; SHARDS] {
    static MAP: OnceLock<[Shard; SHARDS]> = OnceLock::new();
    MAP.get_or_init(|| std::array::from_fn(|_| Mutex::default()))
}

fn shard(key: &[u8; 32]) -> &'static Shard {
    &shards()[usize::from(key[0]) % SHARDS]
}

/// The result of [`claim`].
pub(in crate::pipeline) enum Claim {
    /// This caller translates, then calls [`Lead::finish`].
    Lead(Lead),
    /// Another caller translated this key meanwhile; its answer.
    Done(Answer),
}

/// The right to translate one key. Dropped without [`finish`](Self::finish)
/// (a panic), it releases the waiters to claim again.
pub(in crate::pipeline) struct Lead {
    key: [u8; 32],
    slot: Arc<Slot>,
    finished: bool,
    _held: Held,
}

impl Lead {
    /// Publishes the answer to the waiters and releases the key.
    pub(in crate::pipeline) fn finish(mut self, answer: &Answer) {
        self.release(State::Done(answer.clone()));
    }

    fn release(&mut self, state: State) {
        self.finished = true;
        // Remove first: a caller arriving now claims anew and finds the
        // answer in the stage map (success) or translates again (failure).
        shard(&self.key).lock().unwrap_or_else(PoisonError::into_inner).remove(&self.key);
        *self.slot.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
        enginehook_telemetry::hitch::released(Arc::as_ptr(&self.slot) as usize);
        self.slot.ready.notify_all();
    }
}

impl Drop for Lead {
    fn drop(&mut self) {
        if !self.finished {
            self.release(State::Abandoned);
        }
    }
}

/// Claims `key` for translation, or waits for the caller that holds it.
pub(in crate::pipeline) fn claim(key: &[u8; 32]) -> Claim {
    loop {
        let slot = {
            let mut map = shard(key).lock().unwrap_or_else(PoisonError::into_inner);
            match map.get(key) {
                Some(slot) => Arc::clone(slot),
                None => {
                    let held = lane::hold();
                    let slot = Arc::new(Slot { state: Mutex::new(State::Pending), ready: Condvar::new(), maker: Arc::clone(&held) });
                    map.insert(*key, Arc::clone(&slot));
                    return Claim::Lead(Lead { key: *key, slot, finished: false, _held: held });
                }
            }
        };
        enginehook_telemetry::count!(super::stages::STAGE_INFLIGHT_WAIT);
        let _waiting = enginehook_telemetry::hitch::waiting(
            enginehook_telemetry::hitch::On::Thread,
            "pipeline/stage-in-flight",
            Arc::as_ptr(&slot) as usize,
        );
        let mut state = slot.state.lock().unwrap_or_else(PoisonError::into_inner);
        // Under the lock: it still translates this.
        if matches!(*state, State::Pending) {
            slot.maker.raise_to_mine();
        }
        while matches!(*state, State::Pending) {
            state = slot.ready.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        match &*state {
            State::Done(answer) => return Claim::Done(answer.clone()),
            _ => continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_second_claim_waits_for_the_first_answer() {
        let key = [7u8; 32];
        let Claim::Lead(lead) = claim(&key) else { panic!("first claim leads") };
        let waiters = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let got = claim(&key);
                        waiters.fetch_add(1, Ordering::SeqCst);
                        matches!(got, Claim::Done(Err(_)))
                    })
                })
                .collect();
            // The map, the lead and each waiter hold the slot. A thread that has
            // not come that far when the lead ends would lead itself.
            while Arc::strong_count(&lead.slot) < 2 + handles.len() {
                std::thread::yield_now();
            }
            assert_eq!(waiters.load(Ordering::SeqCst), 0, "waiters block while the claim is held");
            lead.finish(&Err(Stopped { name: "refused", why: String::new() }));
            for h in handles {
                assert!(h.join().unwrap(), "each waiter gets the leader's answer");
            }
        });
        assert!(matches!(claim(&key), Claim::Lead(_)), "the key is free after finish");
    }

    #[test]
    fn an_abandoned_claim_lets_a_waiter_lead() {
        let key = [9u8; 32];
        let Claim::Lead(lead) = claim(&key) else { panic!() };
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| matches!(claim(&key), Claim::Lead(_)));
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(lead);
            assert!(waiter.join().unwrap());
        });
    }
}
