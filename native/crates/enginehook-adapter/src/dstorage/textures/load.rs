//! VINT, 2026-12-31. One DirectStorage load per upgrade unit, sourced from
//! the converted store or the original archive, with one residency proof.

use enginehook_contract::plan::{Dst, Load};
use enginehook_contract::proof::Proof;
use enginehook_contract::refusal::{Refusal, Value};
use enginehook_core::resources::Key;
use enginehook_telemetry::{count, timed};

use super::capture::EngineReads;
use super::engine::{SLOT_MISMATCH, refuse};
use super::stream::{self, LayoutRecord};
use crate::device::DeviceOwner;
use crate::dstorage::title::com;

/// The destination of one upgrade: the texture's key, the slot's whole-chain
/// plan and the texture's top mip.
#[derive(Clone, Copy)]
pub(super) struct Dest {
    pub(super) key: Key,
    pub(super) plan: enginehook_contract::plan::TexturePlan,
    pub(super) host_top: u32,
}

/// Names what the texture `key` holds ([`super::residency::content`]).
pub(super) fn name(owner: &DeviceOwner, key: Key, content: enginehook_core::resources::Content) -> Result<(), Refusal> {
    use enginehook_d3d12::resource::HostResource;
    owner.book().with(key, |host, _| match host {
        HostResource::Texture(host) => {
            host.resident().name(content);
            Ok(())
        }
        _ => Err(SLOT_MISMATCH),
    })?
}

/// The landing of the upgrade's mips into `dest`; answers the loads it
/// issued (0: every mip was still there).
#[allow(clippy::too_many_arguments)]
pub(super) fn load_mips(
    slot: usize,
    owner: &DeviceOwner,
    record: &LayoutRecord,
    shape: &stream::StreamTexture,
    read: stream::StreamRead,
    asked: EngineReads,
    dest: Dest,
    owed: &mut Proof,
) -> Result<u64, Refusal> {
    let key = dest.key;
    let (first, count) = (read.first_mip, read.last_mip - read.first_mip + 1);
    let mips = enginehook_d3d12::texture::Resident::mask(first, count);
    let EngineReads { queue, ref reads, ref submits, staging, image, .. } = asked;
    // A re-upgrade of mips the texture already holds (a downgrade that kept
    // it, or a dropped texture that came back): no read, no decode, no
    // upload. The engine's reads are dropped unread and its next status completes on
    // the proof of the producers that wrote what the view will name (reached, or in
    // flight): a texture that came back may still be getting the mips below these.
    let chain = u32::from(dest.plan.shape.mips);
    let held = super::residency::resident(owner, key, mips)?.is_some();
    // VINT, 2026-12-30. Archive demand is by captured range, not stored
    // subresource. Keep the original codec even on a residency hit.
    #[cfg(feature = "telemetry")]
    for (read, file) in reads {
        // SAFETY: asked owns a reference to each file until it drops.
        let archive = unsafe { &**file }.identity();
        crate::dstorage::title::reread::Class::Texture.record(archive, read, held);
    }
    if held {
        let proof = named_proof(owner, key, first, chain)?;
        count!(super::STREAM_RESIDENT);
        com::push_loaded(queue, proof);
        *owed = owed.and(proof);
        return Ok(0);
    }
    let ids: Vec<crate::dstorage::texture_store::stored::ReadId> =
        // SAFETY: each held read keeps one reference to its file (dropped only by `drop_reads`
        // below).
        reads.iter().map(|(r, file)| crate::dstorage::texture_store::stored::ReadId::of(r, unsafe { &**file }, staging)).collect();
    let (n, proof) = if crate::dstorage::piece_store::direct::installed() {
        super::direct::issue(slot, owner, record, shape, read, ids, image, dest)?
    } else {
        let served = timed!(super::STREAM_FIND_TIME, {
            let units = upgrade_units(shape, read, &dest.plan, record, &ids, submits);
            units.and_then(|units| serve_units(owner, units))
        });
        if let Ok(Served::Missing(missing)) = &served {
            // The held reads keep their files alive for the stop's names.
            // SAFETY: the reads still hold their file references: they are dropped after this stop,
            // which does not return.
            let paths = reads.iter().map(|(_, file)| unsafe { &**file }.path());
            missing_stop(missing, &record.desc, read, image as u64, &ids, paths)
        }
        // Every upgrade is a stored load: the engine's reads are never issued.
        let Served::Load(loads) = served? else { return Err(crate::dstorage::texture_store::stored::TEXTURE_MISSING) };
        timed!(super::STREAM_ISSUE_TIME);
        let mut proof = Proof::NONE;
        for load in &loads {
            let load = host_load(load, &dest)?;
            proof = proof.and(issue_load(slot, owner, key, &load)?);
        }
        (loads.len() as u64, proof)
    };
    mark_resident(owner, key, mips, proof)?;
    let proof = named_proof(owner, key, first, chain)?;
    com::push_loaded(queue, proof);
    *owed = owed.and(proof);
    Ok(n)
}

pub(super) fn issue_load(slot: usize, owner: &DeviceOwner, key: Key, load: &Load) -> Result<Proof, Refusal> {
    let loaded = owner.book().load(key, load)?;
    count!(super::STREAM_LOADS);
    crate::dstorage::piece_store::gpu::trace_load(slot as u64, load, &loaded);
    Ok(loaded)
}

/// The view an upgrade ends in names the mips from its first on: those it reads
/// and those the texture had or was copied. The status waits for the producers of
/// them all, so the finalise finds everything complete and has no wait to fall into.
pub(super) fn named_proof(owner: &DeviceOwner, key: Key, first: u32, mips: u32) -> Result<Proof, Refusal> {
    super::residency::resident(owner, key, super::residency::tail_mask(first, mips))?.ok_or(super::slot_view::NOT_RESIDENT)
}

/// A stored load of whole-chain subresources into `dest`'s own: the stored
/// image is the copyable footprint of the range, the same in both chains
/// (a mip keeps its extent), so only the destination index moves.
pub(super) fn host_load(load: &enginehook_contract::plan::Load, dest: &Dest) -> Result<enginehook_contract::plan::Load, Refusal> {
    Ok(Load { dst: host_dst(load.dst, dest)?, ..*load })
}

pub(super) fn host_dst(dst: Dst, dest: &Dest) -> Result<Dst, Refusal> {
    let Dst::Texture { first, count, top } = dst else { return Err(SLOT_MISMATCH) };
    let mips = u32::from(dest.plan.shape.mips);
    if dest.host_top != 0 && (mips == 0 || first % mips < dest.host_top || first % mips + count > mips) {
        return Err(SLOT_MISMATCH);
    }
    let first = enginehook_d3d12::texture::chain_subresource(&dest.plan, dest.host_top, first);
    Ok(Dst::Texture { first, count, top })
}

/// Every stored load of an upgrade was issued: its mips hold content once
/// `proof` (theirs together) is reached.
pub(super) fn mark_resident(owner: &DeviceOwner, key: Key, mips: u32, proof: Proof) -> Result<(), Refusal> {
    use enginehook_d3d12::resource::HostResource;
    if proof.is_none() {
        return Err(SLOT_MISMATCH);
    }
    owner.book().with(key, |host, _| match host {
        HostResource::Texture(host) => {
            host.resident().mark(mips, proof);
            Ok(())
        }
        _ => Err(SLOT_MISMATCH),
    })?
}

/// How one upgrade is served: every unit a sealed hit (one load per unit,
/// the reads dropped unread), or not (play's stop, [`missing_stop`]).
pub(super) enum Served {
    Load(Vec<enginehook_contract::plan::Load>),
    Missing(Missing),
}

/// Why an upgrade has no stored load for every unit: the refusal, the
/// plan facts (`None`: a plan the conversion does not take) and the units
/// without an entry (keyed) or without a key.
pub(crate) struct Missing {
    pub(crate) refusal: Refusal,
    pub(crate) facts: Option<crate::dstorage::texture_store::convert_list::Facts>,
    pub(crate) missed: Vec<crate::dstorage::texture_store::convert_list::Unit>,
    pub(crate) unkeyed: usize,
}

/// An upgrade's units and keys ([`crate::dstorage::texture_store::units`]): `None` facts for a
/// plan the conversion does not take, `None` key for a unit without one
/// logical range: neither can be stored, so both stop by name.
pub(crate) struct Units {
    pub(crate) facts: Option<crate::dstorage::texture_store::convert_list::Facts>,
    pub(crate) units: Vec<(crate::dstorage::texture_store::units::UnitId, Option<enginehook_cache::Key>)>,
}

/// The units and keys of an upgrade of `shape` into a texture of `plan`
/// from the engine's captured reads `ids` and its submits (pure).
pub(crate) fn upgrade_units(
    shape: &stream::StreamTexture,
    read: stream::StreamRead,
    plan: &enginehook_contract::plan::TexturePlan,
    record: &stream::LayoutRecord,
    ids: &[crate::dstorage::texture_store::stored::ReadId],
    submits: &[crate::dstorage::texture_store::units::SubmitAt],
) -> Result<Units, Refusal> {
    use crate::dstorage::texture_store::units::{RequestAt, coarsest_mip, spans, unit_id, unit_key};
    let archive = ids.first().ok_or(crate::dstorage::texture_store::stored::NO_READS)?.archive;
    let one_archive = ids.iter().all(|r| r.archive == archive);
    let requests: Vec<RequestAt> = ids.iter().map(|r| RequestAt { staging: r.staging_offset, size: r.destination_size, codec: r.codec }).collect();
    let facts = crate::dstorage::texture_store::convert_list::Facts::of(plan);
    let mut units = Vec::new();
    for span in spans(shape, read.top, read.first_mip, read.last_mip, coarsest_mip(record)?)? {
        let id = unit_id(&span, read.top, archive, submits, &requests).filter(|_| one_archive);
        let key = match (&facts, &id) {
            (Some(facts), Some(id)) => Some(unit_key(&record.desc, facts, id)),
            _ => None,
        };
        let id = id.unwrap_or(crate::dstorage::texture_store::units::UnitId { first: span.first, count: span.count, top: read.top, archive, logical: 0, size: 0, codecs: 0 });
        units.push((id, key));
    }
    Ok(Units { facts, units })
}

pub(super) fn serve_units(owner: &DeviceOwner, units: Units) -> Result<Served, Refusal> {
    let mut loads = Vec::with_capacity(units.units.len());
    let mut missed = Vec::new();
    let mut unkeyed = 0;
    for (id, key) in units.units {
        let Some(key) = key else {
            unkeyed += 1;
            continue;
        };
        match crate::dstorage::texture_store::stored::lookup(owner, key, id.first, id.count)? {
            crate::dstorage::texture_store::stored::Serve::Load(load) => loads.push(load),
            crate::dstorage::texture_store::stored::Serve::Miss => missed.push(crate::dstorage::texture_store::convert_list::Unit { id, key }),
        }
    }
    let refusal = missing_refusal(units.facts.is_some(), unkeyed, missed.len());
    Ok(match refusal {
        None => Served::Load(loads),
        Some(refusal) => Served::Missing(Missing { refusal, facts: units.facts, missed, unkeyed }),
    })
}

/// The stop of an upgrade (pure): none when every unit is stored; a plan the
/// conversion does not take, then a unit without a key, before a unit
/// without an entry.
pub(crate) fn missing_refusal(facts: bool, unkeyed: usize, missed: usize) -> Option<Refusal> {
    if !facts {
        Some(crate::dstorage::texture_store::stored::TEXTURE_PLAN)
    } else if unkeyed > 0 {
        Some(crate::dstorage::texture_store::stored::TEXTURE_UNKEYED)
    } else if missed > 0 {
        Some(crate::dstorage::texture_store::stored::TEXTURE_MISSING)
    } else {
        None
    }
}

/// Play's stop for an upgrade without a stored load for every unit, naming
/// the asset: archive (host path and identity), descriptor, mips, the first
/// missing unit. The keyed units that missed are listed first and the
/// conversion stamp marked stale, so the next boot converts them.
#[cold]
#[inline(never)]
pub(super) fn missing_stop<'a>(
    missing: &Missing,
    desc: &[u8; 14],
    read: stream::StreamRead,
    image: u64,
    ids: &[crate::dstorage::texture_store::stored::ReadId],
    paths: impl ExactSizeIterator<Item = &'a [u16]> + Clone,
) -> ! {
    let archive = paths.clone().next().map(|p| String::from_utf16_lossy(p.split(|&c| c == 0).next().unwrap_or(&[]))).unwrap_or_default();
    let mut listed = Ok(());
    if let Some(facts) = &missing.facts
        && !missing.missed.is_empty()
    {
        let mut units = missing.missed.clone();
        listed = crate::dstorage::texture_store::convert_list::note(desc, facts, read.top, image, &mut units, ids.iter().copied().zip(paths));
    }
    if let Some(root) = crate::boot::cache_root() {
        crate::dstorage::texture_store::stamp::invalidate(root);
    }
    let unit = missing.missed.first().map(|u| u.id);
    let desc_hex = u128::from_le_bytes({
        let mut b = [0u8; 16];
        b[..14].copy_from_slice(desc);
        b
    });
    let desc_text = format!("{desc_hex:028x}");
    refuse(
        missing.refusal,
        &[
            ("archive", Value::Show(&archive)),
            ("archive_identity", Value::Hex(ids.first().map_or(0, |r| r.archive))),
            ("descriptor", Value::Show(&desc_text)),
            ("top_mip", Value::U(u64::from(read.top))),
            ("first_mip", Value::U(u64::from(read.first_mip))),
            ("last_mip", Value::U(u64::from(read.last_mip))),
            ("units_missing", Value::U(missing.missed.len() as u64)),
            ("units_unkeyed", Value::U(missing.unkeyed as u64)),
            ("unit_first", Value::U(unit.map_or(0, |u| u64::from(u.first)))),
            ("unit_count", Value::U(unit.map_or(0, |u| u64::from(u.count)))),
            ("unit_logical_offset", Value::Hex(unit.map_or(0, |u| u.logical))),
            ("unit_size", Value::U(unit.map_or(0, |u| u.size))),
            ("listed_for_conversion", Value::Bool(listed.is_ok() && !missing.missed.is_empty())),
        ],
    )
}
