//! Seam `content/texture-residency`: a streamed slot
//! texture holds only the mips its engine residency state makes resident.
//!
//! The engine decides the state of each slot (target recompute, admission,
//! flush); the native block completion (`block::block`, one job
//! entry `tag -> state`) is where that decision reaches memory. Here, per
//! entry:
//!
//! - **upgrade** (`state > tag`): book the texture
//!   that holds the chain from mip [`host_top`] (`streams - state`, lowered
//!   only where a block format's top extent would not be whole blocks), copy
//!   the mips the current texture holds and the new state keeps GPU to GPU
//!   (`enginehook_d3d12::texture::residency::copy_mips`), and swap the slot
//!   record's `+0x20` to it ([`swap`]). The old texture's key goes into the
//!   job entry's second word, the engine's own "new backing of this
//!   transition" word (the console block writes its arena block there and the
//!   finalise swaps it in). At the native finalise, **after** the view names
//!   the new texture (`textures::finalise`), the old texture goes to the
//!   engine's deferred release ([`defer_release`]). An upgrade then streams
//!   its new mips into the new texture.
//! - **state 0** (eviction): what the console block does at `state == 0`: the view
//!   becomes the null descriptor, `+0x20 = 0`, `+0x08 = 0`, `+0x0C &= 0xF000`,
//!   slot `+0x0E = 0`. The record's fields and the texture's retirement are the
//!   engine's own function, called here ([`defer_release`]).
//!
//! # Retirement at the engine's deferred release
//!
//! - **Result**: a slot texture the record (or a transition) stops naming
//!   stays alive as long as the engine keeps a console slot resource alive
//!   after dropping it, so a descriptor copy taken from the earlier view
//!   and bound by a later list never names a destroyed texture.
//! - The release seam (`texture::native::release`), which books the retirement in
//!   the book and lets the engine drop its COM reference. The entry is reached at
//!   the third close after the call. The replaced texture of a transition has the
//!   same engine bound: the retire books the console block's free (phase B) no
//!   earlier than its frame counter `+ 2`.
//! - **Object**: the slot's booked texture (GPU-only), still in the key map
//!   and holding the engine's COM reference until that release.
//! - **Allocation**: unchanged; the book is the one owner.
//! - **Completion**: none here; the release seam's `ResourceBook::release`
//!   (every engine queue's newest value, the copy that read the texture).
//! - **Retirement**: the engine's frame close, by generation key.
//! - **Failure**: `texture-residency-owned` (a record whose `+0x10 & 4` would
//!   send the engine into its console address arm), `texture-residency-stale`
//!   (the entry word names no live key, or the key map no longer names the
//!   texture).
//!
//! # Raises that overtake each other
//!
//! The title can ask a slot for more levels again before the raise before it
//! ended. The record then names the newest texture, whose levels may still be on
//! their way, while the ones before it stand. Each new texture knows the one it
//! takes over from (`Resident::take_over`) until the raise that replaced that one
//! ends ([`part`]) and it goes to the deferred release. The slot view is written
//! on the newest of them that has its levels ([`showable`]): no thread of the
//! title waits for a disk, and what a view names is always alive.
//!
//! # Dropped textures
//!
//! A texture the title emptied stays in the book, bounded, under the name of
//! its content ([`content`]); the next upgrade of the same content gets it back
//! ([`Target::Back`]).
//!
//! The slot texture is booked at the first residency, never at the slot construct
//! (U2: `slot::slot_view` publishes `+0x20 = 0`, a null view).
//!
//! # Lowerings
//!
//! A lowering (`0 < state < tag`) keeps the texture ([`lower`]): the levels it
//! gave up are filed in the book ([`super::given_up`]).
//!
//! Mip numbers here are always the whole chain's (the engine's view `mip`, the
//! stream reads, the `Resident` marks of a slot texture); a texture's own
//! subresource 0 is mip `top`.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use enginehook_contract::plan::TexturePlan;
use enginehook_contract::proof::Proof;
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Content, Key, QueueUse};
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::machine::memory::memory_detail::CacheReading;
use enginehook_d3d12::texture::Resident;
use enginehook_d3d12::texture::residency::{Side, chain_plan, copy_mips};
use enginehook_telemetry::count;
use enginehook_telemetry::reload::{self, Event, Op};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::stream::{self, LayoutRecord};
use crate::device::DeviceOwner;
use crate::dstorage::retention::{keep, publish_kept};
use crate::texture::record::{Record, off};

/// The book refused the texture of the new state (no fallback to a longer
/// chain).
pub const CREATE: Refusal = Refusal::new("texture-residency-create");
/// A mip the new state keeps is not resident in the current texture (no
/// producer ever wrote it there), or the texture starts below it.
pub const COPY: Refusal = Refusal::new("texture-residency-copy");
/// The job entry's second word at the finalise is neither 0 nor a key the
/// native block wrote, or that key is no longer live.
pub const STALE: Refusal = Refusal::new("texture-residency-stale");
/// The slot record names a resource the book does not know.
pub const UNBOOKED: Refusal = Refusal::new("texture-residency-unbooked");
/// The record's `+0x10 & 4` is set.
pub const OWNED: Refusal = Refusal::new("texture-residency-owned");

pub type ResourceReplace = extern "system" fn(*mut u8, usize);

mod replace {
    /// `+0x10` u16: bit 2 selects the console address arm. (The function
    /// also clears `+0x08` and the low 12 bits of `+0x0C`.)
    pub const FLAGS: usize = 0x10;
    pub const ADDRESSED: u16 = 4;
    /// The bytes of a record the function touches (through `+0x28`).
    pub const BYTES: usize = 0x28;
}

/// Hands the texture `rec+0x20` names to the engine's deferred release, by the
/// engine's own function (see the module contract): on return `+0x20 = 0`,
/// `+0x08 = 0`, `+0x0C &= 0xF000`. The key map entry and the engine's COM
/// reference stay until the frame close releases the entry through the release
/// seam.
///
/// # Safety
/// `rec` is a record writable through `+0x28`; `replace` is the engine
/// function (the `resource_replace` fact).
pub unsafe fn defer_release(replace: ResourceReplace, rec: *mut u8) -> Result<(), Refusal> {
    // SAFETY: by this function's contract.
    unsafe { unowned(rec) }?;
    replace(rec, 0);
    Ok(())
}

/// Refuses a record whose release would take the console address arm.
///
/// # Safety
/// `rec` is a record readable through `+0x12`.
pub(super) unsafe fn unowned(rec: *const u8) -> Result<(), Refusal> {
    // SAFETY: by this function's contract.
    let flags = unsafe { rec.add(replace::FLAGS).cast::<u16>().read_unaligned() };
    if flags & replace::ADDRESSED != 0 { Err(OWNED) } else { Ok(()) }
}

/// [`defer_release`] for a texture no record names any more (the one a
/// transition replaced): the engine function reads only `+0x10`, `+0x14`
/// and `+0x20` of its record, so it is given a record holding just the
/// resource, which it puts on its deferred release list like the
/// eviction's.
///
/// # Safety
/// `replace` is the engine function; `raw` is a live resource holding the
/// engine's COM reference.
pub unsafe fn defer_release_of(replace: ResourceReplace, raw: usize) -> Result<(), Refusal> {
    #[repr(C, align(8))]
    struct Lone([u8; replace::BYTES]);
    let mut lone = Lone([0; replace::BYTES]);
    // SAFETY: inside the local record.
    unsafe { lone.0.as_mut_ptr().add(off::RESOURCE).cast::<usize>().write_unaligned(raw) };
    // SAFETY: a record of `replace::BYTES` bytes; by this function's contract.
    unsafe { defer_release(replace, lone.0.as_mut_ptr()) }
}

/// The top mip of the texture holding the chain from `want` on: `want`, or
/// the nearest mip above it whose extent is whole `block`s (D3D12: a block
/// format's mip 0 is a multiple of the block). The extra mips are allocated,
/// never written and never named by a view (its `MostDetailedMip` is at least
/// `want`). Pure.
pub fn host_top(plan: &TexturePlan, block: u32, want: u32) -> u32 {
    let block = block.max(1);
    let fits = |top: u32| (plan.shape.width >> top) % block == 0 && (plan.shape.height >> top) % block == 0;
    (0..=want.min(u32::from(plan.shape.mips).saturating_sub(1))).rev().find(|&top| fits(top)).unwrap_or(0)
}

/// The job entry's second word for the key of the texture a transition
/// replaced (`index + 1` keeps the word non-zero; 0 = none). Pure.
pub fn pack(key: Key) -> Result<u64, Refusal> {
    let low = key.index.checked_add(1).ok_or(STALE)?;
    Ok(u64::from(key.generation) << 32 | u64::from(low))
}

/// [`pack`]'s inverse: `None` for 0, a refusal for a word no block wrote.
pub fn unpack(word: u64) -> Result<Option<Key>, Refusal> {
    if word == 0 {
        return Ok(None);
    }
    let low = word as u32;
    if low == 0 {
        return Err(STALE);
    }
    Ok(Some(Key { index: low - 1, generation: (word >> 32) as u32 }))
}

/// The mips `first..mips` of a `mips`-mip chain as a [`Resident`] mask.
pub fn tail_mask(first: u32, mips: u32) -> u32 {
    Resident::mask(first, mips.saturating_sub(first))
}

/// The slot record's whole-chain plan: the shell the construct built
/// (`slot::slot_plan`, checked against the stream layout there).
///
/// # Safety
/// `rec` is the slot's live texture record (readable through `+0x4B`).
pub unsafe fn full_plan(rec: *const u8, record: &LayoutRecord) -> Result<TexturePlan, Refusal> {
    // SAFETY: by this function's contract.
    let r = unsafe { Record::read(rec) };
    super::slot::shell_plan(&r, stream::desc_swizzle(&record.desc)?)
}

/// The texture a slot record names now: its raw pointer, key and top mip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Current {
    pub raw: usize,
    pub key: Key,
    pub top: u32,
}

/// `rec+0x20` and what the book knows of it; `None` before the first
/// residency or after an eviction.
///
/// # Safety
/// `rec` is a live slot record.
pub unsafe fn current(owner: &DeviceOwner, rec: *const u8, mips: u16) -> Result<Option<Current>, Refusal> {
    // SAFETY: by this function's contract.
    let raw = unsafe { rec.add(off::RESOURCE).cast::<usize>().read_unaligned() };
    if raw == 0 {
        return Ok(None);
    }
    let key = owner.keys().get(raw).ok_or(UNBOOKED)?;
    holding(owner, key, mips).map(Some)
}

/// The streamed texture `key` of a slot whose whole chain has `mips` levels.
fn holding(owner: &DeviceOwner, key: Key, mips: u16) -> Result<Current, Refusal> {
    let (raw, held) = owner.book().with(key, |host, _| match host {
        HostResource::Texture(t) => Ok((t.resource().as_raw() as usize, u32::from(t.desc().MipLevels))),
        _ => Err(UNBOOKED),
    })??;
    let top = u32::from(mips).checked_sub(held).ok_or(UNBOOKED)?;
    Ok(Current { raw, key, top })
}

/// The texture `key` took over from, while its slot still has both.
fn before(owner: &DeviceOwner, key: Key) -> Result<Option<Key>, Refusal> {
    owner.book().with(key, |host, _| match host {
        HostResource::Texture(t) => Ok(t.resident().before()),
        _ => Err(UNBOOKED),
    })?
}

/// Says from which texture `key` takes over ([`before`]).
fn take_over(owner: &DeviceOwner, key: Key, old: Option<Key>) -> Result<(), Refusal> {
    owner.book().with(key, |host, _| match host {
        HostResource::Texture(t) => {
            t.resident().take_over(old);
            Ok(())
        }
        _ => Err(UNBOOKED),
    })?
}

/// From `now` back, the first texture that `stands`. Pure.
pub(super) fn newest<T: Copy, E>(now: T, mut stands: impl FnMut(T) -> Result<bool, E>, mut before: impl FnMut(T) -> Result<Option<T>, E>) -> Result<Option<T>, E> {
    let mut at = Some(now);
    while let Some(texture) = at {
        if stands(texture)? {
            return Ok(Some(texture));
        }
        at = before(texture)?;
    }
    Ok(None)
}

/// The newest texture of the slot, from the record's `now` back, whose levels
/// `first..` were all written and proven. Never waits. `None`: no texture the
/// slot still has holds them yet.
pub(super) fn showable(owner: &DeviceOwner, now: Current, mips: u16, first: u32) -> Result<Option<Current>, Refusal> {
    let mask = tail_mask(first, u32::from(mips));
    let proofs = owner.book().backend().proofs();
    let stands = |texture: Current| match resident(owner, texture.key, mask)? {
        Some(proof) => proofs.reached(&proof),
        None => Ok(false),
    };
    newest(now, stands, |texture| before(owner, texture.key)?.map(|key| holding(owner, key, mips)).transpose())
}

/// The raise that replaced the texture of `word` ([`pack`]) ended: no view of the
/// slot is written on it any more. A slot emptied since names nothing that
/// leads to it.
///
/// # Safety
/// `rec` is a live slot record.
pub(super) unsafe fn part(owner: &DeviceOwner, rec: *const u8, mips: u16, word: u64) -> Result<(), Refusal> {
    let Some(old) = unpack(word)? else { return Ok(()) };
    // SAFETY: by this function's contract.
    let Some(now) = (unsafe { current(owner, rec, mips) })? else { return Ok(()) };
    match newest(now.key, |key| Ok(before(owner, key)? == Some(old)), |key| before(owner, key))? {
        Some(heir) => take_over(owner, heir, None),
        None => Ok(()),
    }
}

/// The proof of the levels `mask` alone in the book entry `key` (`None`: one of
/// them was never written).
pub fn resident(owner: &DeviceOwner, key: Key, mask: u32) -> Result<Option<Proof>, Refusal> {
    owner.book().with(key, |host, _| match host {
        HostResource::Texture(t) => Ok(t.resident().covers(mask)),
        _ => Err(UNBOOKED),
    })?
}

/// What the texture `key` takes on the card, for the reload trace (0: not a
/// live texture).
pub(super) fn card_bytes(owner: &DeviceOwner, key: Key) -> u64 {
    let bytes = owner.book().with(key, |host, _| match host {
        HostResource::Texture(t) => t.bytes(),
        _ => 0,
    });
    bytes.unwrap_or(0)
}

/// Books the texture holding `plan`'s chain from `top`; answers its key and
/// raw pointer (one COM reference for the engine, as the create seam gives).
pub fn book_chain(owner: &DeviceOwner, plan: &TexturePlan, top: u32) -> Result<(Key, usize), Refusal> {
    let chain = chain_plan(plan, top)?;
    let (key, published) = owner.book().create(enginehook_contract::plan::Plan::Texture(chain)).map_err(|_| CREATE)?;
    let engine = owner.book().with(key, |host, _| match host {
        HostResource::Texture(t) => Some(t.resource().clone()),
        _ => None,
    });
    let Ok(Some(resource)) = engine else {
        let _ = owner.book().release(key, QueueUse::NONE);
        return Err(CREATE);
    };
    if let Err(refusal) = owner.keys().insert(published.resource, key) {
        drop(resource);
        let _ = owner.book().release(key, QueueUse::NONE);
        return Err(refusal);
    }
    count!(super::RESIDENCY_CREATED);
    Ok((key, resource.into_raw() as usize))
}

/// Copies whole-chain mips `first..mips` of `from` into the texture `to`
/// (holding the chain from `to_top`), marks them resident there with the
/// copy's proof and the source's, and books the copy as `to`'s content and a read of `from`
/// (`ResourceBook::with_copied`). Every kept mip must be resident in `from`
/// (`texture-residency-copy`); a pending producer of `from` is ordered
/// before the copy by the uploader (timeline order, or its GPU wait on a
/// stored load into `from`, marked at its block before `Submit`).
pub fn retain(owner: &DeviceOwner, from: Current, to: Key, to_top: u32, first: u32, mips: u32) -> Result<u64, Refusal> {
    let mask = tail_mask(first, mips);
    let source_proof = resident(owner, from.key, mask)?.ok_or(COPY)?;
    let uploader = owner.book().backend().uploader();
    let produced = owner.book().with_copied(from.key, to, |source, dest| {
        let (HostResource::Texture(s), HostResource::Texture(d)) = (source, dest) else { return Err(COPY) };
        let fence = copy_mips(uploader, Side { host: s, top: from.top }, Side { host: d, top: to_top }, first, mips - first)?;
        d.resident().mark(mask, source_proof.and(Proof::upload(fence)));
        Ok(std::num::NonZeroU64::new(fence))
    })?;
    match produced? {
        Some(fence) => Ok(fence.get()),
        None => Err(COPY),
    }
}

/// The textures a transition replaced and the engine did not take back yet:
/// the time a streamed texture is held in two sizes. Measuring build only.
static REPLACED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn held_twice(owner: &DeviceOwner, key: Key, begins: bool) {
    if !enginehook_telemetry::enabled() {
        return;
    }
    let bytes = owner.book().with(key, |host, _| if let HostResource::Texture(t) = host { t.bytes() } else { 0 }).unwrap_or(0);
    let [count, held, peak] = &REPLACED;
    if begins {
        count.fetch_add(1, Relaxed);
        peak.fetch_max(held.fetch_add(bytes, Relaxed) + bytes, Relaxed);
    } else {
        count.fetch_sub(1, Relaxed);
        held.fetch_sub(bytes, Relaxed);
    }
}

/// The row of the memory breakdown: textures held in two sizes now, the
/// smaller copies' bytes, and the most at one time.
pub(crate) fn held_twice_row() -> Vec<CacheReading> {
    let [count, held, peak] = REPLACED.each_ref().map(|v| v.load(Relaxed));
    vec![CacheReading { name: "streamed-textures.replaced", count, bytes: held, note: format!("peak={peak}") }]
}

/// Points the slot record at the texture `raw`. The old texture stays in
/// the key map with the engine's COM reference: the view still names it
/// until the finalise, which hands it to the engine's deferred release
/// ([`release_replaced`]). Answers the job entry word naming the old key (0:
/// none).
///
/// # Safety
/// `rec` is the slot's live record, writable through `+0x28`.
pub unsafe fn swap(owner: &DeviceOwner, rec: *mut u8, old: Option<Current>, raw: usize) -> Result<u64, Refusal> {
    let Some(old) = old else {
        // SAFETY: by this function's contract.
        unsafe { rec.add(off::RESOURCE).cast::<usize>().write_unaligned(raw) };
        return Ok(0);
    };
    if owner.keys().get(old.raw) != Some(old.key) {
        return Err(STALE);
    }
    let word = pack(old.key)?;
    // SAFETY: by this function's contract.
    unsafe { rec.add(off::RESOURCE).cast::<usize>().write_unaligned(raw) };
    held_twice(owner, old.key, true);
    Ok(word)
}

/// Undoes [`book_chain`] for a texture never published in a record.
pub fn unbook(owner: &DeviceOwner, key: Key, raw: usize) {
    owner.keys().remove(raw);
    // SAFETY: the engine reference `book_chain` answered.
    drop(unsafe { ID3D12Resource::from_raw(raw as *mut core::ffi::c_void) });
    let _ = owner.book().release(key, QueueUse::NONE);
}

/// What a transition books.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The current texture already holds the new state's chain: it stays.
    Keep(Current),
    /// A new texture holding the chain from `top`.
    New { key: Key, raw: usize, top: u32 },
    /// The texture the title dropped with this content, back from the book:
    /// it holds every wanted mip.
    Back { key: Key, raw: usize, top: u32 },
}

/// The name of the chain an upgrade streams:
/// its archive, the file offset of its stream 0 there (which every other
/// stream follows from) and the layout record it is read by.
pub fn content(archive: u64, chain: u64, record: &LayoutRecord) -> Content {
    let mut bytes = Vec::with_capacity(48);
    bytes.extend_from_slice(&archive.to_le_bytes());
    bytes.extend_from_slice(&chain.to_le_bytes());
    bytes.extend_from_slice(&record.desc);
    for v in record.start.iter().chain(&record.count).chain([&record.planes]) {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    Content(xxhash_rust::xxh3::xxh3_128(&bytes))
}

/// The engine released the slot texture `key` for good: it stays in the
/// book for the next ask of its content when it has a name nobody else holds,
/// else it retires. Every other texture retires too.
pub fn retire(owner: &DeviceOwner, key: Key) -> Result<(), Refusal> {
    super::given_up::take_back(owner, key, super::given_up::Change::Released);
    let named = owner.book().with(key, |host, _| match host {
        HostResource::Texture(t) => t.resident().content().map(|content| (content, t.bytes())),
        _ => None,
    })?;
    let Some((content, bytes)) = named else { return owner.book().release(key, QueueUse::NONE) };
    keep(owner, key, content, bytes)
}

/// The dropped texture of `content` whose chain starts at `top` or above and
/// that holds every mip of `mask`: its key, raw pointer (one COM reference for
/// the engine, as [`book_chain`] gives) and top mip.
fn back(owner: &DeviceOwner, content: Content, mips: u32, top: u32, mask: u32) -> Result<Option<(Key, usize, u32)>, Refusal> {
    let mut found = None;
    let key = owner.book().reuse(content, |host, _| {
        let HostResource::Texture(t) = host else { return false };
        let Some(held) = mips.checked_sub(u32::from(t.desc().MipLevels)) else { return false };
        if held > top || t.resident().covers(mask).is_none() {
            return false;
        }
        found = Some((t.resource().clone(), held));
        true
    })?;
    publish_kept(owner);
    let (Some(key), Some((resource, held))) = (key, found) else { return Ok(None) };
    owner.keys().insert(resource.as_raw() as usize, key)?;
    Ok(Some((key, resource.into_raw() as usize, held)))
}

/// The texture of a transition to the chain from `want` (`streams - state`):
/// the current one when it already holds that chain from `host_top` or
/// above (the upgrade fills it), else the one the
/// title dropped with the same `content`, else a new one.
pub fn target(owner: &DeviceOwner, current: Option<Current>, plan: &TexturePlan, block: u32, want: u32, content: Option<Content>) -> Result<Target, Refusal> {
    let top = host_top(plan, block, want);
    let mips = u32::from(plan.shape.mips);
    match current {
        Some(c) if c.top <= top => Ok(Target::Keep(c)),
        _ => {
            if let Some(content) = content
                && let Some((key, raw, top)) = back(owner, content, mips, top, tail_mask(want, mips))?
            {
                return Ok(Target::Back { key, raw, top });
            }
            // A slot without a texture: its first residency, created ahead.
            let (key, raw) = if current.is_none() { super::ahead::take_or_book(owner, plan, top) } else { book_chain(owner, plan, top) }?;
            Ok(Target::New { key, raw, top })
        }
    }
}

/// Fills a new texture's kept mips `keep..` from the current one (none for
/// `keep == mips`), then publishes it in the record; answers the job entry
/// word. On a refusal the new texture is unbooked and the record untouched.
///
/// # Safety
/// `rec` is the slot's live record, writable through `+0x28`.
pub unsafe fn publish_new(owner: &DeviceOwner, rec: *mut u8, current: Option<Current>, new: (Key, usize, u32), keep: u32, mips: u32) -> Result<u64, Refusal> {
    let (key, raw, top) = new;
    if keep < mips {
        undone(current.ok_or(COPY).and_then(|c| retain(owner, c, key, top, keep, mips)), || unbook(owner, key, raw))?;
    }
    undone(take_over(owner, key, current.map(|c| c.key)), || unbook(owner, key, raw))?;
    // SAFETY: by this function's contract. A record that refuses the new
    // texture never named it: it goes back.
    undone(unsafe { swap(owner, rec, current, raw) }, || unbook(owner, key, raw))
}

/// `answer`, with `undo` run once when it is a refusal.
fn undone<T>(answer: Result<T, Refusal>, undo: impl FnOnce()) -> Result<T, Refusal> {
    answer.inspect_err(|_| undo())
}

/// A lowering to `state` (`0 < state`): the slot names the mips from `streams -
/// state` on. Its texture holds them (`host_top` never falls with the wanted
/// mip) and stays; the levels above are given up ([`super::given_up`]). The
/// job entry's second word stays 0: nothing was replaced.
///
/// # Safety
/// `place` names the live record of a slot, readable through `+0x4B`.
pub(super) unsafe fn lower(owner: &DeviceOwner, place: super::given_up::Place, record: &LayoutRecord, state: u32) -> Result<(), Refusal> {
    let rec = place.record as *const u8;
    let texture = stream::texture(record)?;
    // SAFETY: by this function's contract.
    let plan = unsafe { full_plan(rec, record) }?;
    let want = record.streams().checked_sub(state).ok_or(stream::STATE)?;
    // SAFETY: as above.
    let current = unsafe { current(owner, rec, plan.shape.mips) }?.ok_or(UNBOOKED)?;
    if current.top > host_top(&plan, texture.desc.block, want) {
        return Err(COPY);
    }
    count!(super::RESIDENCY_KEPT);
    super::given_up::list(owner, place, current, &plan, texture.desc.block, want);
    Ok(())
}

/// The eviction (`state == 0`): the engine's own function (the texture to the
/// deferred release list, `+0x20 = 0`, `+0x08 = 0`, `+0x0C &= 0xF000`:
/// [`defer_release`]), then the null view and slot `+0x0E = 0`, in the console
/// block's order. The field order inside is not observable by a finalise: the
/// drain runs the blocks and the retire under one lock.
///
/// # Safety
/// `slot` is the live 16-byte slot; its record (when non-null) is writable
/// through `+0x28`; `replace` is the engine function.
pub unsafe fn evict(owner: &DeviceOwner, replace: ResourceReplace, slot: *mut u8) -> Result<(), Refusal> {
    use super::finalise::slot as s;
    // SAFETY: by this function's contract.
    let rec = unsafe { slot.add(s::RECORD).cast::<*mut u8>().read() };
    if rec.is_null() {
        return Ok(());
    }
    // SAFETY: as above.
    let mips = unsafe { rec.add(off::MIPS).read() };
    // The texture must be one the release seam will find (`UNBOOKED`).
    // SAFETY: `rec` is the slot's record, checked non-null above.
    let Some(held) = (unsafe { self::current(owner, rec, u16::from(mips)) })? else {
        return Ok(());
    };
    super::given_up::take_back(owner, held.key, super::given_up::Change::Evicted);
    // SAFETY: as above; the record keeps its view object.
    unsafe {
        defer_release(replace, rec)?;
        super::slot_view::write(owner, rec, 15)?;
        slot.add(s::CLAMP).write(0);
    }
    if reload::on() {
        let bytes = card_bytes(owner, held.key);
        reload::record(Event { who: slot as u64, what: held.raw as u64, a: bytes, ..Event::new(Op::Dropped) });
    }
    count!(super::RESIDENCY_EVICTED);
    Ok(())
}

/// The finalise's hand-over of the texture a transition replaced (`word` is
/// the job entry's second word), after the view names its successor: to
/// the engine's deferred release ([`defer_release_of`]). The key must still
/// be live and named by the key map (`texture-residency-stale`).
///
/// # Safety
/// `replace` is the engine function.
pub unsafe fn release_replaced(owner: &DeviceOwner, replace: ResourceReplace, word: u64) -> Result<(), Refusal> {
    let Some(key) = unpack(word)? else { return Ok(()) };
    let raw = owner
        .book()
        .with(key, |host, _| match host {
            HostResource::Texture(t) => {
                // Its successor holds all of it: not worth keeping.
                t.resident().supersede();
                Some(t.resource().as_raw() as usize)
            }
            _ => None,
        })
        .map_err(|_| STALE)?
        .ok_or(STALE)?;
    if owner.keys().get(raw) != Some(key) {
        return Err(STALE);
    }
    held_twice(owner, key, false);
    // SAFETY: by this function's contract; the engine's reference on the
    // replaced texture is the one its create published.
    unsafe { defer_release_of(replace, raw) }?;
    count!(super::RESIDENCY_RELEASED);
    Ok(())
}

#[cfg(test)]
#[path = "tests_residency.rs"]
mod tests;
#[cfg(test)]
#[path = "tests_retention.rs"]
mod tests_retention;
