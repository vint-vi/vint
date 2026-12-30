//! What names each stage of a create: taken once, before anything is read.
//!
//! A console stage's identity is its source key ([`super::super::stage_key`]), a host
//! DXIL stage's the BLAKE3 of its bytes. The recipe of the create
//! ([`super::recipe`]) is made of them, and the build looks each stage up by
//! the same identity, so a container is hashed once per create.

use enginehook_telemetry::{count, counters};

use super::super::stage::mesh_memo::StageId;
use super::super::prepare::precreate::StageKey;
use super::super::{PixelForm, ShaderBytecode};

counters! {
    // Stage bytes hashed to name a create's stages, once per create.
    pub STAGE_HASHED_BYTES = "pipeline/stage-hashed-bytes";
}

/// Most stages a plan names: one per stage kind (`check` refuses a duplicate).
pub(in crate::pipeline) const MAX_STAGES: usize = 7;

/// Each plan stage's identity ([`StageId`]), plan order, taken once per
/// create. A console stage's identity is its translation key (inside the
/// pixel scope for the pixel stage), the stage-store key the build looks
/// the stage up by ([`super::super::stage::translate::translate_stage_at`]); a host-DXIL
/// stage's is the BLAKE3 of its bytes. A stage whose container kind the seam
/// did not record has none (the create refuses it by name).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct Ids([Option<StageId>; MAX_STAGES]);

impl Ids {
    /// The identities of `stages` in `form`, on this thread.
    pub(in crate::pipeline) fn of(stages: &[ShaderBytecode<'_>], form: PixelForm) -> Self {
        let mut ids = [None; MAX_STAGES];
        for (slot, shader) in ids.iter_mut().zip(stages) {
            count!(STAGE_HASHED_BYTES, shader.bytes.len() as u64);
            *slot = StageId::of(shader, form).ok();
        }
        Self(ids)
    }

    /// The identity of plan stage `index`.
    pub(in crate::pipeline) fn get(&self, index: usize) -> Option<StageId> {
        self.0.get(index).copied().flatten()
    }

    /// The stage-store key of plan stage `index` when it is a console
    /// container: its translation key, the identity's source key under this
    /// host's settings (`stage_key::host_key`, 32 bytes hashed; the container is
    /// not hashed again).
    pub(in crate::pipeline) fn console(&self, index: usize) -> Option<StageKey> {
        match self.get(index)? {
            StageId::Console(source) => Some(crate::pipeline::stage::stage_key::host_key(&source)),
            StageId::Host(_) => None,
        }
    }
}

/// The stage-store key the build translates plan stage `index` under:
/// the identity [`Ids::of`] took for it. A console stage always has one (the
/// ids come from the same stages); a mismatch is a caller error, refused by
/// name.
pub(in crate::pipeline) fn console_key(ids: &Ids, index: usize) -> crate::error::Result<StageKey> {
    ids.console(index).ok_or(crate::error::Error::Unsupported {
        step: crate::error::Step::Pipeline,
        shape: "shader-stage-identity-missing",
    })
}

#[cfg(test)]
#[path = "tests/ids.rs"]
mod tests;
