//! The identities a create takes of its stages.

use crate::pipeline::{ShaderContainer, ShaderStage};
use super::*;

fn host(stage: ShaderStage, bytes: &[u8]) -> ShaderBytecode<'_> {
    ShaderBytecode { stage, container: ShaderContainer::HostDxil, bytes }
}

fn console(stage: ShaderStage, bytes: &[u8]) -> ShaderBytecode<'_> {
    ShaderBytecode { stage, container: ShaderContainer::Console, bytes }
}

/// The identities are the stage-store keys the build translates under: a console stage's stage key (in the
/// create's pixel form for the pixel stage only), a host stage's BLAKE3, so the
/// build hashes nothing again and still looks up the same stage.
#[test]
fn the_ids_are_the_keys_the_build_takes() {
    let (vs, ps, dxil) = (vec![0x11u8; 3900], vec![0x22u8; 3800], vec![0x33u8; 64]);
    let stages = [console(ShaderStage::Vertex, &vs), console(ShaderStage::Pixel, &ps), host(ShaderStage::Geometry, &dxil)];
    let forms = [
        PixelForm::default(),
        PixelForm { force_z_order: true, ..Default::default() },
        PixelForm { quad_mask: true, ..Default::default() },
        PixelForm { quad_mask: true, mask_early: true, ..Default::default() },
    ];
    let mut pixel_keys = Vec::new();
    for form in forms {
        let ids = Ids::of(&stages, form);
        assert_eq!(ids.console(0), Some(crate::pipeline::stage::stage_key::stage_key(&vs, PixelForm::PLAIN)), "vertex: no pixel form");
        let pixel = crate::pipeline::stage::stage_key::stage_key(&ps, form);
        assert_eq!(ids.console(1), Some(pixel), "pixel: its form");
        assert_eq!(ids.get(2), Some(StageId::Host(*blake3::hash(&dxil).as_bytes())));
        assert_eq!(ids.console(2), None, "host DXIL is never translated");
        assert_eq!((ids.get(3), ids.console(MAX_STAGES)), (None, None));
        for (index, shader) in stages.iter().enumerate() {
            assert_eq!(ids.get(index), StageId::of(shader, form).ok());
        }
        pixel_keys.push(pixel);
    }
    pixel_keys.dedup();
    assert_eq!(pixel_keys.len(), forms.len(), "each pixel form is its own key");
    let unknown = [ShaderBytecode { stage: ShaderStage::Vertex, container: ShaderContainer::Unknown, bytes: &vs }];
    assert_eq!(Ids::of(&unknown, PixelForm::default()).get(0), None);
}

/// A console stage translated under a taken key answers what the create
/// that hashes the container itself answers; a console stage with no
/// identity is refused by name, never translated under a guessed key.
#[test]
fn a_taken_key_translates_as_the_hashed_one() {
    let bytes = vec![0x5Au8; 256];
    let stages = [console(ShaderStage::Vertex, &bytes)];
    let form = PixelForm::default();
    let shape = |r: crate::error::Result<_>| match r {
        Ok(_) => "built",
        Err(crate::error::Error::Unsupported { shape, .. }) => shape,
        Err(_) => "other",
    };
    let ids = Ids::of(&stages, form);
    let taken = shape(crate::pipeline::stage::translate::TranslatedStages::build(&stages, form, &ids).map(drop));
    let hashed = shape(crate::pipeline::stage::translate::translate_stage_keyed(ShaderStage::Vertex, &bytes, form).map(drop));
    assert_eq!(taken, hashed);
    assert_eq!(taken, "shader-read-container");
    let none = shape(crate::pipeline::stage::translate::TranslatedStages::build(&stages, form, &Ids::default()).map(drop));
    assert_eq!(none, "shader-stage-identity-missing");
}
