//! The translated stages on disk: one set of the content-addressed store
//! ([`enginehook_cache::set_store`]), which is this translator's.
//!
//! A row of the set is a stage or a refusal under its name ([`cache_key`]). The
//! DXIL is a blob that every set shares; the hardware stage and the immediate
//! samplers are in the row, so two translators that wrote the same DXIL keep
//! it once. This file is a part of the set's name (`build.rs`): a change of what
//! it writes makes another set.
//!
//! # The immediate sampler slots
//!
//! A stage's DXIL names its immediate samplers by heap slot, which comes from
//! the description's hash; two that meet there take neighbouring slots in the
//! order met ([`slots`]). A slot is only meaningful against the table that
//! assigned it, so the set keeps that table as a note:
//!
//! - opening the store books the set's table in this process before any stage of
//!   it is read or translated, so a new translation never takes a slot that a
//!   stored stage names. A new set begins with the table of every description the
//!   other sets know ([`slots::arranged`]);
//! - a stage is put only after the table that covers its slots, and the store
//!   writes both in that order.
//!
//! Without it each run assigned the slots in its own thread order, and the claims
//! of stages from several runs failed.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use enginehook_cache::set_store::{SetStore, Stored};
use enginehook_cache::sets::{self, RowKey};
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use super::super::ShaderStage;
use super::stage_refusal::{self, KIND_REFUSAL};
use super::stages::{HostStage, ImmediateSlot};
use super::translator::Stopped;
use crate::descriptor::immediate::slots;

counters! {
    // A row or a blob that does not hold what was put: made again.
    pub STAGE_DISK_CORRUPT = "pipeline/stage-disk-corrupt";
    pub SLOT_TABLE_RESTORED = "pipeline/slot-table-restored";
    pub SLOT_TABLE_REFUSED = "pipeline/slot-table-refused";
    pub SLOT_TABLE_SAVED = "pipeline/slot-table-saved";
}

/// The kind of a stage's row.
const KIND_HOST_STAGE: u8 = 1;
/// The note that holds the slot table.
const SAMPLERS: &str = "samplers";

/// The pipeline store's folder under the cache folder `root`.
pub(in crate::pipeline) fn folder(root: &Path) -> PathBuf {
    root.join("p2")
}

/// What one row answers.
pub(in crate::pipeline) enum Answer {
    Stage(HostStage),
    Refusal(Stopped),
}

/// The set this process reads and fills.
pub(in crate::pipeline) struct StageStore {
    set: SetStore,
    /// The generation of the slot table the set last took.
    saved: Mutex<Option<u64>>,
}

impl Deref for StageStore {
    type Target = SetStore;

    fn deref(&self) -> &SetStore {
        &self.set
    }
}

impl StageStore {
    /// Opens the set `id` under the cache folder `root` and books its slot
    /// table. Refusals of [`SetStore::open`].
    pub(in crate::pipeline) fn open(root: &Path, id: u128) -> Result<Self, Refusal> {
        let folder = folder(root);
        let set = SetStore::open(&folder, id)?;
        let own = set.note(SAMPLERS).and_then(|note| decode_slots(&note));
        let table = match &own {
            Some(table) => table.clone(),
            None => known(&folder),
        };
        let (generation, refused) = slots::restore(&table);
        count!(SLOT_TABLE_RESTORED, table.len());
        if refused > 0 {
            count!(SLOT_TABLE_REFUSED, refused);
        }
        // The set's own table, whole: nothing to write until a slot is booked.
        let saved = (own.is_some() && refused == 0).then_some(generation);
        Ok(Self { set, saved: Mutex::new(saved) })
    }

    /// Whether a stage or a refusal is stored under `key`.
    pub(in crate::pipeline) fn holds(&self, key: &[u8; 32]) -> bool {
        self.set.contains(&cache_key(key))
    }

    /// Whether what is stored under `key` is a refusal.
    pub(in crate::pipeline) fn refuses(&self, key: &[u8; 32]) -> bool {
        self.set.kind(&cache_key(key)) == Some(KIND_REFUSAL)
    }

    /// The content (a part of its hash) and the length of the DXIL under `key`,
    /// without reading it.
    pub(in crate::pipeline) fn content(&self, key: &[u8; 32]) -> Option<(u64, u32)> {
        self.set.blob(&cache_key(key)).map(|(blob, len)| (blob.0 as u64, len))
    }

    /// Reads what is stored under `key`. What does not hold is a miss.
    pub(in crate::pipeline) fn load(&self, key: &[u8; 32]) -> Option<Answer> {
        let Ok(stored) = self.set.get(&cache_key(key)) else {
            count!(STAGE_DISK_CORRUPT);
            return None;
        };
        let stored = stored?;
        let answer = match stored.kind {
            KIND_HOST_STAGE => decode(&stored.info, stored.bytes).map(Answer::Stage),
            KIND_REFUSAL => stage_refusal::decode(&stored.info).map(Answer::Refusal),
            _ => None,
        };
        if answer.is_none() {
            count!(STAGE_DISK_CORRUPT);
        }
        answer
    }

    /// Stores `stage` under `key`: answered from now on, written behind.
    pub(in crate::pipeline) fn keep(&self, key: &[u8; 32], stage: &HostStage) {
        self.save_slots();
        self.set.put(cache_key(key), row(stage));
    }

    /// [`Self::keep`] for a background thread: waits while too much is unwritten.
    pub(in crate::pipeline) fn keep_wait(&self, key: &[u8; 32], stage: &HostStage) -> Result<(), Refusal> {
        self.save_slots();
        self.set.put_wait(cache_key(key), row(stage))
    }

    /// Stores that the translator refuses `key`.
    pub(in crate::pipeline) fn refuse(&self, key: &[u8; 32], error: &Stopped) {
        self.set.put(cache_key(key), Stored { kind: KIND_REFUSAL, info: stage_refusal::encode(error), bytes: Arc::from([]) });
    }

    /// Puts the process's slot table before the stage that needs it, if a slot was
    /// booked since the last time. That is rare: else one lock and a compare.
    fn save_slots(&self) {
        let mut saved = self.saved.lock().unwrap_or_else(PoisonError::into_inner);
        if *saved == Some(slots::generation()) {
            return;
        }
        // Under the lock: tables go in the order of their generations.
        let (generation, table) = slots::snapshot();
        self.set.set_note(SAMPLERS, &encode_slots(&table));
        *saved = Some(generation);
        count!(SLOT_TABLE_SAVED);
    }
}

/// The table of every description the sets in `folder` know, for a new one. A
/// set that cannot be read adds nothing: its descriptions are met again.
fn known(folder: &Path) -> Vec<(u32, slots::Bits)> {
    let others = sets::list(folder).unwrap_or_default();
    let tables = others.iter().filter_map(|&(id, _)| {
        let set = sets::read(folder, id).ok()??;
        decode_slots(set.note(SAMPLERS)?)
    });
    slots::arranged(tables.flatten().map(|(_, bits)| bits)).unwrap_or_default()
}

/// The name of the row under `key`: the stage key, and for a program with a
/// row of its own the version of that too ([`super::own_rows`]).
pub(in crate::pipeline) fn cache_key(key: &[u8; 32]) -> RowKey {
    let version = super::stage_key::source_of(key).and_then(|source| super::own_rows::version(&source));
    match version {
        None => {
            let mut name = [0; 16];
            name.copy_from_slice(&key[..16]);
            name
        }
        Some(version) => {
            let mut h = xxhash_rust::xxh3::Xxh3::new();
            h.update(key);
            h.update(&version.to_le_bytes());
            h.digest128().to_be_bytes()
        }
    }
}

/// Bytes of one stored immediate slot: the slot and the ten description words.
const SLOT_BYTES: usize = 4 * 11;

fn push_slot(slot: u32, bits: &slots::Bits, out: &mut Vec<u8>) {
    out.extend_from_slice(&slot.to_le_bytes());
    bits.iter().for_each(|word| out.extend_from_slice(&word.to_le_bytes()));
}

fn read_slots(bytes: &[u8]) -> impl Iterator<Item = (u32, slots::Bits)> + '_ {
    let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    bytes.chunks_exact(SLOT_BYTES).map(move |c| (word(c), std::array::from_fn(|i| word(&c[4 + i * 4..]))))
}

/// `[count u32][count x (slot, 10 words) LE]`.
fn encode_slots(slots: &[(u32, slots::Bits)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + slots.len() * SLOT_BYTES);
    out.extend_from_slice(&(slots.len() as u32).to_le_bytes());
    slots.iter().for_each(|(slot, bits)| push_slot(*slot, bits, &mut out));
    out
}

fn decode_slots(bytes: &[u8]) -> Option<Vec<(u32, slots::Bits)>> {
    let (count, rest) = bytes.split_first_chunk::<4>()?;
    let count = u32::from_le_bytes(*count) as usize;
    (rest.len() == count.checked_mul(SLOT_BYTES)?).then(|| read_slots(rest).collect())
}

/// `[stage byte][count x (slot, 10 words) LE]`, beside the DXIL.
fn row(stage: &HostStage) -> Stored {
    let mut info = Vec::with_capacity(1 + stage.samplers.len() * SLOT_BYTES);
    info.push(stage_byte(stage.stage));
    stage.samplers.iter().for_each(|s| push_slot(s.slot, &s.bits, &mut info));
    Stored { kind: KIND_HOST_STAGE, info, bytes: stage.dxil.clone() }
}

fn decode(info: &[u8], dxil: Arc<[u8]>) -> Option<HostStage> {
    let (&tag, table) = info.split_first()?;
    if dxil.is_empty() || !table.len().is_multiple_of(SLOT_BYTES) {
        return None;
    }
    let samplers = read_slots(table).map(|(slot, bits)| ImmediateSlot { slot, bits }).collect();
    Some(HostStage { stage: byte_stage(tag)?, dxil, samplers })
}

const fn stage_byte(stage: ShaderStage) -> u8 {
    match stage {
        ShaderStage::Geometry => 4,
        ShaderStage::Vertex => 5,
        ShaderStage::Pixel => 6,
        ShaderStage::Mesh => 7,
        ShaderStage::Compute => 8,
        // No program is made for them: read back as no stage.
        ShaderStage::Hull | ShaderStage::Domain => 0,
    }
}

const fn byte_stage(byte: u8) -> Option<ShaderStage> {
    Some(match byte {
        4 => ShaderStage::Geometry,
        5 => ShaderStage::Vertex,
        6 => ShaderStage::Pixel,
        7 => ShaderStage::Mesh,
        8 => ShaderStage::Compute,
        _ => return None,
    })
}

#[cfg(test)]
#[path = "tests/stage_store.rs"]
mod tests;
