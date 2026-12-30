//! The inputs of a mesh build and the store keys derived from them.

use std::sync::Arc;

use crate::pipeline::MeshStages;
use super::*;

fn console(stage: ShaderStage, bytes: &[u8]) -> ShaderBytecode<'_> {
    ShaderBytecode { stage, container: ShaderContainer::Console, bytes }
}

fn host(stage: ShaderStage, bytes: &[u8]) -> ShaderBytecode<'_> {
    ShaderBytecode { stage, container: ShaderContainer::HostDxil, bytes }
}

#[test]
fn the_key_is_every_input_and_nothing_else() {
    let (ms, ps, other) = (&[1u8, 2, 3][..], &[4u8, 5][..], &[4u8, 6][..]);
    let form = PixelForm::default();
    let base = Inputs::of(&console(ShaderStage::Mesh, ms), Some(&console(ShaderStage::Pixel, ps)), form).unwrap();
    // Same inputs, same key (a later create of the same stages hits).
    assert_eq!(base, Inputs::of(&console(ShaderStage::Mesh, ms), Some(&console(ShaderStage::Pixel, ps)), form).unwrap());
    // Each input changes it.
    let pixel_bytes = Inputs::of(&console(ShaderStage::Mesh, ms), Some(&console(ShaderStage::Pixel, other)), form).unwrap();
    let no_pixel = Inputs::of(&console(ShaderStage::Mesh, ms), None, form).unwrap();
    let host_pixel = Inputs::of(&console(ShaderStage::Mesh, ms), Some(&host(ShaderStage::Pixel, ps)), form).unwrap();
    let masked = PixelForm { quad_mask: true, ..form };
    let masked_form = Inputs::of(&console(ShaderStage::Mesh, ms), Some(&console(ShaderStage::Pixel, ps)), masked).unwrap();
    let early = PixelForm { mask_early: true, ..masked };
    let early_form = Inputs::of(&console(ShaderStage::Mesh, ms), Some(&console(ShaderStage::Pixel, ps)), early).unwrap();
    let forced = PixelForm { force_z_order: true, ..form };
    let forced_form = Inputs::of(&console(ShaderStage::Mesh, ms), Some(&console(ShaderStage::Pixel, ps)), forced).unwrap();
    let host_mesh = Inputs::of(&host(ShaderStage::Mesh, ms), Some(&console(ShaderStage::Pixel, ps)), form).unwrap();
    let all = [base, pixel_bytes, no_pixel, host_pixel, masked_form, early_form, forced_form, host_mesh];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a, b);
        }
    }
    // The pixel form reaches the pixel identity (the translation key is
    // taken inside its scope), never the mesh one.
    assert_eq!(base.mesh, masked_form.mesh);
    assert_ne!(base.pixel, masked_form.pixel);
    assert_ne!(early_form.linked_pixel_key(), masked_form.linked_pixel_key());
    assert_ne!(early_form.linked_mesh_key(), masked_form.linked_mesh_key());
    // An unknown container is the create's named refusal.
    let unknown = ShaderBytecode { stage: ShaderStage::Mesh, container: ShaderContainer::Unknown, bytes: ms };
    assert_eq!(Inputs::of(&unknown, None, form).unwrap_err(), "shader-container-unknown");
}

#[test]
fn the_linked_keys_follow_the_inputs() {
    let form = PixelForm::default();
    let ms = console(ShaderStage::Mesh, &[1, 2, 3]);
    let a = Inputs::of(&ms, Some(&console(ShaderStage::Pixel, &[4])), form).unwrap();
    let b = Inputs::of(&ms, Some(&console(ShaderStage::Pixel, &[5])), form).unwrap();
    let none = Inputs::of(&ms, None, form).unwrap();
    let hosted = Inputs::of(&ms, Some(&host(ShaderStage::Pixel, &[4])), form).unwrap();
    // Deterministic across calls (and runs: no process state goes in).
    assert_eq!(a.linked_mesh_key(), Inputs::of(&ms, Some(&console(ShaderStage::Pixel, &[4])), form).unwrap().linked_mesh_key());
    // The linked mesh depends on the pixel it links to.
    let keys = [a.linked_mesh_key(), b.linked_mesh_key(), none.linked_mesh_key(), hosted.linked_mesh_key()];
    for (i, k) in keys.iter().enumerate() {
        for l in &keys[i + 1..] {
            assert_ne!(k, l);
        }
    }
    // Only a console pixel has a linked form; it is never the plain
    // translation key (the stage store keeps both).
    assert!(none.linked_pixel_key().is_none() && hosted.linked_pixel_key().is_none());
    let linked = a.linked_pixel_key().unwrap();
    assert_ne!(Some(StageId::Console(linked)), a.pixel);
    assert_ne!(linked, a.linked_mesh_key());
}

#[test]
fn a_final_host_dxil_build_is_the_plans_own_bytes() {
    let (ms, ps) = (vec![0xA1u8; 24], vec![0xB2u8; 12]);
    let stages = [host(ShaderStage::Mesh, &ms), host(ShaderStage::Pixel, &ps)];
    let built = MeshStages::build(&stages, PixelForm::default(), &crate::pipeline::make::ids::Ids::of(&stages, PixelForm::default())).unwrap();
    assert_eq!((built.mesh().as_ptr(), built.pixel().map(<[u8]>::as_ptr)), (ms.as_ptr(), Some(ps.as_ptr())), "nothing is copied");
    assert_eq!(built.keys(), [None, None], "plan bytes are not in the stage store: not listed");
}

/// A linked stage is the stage store's as soon as it is emitted: the next
/// create that asks for it under the same key
/// takes the very bytes and links nothing, store or no store on disk.
#[test]
fn a_linked_stage_is_found_again_without_a_second_link() {
    let key = [0xC4u8; 32];
    let emitted = || Ok(HostStage { stage: ShaderStage::Mesh, dxil: Arc::from([0x4C; 64]), samplers: Arc::from([]) });
    let (first, first_key) = linked(&key, ShaderStage::Mesh, emitted).unwrap();
    assert_eq!(first_key, Some(key));
    let held = stages::stored_stage(None, &key).expect("kept without a store too");
    assert!(Arc::ptr_eq(&held.dxil, &first));
    let (again, again_key) = linked(&key, ShaderStage::Mesh, || panic!("linked a second time")).unwrap();
    assert!(Arc::ptr_eq(&again, &first));
    assert_eq!(again_key, Some(key));
}
