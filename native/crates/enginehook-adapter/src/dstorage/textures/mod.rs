//! VINT, 2026-12-31. Streamed textures from a converted store or the
//! original archives, and what stays resident in video memory.

pub mod ahead;
pub mod block;
pub(super) mod capture;
pub(super) mod direct;
#[cfg(test)]
mod tests_direct_oracle;
pub mod engine;
pub mod finalise;
pub mod given_up;
pub mod load;
pub mod residency;
pub mod sites;
pub mod slot;
pub mod slot_view;
pub mod stream;

enginehook_telemetry::counters! {
    pub STREAM_SLOTS = "texture-stream/slots";
    pub STREAM_READY = "texture-stream/ready";
    pub STREAM_BLOCKS = "texture-stream/blocks";
    pub STREAM_READS = "texture-stream/reads";
    // The wait for the key table's lock on the streaming path.
    pub STREAM_KEYS_WAIT = "texture-stream/keys-wait";
    // Where a block's time goes, per upgrade: booking its texture, the
    // engine's own read call, naming and finding the stored units, issuing
    // their loads.
    pub STREAM_TARGET_TIME = "texture-stream/target-time";
    pub STREAM_ENGINE_TIME = "texture-stream/engine-reads-time";
    pub STREAM_FIND_TIME = "texture-stream/find-units-time";
    pub STREAM_ISSUE_TIME = "texture-stream/issue-loads-time";
    pub STREAM_LOADS = "texture-stream/loads";
    // Re-upgrades of mips already resident: no read, decode or upload.
    pub STREAM_RESIDENT = "texture-stream/resident";
    pub STREAM_REFUSED = "texture-stream/refused";
    pub STREAM_FINAL_A = "texture-stream/finalise-first";
    pub STREAM_FINAL_B = "texture-stream/finalise-prefix";
    pub STREAM_FINAL_C = "texture-stream/finalise-deep-to-prefix";
    pub STREAM_FINAL_D = "texture-stream/finalise-deep";
    pub STREAM_FINAL_EMPTY = "texture-stream/finalise-no-record";
    // Arm D on a record a later job's block already evicted (`+0x08 == 0`,
    // `+0x20 == 0`): the engine's null-descriptor view.
    pub STREAM_FINAL_EVICTED = "texture-stream/finalise-evicted";
    // Seam content/texture-residency (`residency`, `slot_view`).
    pub RESIDENCY_CREATED = "texture-residency/created";
    pub RESIDENCY_KEPT = "texture-residency/kept";
    pub RESIDENCY_EVICTED = "texture-residency/evicted";
    pub RESIDENCY_RELEASED = "texture-residency/released";
    pub RESIDENCY_VIEWS = "texture-residency/views";
    // Slot views written on an older texture of the slot: the newest one's
    // levels were still on their way.
    pub RESIDENCY_VIEWS_OLDER = "texture-residency/views-on-older";
    // Slot views left null at the end of a transition: the slot was emptied and
    // asked again since, and the levels of that ask were still on their way.
    pub RESIDENCY_VIEWS_LEFT = "texture-residency/views-left-null";
}
