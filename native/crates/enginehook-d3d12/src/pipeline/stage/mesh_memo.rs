//! What names a mesh plan's stages: each stage's identity and the linked forms.
//!
//! A mesh whose outputs are more than D3D12 has room for is made again with the
//! ones its pixel stage reads (`translator::linked_mesh`), and the pixel stage in
//! the form that says which (`translator::linked_pixel`). Each linked form is in
//! the stage store ([`linked`]) under a key derived from the same inputs
//! ([`Inputs`]), stored like any translated stage (its immediate sampler slots
//! with it): a later run loads it instead of linking, and the pre-create list
//! ([`super::super::prepare::precreate`]) names it. That a mesh needs the link is the
//! translator's refusal, kept in the store too: a create reads it back and
//! translates nothing.
//!
//! The derived keys only name what the emitter would produce for the same
//! inputs under the same translator build (the store is kept under the stage
//! identity); they never decide which form a create takes.

use std::sync::Arc;

use enginehook_telemetry::{count, counters, timed};

use super::super::prepare::precreate::StageKey;
use super::stage_key::{host_key, source_key};
use super::stages::{self, HostStage};
use super::super::{PixelForm, ShaderBytecode, ShaderContainer, ShaderStage};
use super::translator::Stopped;

counters! {
    // A linked stage the stage store held: no link emit.
    pub MESH_LINK_STORED = "pipeline/mesh-link-stored";
    // One link emit (`link_pixel` or `link_mesh`), timed.
    pub MESH_LINK_EMIT = "pipeline/mesh-link-emit";
}

/// One stage's identity: what its emit depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::pipeline) enum StageId {
    /// A console container: its source key in the stage's own form. The card's
    /// facts are constant in a process, and every stage key made from it adds
    /// them ([`host_key`]).
    Console([u8; 32]),
    /// Host DXIL passed unchanged: the BLAKE3 of its bytes.
    Host([u8; 32]),
}

impl StageId {
    /// The identity of `shader`; `Unknown` is the create's named refusal.
    pub(in crate::pipeline) fn of(shader: &ShaderBytecode<'_>, form: PixelForm) -> Result<Self, &'static str> {
        match shader.container {
            // The limited mesh form is another program: another identity, so
            // the linked keys never mix the two.
            ShaderContainer::Console => Ok(Self::Console(source_key(shader.bytes, form.of(shader.stage)))),
            ShaderContainer::HostDxil => Ok(Self::Host(*blake3::hash(shader.bytes).as_bytes())),
            ShaderContainer::Unknown => Err("shader-container-unknown"),
        }
    }

    fn feed(&self, h: &mut blake3::Hasher) {
        let (tag, id) = match self {
            Self::Console(id) => (1u8, id),
            Self::Host(id) => (2u8, id),
        };
        h.update(&[tag]);
        h.update(id);
        self.feed_version(h);
    }

    /// The version of the program's own rows, when it has any: a linked form is
    /// named by its sources, and [`super::own_rows`] knows a source alone.
    fn feed_version(&self, h: &mut blake3::Hasher) {
        if let Self::Console(id) = self
            && let Some(version) = super::own_rows::version(id)
        {
            h.update(b"own-rows");
            h.update(&version.to_le_bytes());
        }
    }
}

/// The exact inputs of one mesh plan's stage build.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::pipeline) struct Inputs {
    pub(in crate::pipeline) mesh: StageId,
    pub(in crate::pipeline) pixel: Option<StageId>,
    /// The pixel form's inputs (force flag, quad mask, its early test).
    pub(in crate::pipeline) form: [bool; 3],
}

impl Inputs {
    pub(in crate::pipeline) fn of(
        mesh: &ShaderBytecode<'_>,
        pixel: Option<&ShaderBytecode<'_>>,
        form: PixelForm,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            mesh: StageId::of(mesh, form)?,
            pixel: pixel.map(|p| StageId::of(p, form)).transpose()?,
            form: [form.force_z_order, form.quad_mask, form.mask_early],
        })
    }

    /// The stage-store key of the console pixel's linked form (the host key
    /// of a source-only digest, so the pre-create list can keep its source);
    /// `None` when the pixel is not a console container.
    pub(in crate::pipeline) fn linked_pixel_key(&self) -> Option<StageKey> {
        let Some(pixel @ StageId::Console(id)) = self.pixel else { return None };
        let mut h = blake3::Hasher::new();
        h.update(b"enginehook-mesh-link-pixel/2");
        h.update(&id);
        pixel.feed_version(&mut h);
        Some(host_key(h.finalize().as_bytes()))
    }

    /// The stage-store key of the console mesh's linked form: the mesh
    /// source and the pixel stage whose inputs it links to.
    pub(in crate::pipeline) fn linked_mesh_key(&self) -> StageKey {
        let mut h = blake3::Hasher::new();
        h.update(b"enginehook-mesh-link-mesh/2");
        self.mesh.feed(&mut h);
        match &self.pixel {
            Some(pixel) => pixel.feed(&mut h),
            None => {
                h.update(&[0]);
            }
        }
        host_key(h.finalize().as_bytes())
    }
}

/// The linked stage `want` under `key`: from the stage store (its process
/// map or its disk store) when it holds it, else `emit`ted and kept there. Answers the bytes and the key they
/// are kept under.
pub(in crate::pipeline) fn linked(
    key: &StageKey,
    want: ShaderStage,
    emit: impl FnOnce() -> Result<HostStage, Stopped>,
) -> Result<(Arc<[u8]>, Option<StageKey>), Stopped> {
    let shaders = super::super::prepare::disk::shaders();
    if let Some(stage) = stages::stored_stage(shaders, key)
        && stage.stage == want
        && !stage.dxil.is_empty()
    {
        count!(MESH_LINK_STORED);
        // The slots the stored stage claimed, written before the pipeline
        // naming them is returned (as `translate_stage`).
        crate::descriptor::immediate::sync();
        return Ok((stage.dxil, Some(*key)));
    }
    let stage = timed!(MESH_LINK_EMIT, emit())?;
    // As a translated stage (`stages::emit_and_store`): the stage map holds
    // the linked form until the store whose writer took it has it on disk,
    // or for the process when no store took it. The next create finds it under
    // `key` and links nothing.
    let stage = stages::keep_and_store(shaders, *key, stage);
    Ok((stage.dxil, Some(*key)))
}

#[cfg(test)]
#[path = "tests/mesh_memo.rs"]
mod tests;
