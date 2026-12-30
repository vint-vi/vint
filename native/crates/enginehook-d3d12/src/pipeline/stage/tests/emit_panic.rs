//! The translator's panic scope: the error, its shape, and the log line that
//! names the shader.

use super::*;

/// Runs `f` on a thread of its own: a caught panic spends the thread.
fn alone<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| scope.spawn(f).join().unwrap())
}

#[test]
fn a_translator_panic_is_a_refusal() {
    let error = alone(|| scope::<()>("translate", &[0xab; 32], 77, || panic!("no lowering for {}", 5)).unwrap_err());
    assert!(is_panic(&error));
    assert_eq!((error.name, &error.why[..]), (PANICKED_SHAPE, "no lowering for 5"));
    assert!(!crate::pipeline::prepare::precompile::persistent(&error), "a crash is never stored as the program's refusal");
}

#[test]
fn the_report_names_the_shader() {
    let text = line("translate", &[0xab; 32], 77, "no lowering for 5");
    for part in [PANICKED_SHAPE, &format!("shader_key={}", "ab".repeat(32)), "container_bytes=77", "no lowering for 5"] {
        assert!(text.contains(part), "{part} in {text}");
    }
}

#[test]
fn an_answer_passes_and_a_named_stop_is_not_caught() {
    assert_eq!(scope("translate", &[0; 32], 0, || Ok(7)).unwrap(), 7);
    let refused = scope::<()>("translate", &[0; 32], 0, || Err(Stopped { name: "own", why: String::new() })).unwrap_err();
    assert_eq!(refused.name, "own");
    let stopped = alone(|| std::panic::catch_unwind(|| scope::<()>("translate", &[0; 32], 0, || panic!("STRICT STOP seam: x"))).is_err());
    assert!(stopped);
}

#[test]
fn a_thread_whose_translation_panicked_translates_nothing_more() {
    alone(|| {
        assert!(!spent());
        scope::<()>("translate", &[1; 32], 0, || panic!("no lowering")).unwrap_err();
        assert!(spent());
        let next = scope::<()>("translate", &[2; 32], 0, || unreachable!("the translator runs on a spent thread"));
        assert!(is_panic(&next.unwrap_err()));
    });
    // Another thread is not touched.
    alone(|| assert_eq!(scope("translate", &[2; 32], 0, || Ok(7)).unwrap(), 7));
}

#[test]
fn a_panic_in_a_pixel_link_is_refused_too() {
    use crate::pipeline::stage::translate::StageBytes;
    use crate::pipeline::{PixelForm, ShaderBytecode, ShaderContainer, ShaderStage};
    alone(|| {
        let form = PixelForm { force_z_order: true, quad_mask: true, mask_early: false, mesh_limit: false, mask_row: None };
        // Not a container the title ships; its key is its own.
        let bytes = *b"DXBC a pixel stage whose link panics";
        let linked = crate::pipeline::stage::stage_key::stage_key(&bytes, form);
        injected::watch(linked, true);
        let stage = ShaderBytecode { stage: ShaderStage::Pixel, bytes: &bytes, container: ShaderContainer::Console };
        assert!(StageBytes::pixel(stage, true, form).is_err());
        assert_eq!(injected::threads(&linked).len(), 1, "the link reached the translator");
    });
}
