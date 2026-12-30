//! The slots of the immediate range: one process-wide entry per distinct
//! sampler description a translated program holds itself.
//!
//! The slot is part of the translated bytes, so it comes from the description
//! alone (by its hash), never from the order descriptions are met in: threads
//! and runs make the same DXIL. Two descriptions whose hashes meet take
//! neighbouring slots, the first one first. A stage loaded from the disk cache
//! carries the slots its DXIL names; [`claim`] books them again in this process
//! and answers `false` when the slot already holds another description, so the
//! caller translates the stage again instead of sampling through the wrong
//! sampler. The same description may sit in two slots (harmless).
//!
//! The table is persisted with the stages that name it: the stage store
//! ([`snapshot`] after each booking, [`restore`] when the store opens, before
//! any translation), so a stored stage's slots hold its descriptions in every
//! later run and [`claim`] does not fail on a store this table wrote.
//!
//! Only where two hashes meet does the order of booking show. [`arranged`] is
//! the table without it: a function of the descriptions as a set. A new store
//! books that of all descriptions known here before its first translation, so a
//! stage the translator did not change has the same bytes in both stores. The
//! title has 28 descriptions and none of their hashes meet (seven stores of as
//! many translators, 27 December 2026), so nothing reads the containers ahead for it.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use enginehook_decompiler::engine::layout::{SAMPLERS, TITLE_SAMPLERS};

/// First heap index of the immediate range. The title's shader-visible
/// sampler heap (128 entries) lies below it.
pub(crate) const IMMEDIATE_SAMPLER_BASE: u32 = TITLE_SAMPLERS;

/// Slots of the immediate range: up to the shader-visible sampler heap's
/// D3D12 limit of 2048.
pub(crate) const IMMEDIATE_SAMPLER_SLOTS: u32 = SAMPLERS - TITLE_SAMPLERS;

/// The range is full: more distinct immediate samplers than slots.
pub(crate) const IMMEDIATE_SAMPLERS_FULL: &str = "immediate-sampler-slots-full";

/// A sampler a program holds itself, in D3D12's own numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ImmediateSampler {
    /// The `D3D12_FILTER` word.
    pub(crate) filter: u32,
    /// `D3D12_TEXTURE_ADDRESS_MODE` per axis.
    pub(crate) address: [u32; 3],
    pub(crate) mip_lod_bias: f32,
    pub(crate) max_anisotropy: u32,
    /// `D3D12_COMPARISON_FUNC`.
    pub(crate) comparison: u32,
    /// `D3D12_STATIC_BORDER_COLOR`: 0 transparent black, 1 opaque black,
    /// 2 opaque white.
    pub(crate) border: u32,
    pub(crate) min_lod: f32,
    pub(crate) max_lod: f32,
}

/// A description as plain words: what tells two apart, and its stored form.
pub(crate) type Bits = [u32; 10];

impl ImmediateSampler {
    pub(crate) fn bits(&self) -> Bits {
        let [u, v, w] = self.address;
        let (bias, least, most) = (self.mip_lod_bias.to_bits(), self.min_lod.to_bits(), self.max_lod.to_bits());
        [self.filter, u, v, w, bias, self.max_anisotropy, self.comparison, self.border, least, most]
    }

    pub(crate) fn from_bits(bits: Bits) -> Self {
        let [filter, u, v, w, bias, max_anisotropy, comparison, border, least, most] = bits;
        Self {
            filter,
            address: [u, v, w],
            mip_lod_bias: f32::from_bits(bias),
            max_anisotropy,
            comparison,
            border,
            min_lod: f32::from_bits(least),
            max_lod: f32::from_bits(most),
        }
    }
}

#[derive(Default)]
struct Table {
    by_desc: HashMap<Bits, u32>,
    by_slot: HashMap<u32, Bits>,
    pending: Vec<u32>,
    /// Bumped by every booking: a persisted table names the generation it
    /// was taken at.
    generation: u64,
}

impl Table {
    fn set(&mut self, slot: u32, bits: Bits) {
        self.by_slot.insert(slot, bits);
        self.by_desc.entry(bits).or_insert(slot);
        self.pending.push(slot);
        self.generation += 1;
    }

    /// The slot of `bits`: the existing one, or the first free slot from its
    /// home on.
    fn book(&mut self, bits: Bits) -> Result<u32, &'static str> {
        if let Some(&slot) = self.by_desc.get(&bits) {
            return Ok(slot);
        }
        let home = home(&bits);
        let free = (0..IMMEDIATE_SAMPLER_SLOTS)
            .map(|n| (home + n) % IMMEDIATE_SAMPLER_SLOTS)
            .find(|slot| !self.by_slot.contains_key(slot))
            .ok_or(IMMEDIATE_SAMPLERS_FULL)?;
        self.set(free, bits);
        Ok(free)
    }

    fn claim(&mut self, slot: u32, bits: Bits) -> bool {
        match self.by_slot.get(&slot) {
            Some(held) => *held == bits,
            None if slot < IMMEDIATE_SAMPLER_SLOTS => {
                self.set(slot, bits);
                true
            }
            None => false,
        }
    }
}

/// Where a description's search for a slot starts.
fn home(bits: &Bits) -> u32 {
    let mut hasher = blake3::Hasher::new();
    for word in bits {
        hasher.update(&word.to_le_bytes());
    }
    let [a, b, c, d, ..] = *hasher.finalize().as_bytes();
    u32::from_le_bytes([a, b, c, d]) % IMMEDIATE_SAMPLER_SLOTS
}

/// The slots of `descriptions`, whatever the order and the repeats they come
/// in: each at its home, or where homes meet at the next free slot, the
/// lower home and then the lower words first. One more description moves only those
/// that it meets.
pub(crate) fn arranged(descriptions: impl IntoIterator<Item = Bits>) -> Result<Vec<(u32, Bits)>, &'static str> {
    let mut all: Vec<(u32, Bits)> = descriptions.into_iter().map(|bits| (home(&bits), bits)).collect();
    all.sort_unstable();
    all.dedup();
    let mut table = Table::default();
    let mut slots = all.into_iter().map(|(_, bits)| Ok((table.book(bits)?, bits))).collect::<Result<Vec<_>, _>>()?;
    slots.sort_unstable();
    Ok(slots)
}

fn table() -> MutexGuard<'static, Table> {
    static TABLE: LazyLock<Mutex<Table>> = LazyLock::new(Mutex::default);
    TABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The slot of `sampler`, booked on the first call for its description.
pub(crate) fn slot(sampler: &ImmediateSampler) -> Result<u32, &'static str> {
    table().book(sampler.bits())
}

/// Books `bits` at `slot` for a stage loaded from the cache: `true` when the
/// slot is free or already holds them, `false` when it holds another
/// description.
pub(crate) fn claim(slot: u32, bits: Bits) -> bool {
    table().claim(slot, bits)
}

/// The slots booked since the last call, with their descriptions, for the
/// device to write into the heap. Empty on most calls.
pub(crate) fn take_pending() -> Vec<(u32, ImmediateSampler)> {
    let mut table = table();
    let pending = std::mem::take(&mut table.pending);
    pending.into_iter().map(|slot| (slot, ImmediateSampler::from_bits(table.by_slot[&slot]))).collect()
}

/// The table's booking generation: changes whenever a slot is booked.
pub(crate) fn generation() -> u64 {
    table().generation
}

/// Every booked slot with its description, by slot, and the generation they
/// were read at (one lock: the list is exactly that generation's table).
pub(crate) fn snapshot() -> (u64, Vec<(u32, Bits)>) {
    let table = table();
    let mut slots: Vec<_> = table.by_slot.iter().map(|(&slot, &bits)| (slot, bits)).collect();
    slots.sort_unstable_by_key(|&(slot, _)| slot);
    (table.generation, slots)
}

/// Books a persisted table ([`snapshot`]'s list) in this process: each slot
/// is [`claim`]ed. Answers the generation after the restore and how many
/// entries were refused (a slot already holding another description, or out
/// of range); a stage naming a refused slot fails its own claim and is
/// translated again.
pub(crate) fn restore(slots: &[(u32, Bits)]) -> (u64, usize) {
    let mut table = table();
    let refused = slots.iter().filter(|&&(slot, bits)| !table.claim(slot, bits)).count();
    (table.generation, refused)
}

#[cfg(test)]
#[path = "slots_tests.rs"]
pub(crate) mod tests;
