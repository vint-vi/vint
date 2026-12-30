use super::refusal::refusal;
use crate::error::Result;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
};

/// A structure-to-structure copy mode this module can record.
///
/// `CLONE` and `COMPACT` are the only D3D12 copy modes that copy between two
/// acceleration-structure resources. Serialize, deserialize, tools
/// visualization decode and console-only mode words are `acceleration-copy-mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyMode {
    /// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE`.
    Clone,
    /// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT`.
    Compact,
}

impl CopyMode {
    /// Decodes a D3D12 copy mode word into a structure-to-structure mode.
    ///
    /// Any word other than `CLONE` or `COMPACT` is `acceleration-copy-mode`.
    pub fn from_d3d12(mode: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE) -> Result<Self> {
        if mode == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE {
            Ok(CopyMode::Clone)
        } else if mode == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT {
            Ok(CopyMode::Compact)
        } else {
            Err(refusal("acceleration-copy-mode"))
        }
    }

    /// The D3D12 copy mode word.
    pub const fn d3d12(self) -> D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE {
        match self {
            CopyMode::Clone => D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE,
            CopyMode::Compact => D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
        }
    }

    /// The mode's stable name, lowercase.
    pub const fn name(self) -> &'static str {
        match self {
            CopyMode::Clone => "clone",
            CopyMode::Compact => "compact",
        }
    }
}

/// Checks a structure copy before the command list is touched.
///
/// Both resources stay in `D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE`
/// and are not transitioned. A zero source or destination VA or size is
/// `acceleration-copy-buffer-null`; equal source and destination VAs are
/// `acceleration-copy-same-resource`; `COMPACT` on a source not built with
/// `ALLOW_COMPACTION` is `acceleration-copy-mode`.
///
/// The capacity a destination must hold follows the mode, because the two
/// copies write different amounts:
///
/// - `COMPACT` writes the compacted structure, and the engine allocates that
///   destination at the compacted size (`record+0x20` sized from
///   `record+0x38`), never at the prebuild max. `source_compacted` is that exact
///   answer, learned at the build's landing; a destination smaller than it is
///   `acceleration-copy-destination-small`. A source that never stated one can
///   only be sized at its prebuild max, so a shorter destination is
///   `acceleration-copy-compacted-unknown` rather than a guessed capacity.
/// - `CLONE` writes the whole source structure, so the destination must hold the
///   source's prebuild `ResultDataMaxSizeInBytes`.
pub(super) fn check_copy(
    source_va: u64,
    source_size: u64,
    source_flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    source_compacted: u64,
    destination_va: u64,
    destination_size: u64,
    mode: CopyMode,
) -> Result<()> {
    if source_va == 0 || source_size == 0 || destination_va == 0 || destination_size == 0 {
        return Err(refusal("acceleration-copy-buffer-null"));
    }
    if source_va == destination_va {
        return Err(refusal("acceleration-copy-same-resource"));
    }
    match mode {
        CopyMode::Compact => {
            if (source_flags.0 as u32
                & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION.0 as u32)
                == 0
            {
                return Err(refusal("acceleration-copy-mode"));
            }
            // The stated compacted size is the exact capacity the engine's own
            // compact destination owns (`record+0x20` at `record+0x38`), so it
            // is what the destination must hold; the prebuild max would refuse
            // that block. Without the answer the only proven capacity is the
            // prebuild max, and a destination short of it is refused by the
            // missing measurement, not by a guessed size.
            if source_compacted == 0 {
                if destination_size < source_size {
                    return Err(refusal("acceleration-copy-compacted-unknown"));
                }
            } else if destination_size < source_compacted {
                return Err(refusal("acceleration-copy-destination-small"));
            }
        }
        CopyMode::Clone => {
            if destination_size < source_size {
                return Err(refusal("acceleration-copy-destination-small"));
            }
        }
    }
    Ok(())
}

/// The bytes a copy destination must be booked with, from the live source the
/// copy reads.
///
/// A source that states its compacted size and was built with `ALLOW_COMPACTION`
/// bounds the destination at that size: it is the capacity the engine's compact
/// destination owns (`record+0x20` at `record+0x38`). Any other source bounds the
/// destination at its whole prebuild max, because a `CLONE` destination must
/// hold the entire structure and no smaller capacity is proven.
pub fn destination_capacity(
    source_size: u64,
    source_compacted: u64,
    source_flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
) -> u64 {
    let compactable = (source_flags.0 as u32
        & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION.0 as u32)
        != 0;
    if compactable && source_compacted > 0 {
        source_compacted
    } else {
        source_size
    }
}

/// Checks a copy destination's booked bytes against the live source before the
/// host resource is created.
///
/// The plan's `bytes` are the capacity the engine names for that destination; a
/// block booked shorter than [`destination_capacity`] is the same named refusal
/// the copy itself answers, decided here so nothing is booked. A `CLONE` into a
/// destination that only holds the compacted size passes this booking check and
/// is still refused by [`check_copy`] at record time: this rule sizes the block
/// from the source, and the mode's own capacity is the copy's own check.
pub fn check_copy_destination(
    plan_bytes: u64,
    source_size: u64,
    source_compacted: u64,
    source_flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
) -> std::result::Result<(), &'static str> {
    if plan_bytes < destination_capacity(source_size, source_compacted, source_flags) {
        return Err("acceleration-copy-destination-small");
    }
    Ok(())
}
