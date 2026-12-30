use super::*;

#[path = "../../../../../enginehook-decompiler/tests/common/empty.rs"]
mod empty;

fn switch(name: &str) -> &'static Switch {
    SWITCHES.iter().find(|switch| switch.name == name).expect("a tuning of this name")
}

fn programs(switch: &Switch) -> Vec<[u8; 16]> {
    tuning::programs().filter(|(name, _)| *name == switch.name).map(|(_, digest)| digest).collect()
}

/// The digest of one of the tuning's programs, on a program that is not it: with
/// the tuning on it is refused for its container, with it off it is any program.
#[test]
fn the_twin_has_the_tuning_the_other_way() {
    let plain = |container: &[u8]| translator::translate(container, translator::form(ShaderStage::Compute, PixelForm::default())).unwrap();
    for switch in SWITCHES.iter() {
        // Without the other tunings of the same program.
        let digest = programs(switch).into_iter().find(|digest| tuning::programs().filter(|(_, own)| own == digest).count() == 1);
        let Some(digest) = digest else { continue };
        let container = empty::empty_compute(digest);
        let on = other(&container, &[switch], false).err().expect("the title's own form is without the tuning, so the twin is with it");
        assert_eq!(on.name, "shader-row-container", "{}", switch.name);
        let off = other(&container, &[switch], true).expect("the twin is without the tuning");
        assert_eq!(off.dxil, plain(&empty::empty_compute([7; 16])).dxil, "{}", switch.name);
    }
}

#[test]
fn a_program_has_a_twin_for_the_tunings_the_trial_names() {
    for switch in SWITCHES.iter() {
        for digest in programs(switch) {
            let found = named(&empty::empty_compute(digest), |name| name == switch.name);
            assert_eq!(found.iter().map(|one| one.name).collect::<Vec<_>>(), [switch.name]);
        }
    }
    let one = empty::empty_compute(programs(switch("sun-march"))[0]);
    assert!(named(&one, |_| false).is_empty(), "a run without a trial of it");
    assert!(named(&empty::empty_compute([7; 16]), |_| true).is_empty());
    assert!(named(b"short", |_| true).is_empty());
}

#[test]
fn tunings_the_process_has_unlike_are_not_turned_together() {
    let (on, off) = (switch("one-texel"), switch("sun-march"));
    assert!(own_of(&[on]).unwrap() && !own_of(&[off]).unwrap());
    let error = own_of(&[on, off]).expect_err("one is on and one is off");
    assert!(format!("{error:?}").contains("trial-tunings-unlike"));
}

thread_local! {
    /// The side a twin answers on a test's thread; none: the trial's.
    pub(super) static SIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` on the trial's side with the tuning (`on`) or without.
pub(crate) fn on_side<R>(on: bool, f: impl FnOnce() -> R) -> R {
    SIDE.set(Some(on));
    let answer = f();
    SIDE.set(None);
    answer
}

/// A twin of a pipeline without the tuning.
pub(crate) fn twin(host: ID3D12PipelineState) -> Twin {
    Twin { host, switch: &SWITCHES[0], own: false }
}

#[test]
fn a_graphics_plan_has_a_twin_for_the_stage_with_the_tuning() {
    use crate::pipeline::variant::masked_tests::{masked_parts, plan};
    let device = crate::texture::gpu_detile::tests::warp_device();
    let (root, _, vertex, _, _) = masked_parts(&device);
    let switch = switch("sun-march");
    let tuned = empty::empty_compute(programs(switch)[0]);
    let stages = |pixel| [host_dxil(ShaderStage::Vertex, &vertex), ShaderBytecode { stage: ShaderStage::Pixel, bytes: &tuned, container: pixel }];
    let (console, host) = (stages(ShaderContainer::Console), stages(ShaderContainer::HostDxil));
    assert!(other_stages(&plan(&root, &console, 1), |_| false).unwrap().is_none(), "a trial of something else");
    assert!(other_stages(&plan(&root, &host, 1), |name| name == switch.name).unwrap().is_none(), "no program of the title");
    // It is not that program but for its digest: with the tuning it is refused for that.
    let error = other_stages(&plan(&root, &console, 1), |name| name == switch.name).err().expect("the twin has the tuning");
    assert!(format!("{error:?}").contains("shader-row-container"), "{error:?}");
}
