//! `RehydrateRaytracingAccelerationStructureBatched2X`: the title's
//! stream-in BLASes, built natively from the geometry inputs each entry
//! carries.
//!
//! - **Object**: one GPU-only BLAS per entry at its `Dest`, the native
//!   structure booked at the slot's destination store
//!   ([`super::rehydrate_dest`]), checked here against the prebuild it was
//!   sized by, asked again only for other inputs
//!   (`xdxr-rehydrate-dest-unbooked`, `xdxr-rehydrate-dest-capacity`); build scratch
//!   (the title passes none) from the scratch blocks of the console allocator
//!   the list records into, `align256(native prebuild scratch)` per entry;
//!   the packed console bytes are never read.
//! - **Completion**: the decode pass and the builds are recorded on the title's
//!   list.
//! - **Retirement**: the scratch with the allocator's reset (after the
//!   engine's fence passed the list); past 40 MiB the same list writes it
//!   again behind a barrier (`ConsoleAllocator::start_again`).
//! - **Failure**: [`decode::rehydrate_entry`]'s refusals and the ones below.
//!   `xdxr-rehydrate-dest-in-place` remains for a destination equal to the
//!   packed source (the store row not installed).

use super::*;

pub const REHYDRATE_COUNT: Refusal = Refusal::new("xdxr-rehydrate-count");
pub const REHYDRATE_NULL: Refusal = Refusal::new("xdxr-rehydrate-null-descs");
pub const REHYDRATE_LEVEL: Refusal = Refusal::new("xdxr-rehydrate-level");
pub const REHYDRATE_UPDATE: Refusal = Refusal::new("xdxr-rehydrate-update");
/// The allocator refused the scratch (detail: `allocator-output-create`, ...).
pub const REHYDRATE_SCRATCH_RESERVE: Refusal = Refusal::new("xdxr-rehydrate-scratch-reserve");

/// `HRESULT RehydrateRaytracingAccelerationStructureBatched2X(list, count, descs, headers)`:
/// answers `S_OK`. `headers` (CPU pointers to the packed console headers) is
/// never read.
///
/// # Safety
/// The title's arguments: `list` its console list, `descs` `count` 48-byte
/// entries whose inputs name their prebuild record's geometry records.
pub unsafe fn rehydrate_batched(list: This, count: u32, descs: *const u8) -> i32 {
    count!(REHYDRATE_REQUESTS);
    enginehook_telemetry::timed!(REHYDRATE_TIME);
    // SAFETY: forwarded.
    match unsafe { try_rehydrate(list, count, descs) } {
        Ok(()) => {
            count!(REHYDRATE_APPLIED);
            0
        }
        Err(refused) => stop_detail::stop("rehydrate", count, &refused),
    }
}

/// One entry's inputs as a level and flags, refused by name unless it is what
/// the engine writes: a BLAS (`xdxr-rehydrate-level`) built, not updated
/// (`xdxr-rehydrate-update`).
pub fn rehydrate_level(inputs: &[u8; INPUTS_BYTES]) -> Result<(Level, u32), Refusal> {
    let (level, flags) = decode::inputs(inputs)?;
    if matches!(level, Level::Top { .. }) {
        return Err(REHYDRATE_LEVEL);
    }
    if flags & enginehook_contract::accel::ACCEL_FLAG_PERFORM_UPDATE != 0 {
        return Err(REHYDRATE_UPDATE);
    }
    Ok((level, flags))
}

/// The scratch bytes one entry reserves: its native prebuild scratch,
/// 256-aligned, at least one alignment unit.
pub fn scratch_bytes(prebuild_scratch: u64) -> u64 {
    prebuild_scratch.max(1).next_multiple_of(enginehook_d3d12::acceleration::AS_ALIGNMENT)
}

unsafe fn try_rehydrate(list: This, count: u32, descs: *const u8) -> Result<(), Refused> {
    if count > MAX_BATCH {
        return Err(Refused::plain(REHYDRATE_COUNT));
    }
    if count == 0 {
        return Ok(());
    }
    if descs.is_null() {
        return Err(Refused::plain(REHYDRATE_NULL));
    }
    let (native, allocator, recording) =
        enginehook_d3d12::console::list::raytracing_recording(list).map_err(|name| Refused::named(LIST, name))?;
    let mut place = AllocatorPlace(allocator, recording);
    let plain = Refused::plain;
    SCRATCH.with_borrow_mut(|scratch| {
        let Scratch { geometries, entries, descs: native_descs, decoder, .. } = scratch;
        geometries.clear();
        entries.clear();
        // Decode every entry before anything is recorded.
        for i in 0..count as usize {
            // SAFETY: the title's entry `i`.
            let raw = unsafe {
                &*(descs.add(i * decode::REHYDRATE_DESC_BYTES)
                    as *const [u8; decode::REHYDRATE_DESC_BYTES])
            };
            let entry = decode::rehydrate_entry(raw).inspect_err(|refusal| {
                let word = |at: usize| u64::from_le_bytes(raw[at..at + 8].try_into().expect("8"));
                tracing::error!(
                    refusal = refusal.name(),
                    entry = i,
                    count,
                    dest = %format_args!("{:#x}", word(0)),
                    source = %format_args!("{:#x}", word(0x20)),
                    scratch = %format_args!("{:#x}", word(0x28)),
                    "STRICT STOP detail: rehydrate entry refused"
                );
            });
            let entry = entry.map_err(plain)?;
            let (level, flags) = rehydrate_level(&entry.inputs).map_err(plain)?;
            let start = geometries.len();
            if let Level::Bottom { records, count } = level {
                // SAFETY: the entry's own records.
                unsafe {
                    read_geometries(records, count, geometries, Export::Build, raw.as_ptr() as u64 + 8)
                        .map_err(plain)?
                };
            }
            let entry = decode::Entry {
                dest: entry.dest,
                source: 0,
                scratch: 0,
                inputs: entry.inputs,
                postbuild: None,
            };
            let question = super::rehydrate_dest::question(&geometries[start..], flags);
            entries.push(Planned { entry, level, flags, start, compacted_size: None, result: 0, question });
        }
        let device = device().map_err(plain)?;
        // The injected decode and builds, timed on the GPU in the measuring
        // build only (`gpu_time`).
        let kind = enginehook_d3d12::console::list::TimeOther::AccelBuild(enginehook_d3d12::measure::gpu_time::SpanKind::AccelRehydrate);
        enginehook_d3d12::console::list::time_other(list, native, kind);
        let _event = enginehook_d3d12::measure::gpu_events::own::scope(native, &enginehook_d3d12::measure::gpu_events::own::STORED_STRUCTURES);
        let span = enginehook_d3d12::measure::gpu_time::span_begin(native, enginehook_d3d12::measure::gpu_time::SpanKind::AccelRehydrate);
        allocator.start_again(recording, native);
        let (positions, indices) = decoder
            .record(device, native, geometries, &mut place)
            .map_err(|e| plain(backend(e)))?;
        if positions + indices > 0 {
            // The decode bound its own compute state on the title's list.
            enginehook_d3d12::console::list::own_compute_recorded(list).map_err(|name| Refused::named(LIST, name))?;
            count!(DECODED_POSITIONS, positions);
            count!(DECODED_INDICES, indices);
        }
        for (i, planned) in entries.iter().enumerate() {
            let inputs = plan_inputs(planned.level, geometries, planned.start);
            let booked = crate::bvh_memory::rehydrated_bytes(planned.entry.dest).map_err(|refusal| {
                Refused::named(super::rehydrate_dest::DEST_UNBOOKED, refusal.name()).at(i, planned)
            })?;
            let kept = crate::bvh_memory::rehydrated_answer(planned.entry.dest);
            let answer = match kept.filter(|kept| kept.question == planned.question) {
                Some(kept) => kept.needs,
                None => {
                    count!(super::REHYDRATE_ASKED_AGAIN);
                    let answer =
                        native_descs.prebuild(device, &inputs, planned.flags).map_err(|e| plain(backend(e)).at(i, planned))?;
                    crate::bvh_memory::Needs { result: answer.result, scratch: answer.scratch }
                }
            };
            let fits = super::rehydrate_dest::dest_fits(booked, answer.result);
            fits.map_err(|refusal| plain(refusal).at(i, planned)).inspect_err(|_| {
                tracing::error!(
                    entry = i,
                    count,
                    dest = %format_args!("{:#x}", planned.entry.dest),
                    booked,
                    result_bytes = answer.result,
                    "STRICT STOP detail: rehydrate destination smaller than its prebuild"
                );
            })?;
            let reserved = allocator
                .reserve_scratch(
                    recording,
                    scratch_bytes(answer.scratch),
                    enginehook_d3d12::acceleration::AS_ALIGNMENT,
                )
                .map_err(|name| Refused::named(REHYDRATE_SCRATCH_RESERVE, name).at(i, planned))?;
            let build = AccelBuild {
                dest: planned.entry.dest,
                inputs,
                flags: planned.flags,
                source: 0,
                scratch: reserved.gpu_va,
                compacted_size: None,
            };
            native_descs
                .record_build_placed(native, &build, &mut place)
                .map_err(|e| {
                    // The entry as it was recorded: with the scratch this
                    // export reserved for it.
                    let entry = decode::Entry { scratch: build.scratch, ..planned.entry };
                    plain(backend(e)).at(i, &Planned { entry, ..*planned })
                })
                .inspect_err(|refused| {
                    tracing::error!(
                        refusal = refused.refusal.name(),
                        entry = i,
                        count,
                        dest = %format_args!("{:#x}", build.dest),
                        result_bytes = answer.result,
                        scratch = %format_args!("{:#x}", build.scratch),
                        "STRICT STOP detail: rehydrate build refused at record"
                    );
                })?;
            count!(super::REHYDRATE_BLAS, answer.result);
            // A rehydrated structure is not updatable (flags 0x14): the
            // destination names no kept indices any more.
            super::static_indices::gone(build.dest).map_err(|refusal| plain(refusal).at(i, planned))?;
        }
        // No barrier here; `start_again` records its own when the scratch comes
        // round.
        decoder.finish(native);
        span.end(native);
        Ok(())
    })
}

#[cfg(test)]
pub(super) unsafe fn try_rehydrate_for_test(
    list: This,
    count: u32,
    descs: *const u8,
) -> Result<(), (Refusal, &'static str)> {
    // SAFETY: forwarded.
    unsafe { try_rehydrate(list, count, descs) }.map_err(|refused| (refused.refusal, refused.detail))
}
