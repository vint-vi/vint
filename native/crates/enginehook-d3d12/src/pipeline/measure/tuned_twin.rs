//! Measuring build only: the programs of a tuning made in both forms, so that
//! a run's trial can turn it frame by frame (`benchmark --ab sun-march`).
//!
//! A tuning is settled when its program is translated, so without this its two
//! forms need two flights, which differ by more than it saves. Every tuning of
//! [`enginehook_shader_tuning`] is a switch under its own name. In a run whose
//! trial names some, a create of one of their programs makes a second host
//! pipeline from the same containers, state and root signature with those tunings
//! the other way, and a bind asks the trial which of the two it takes
//! ([`PipelineObject::turned`]). The second one is this run's alone: no stage of it is
//! stored and no list of the next run has it. A graphics one is made from host stages
//! by the way every graphics pipeline takes, so the process's book holds it, under
//! a name of its own.
//!
//! Two forms of a graphics pipeline are not turned: its variant for a partial quad
//! mask, which keeps the title's form, and a mesh pipeline, whose stages are
//! translated as a pair: its create says so ([`of_graphics`]).

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use enginehook_shader_tuning as tuning;
use enginehook_telemetry::ab::{self, Site};

use enginehook_decompiler::engine::Form;

use super::super::stage::stages::HostStage;
use super::super::stage::{savings, translate, translator};
use super::super::*;

/// A tuning as a switch of the trial.
struct Switch {
    name: &'static str,
    /// Where nothing is asked ([`tuning::choices`]).
    line: bool,
    site: Site,
}

/// Every tuning, so that a bind asks its own switch and looks for no name.
static SWITCHES: LazyLock<Vec<Switch>> =
    LazyLock::new(|| tuning::choices().map(|(name, line)| Switch { name, line, site: Site::new(name) }).collect());

/// The second pipeline of a program that has a tuning the trial names.
pub(crate) struct Twin {
    host: ID3D12PipelineState,
    /// The first of them; the trial turns them together.
    switch: &'static Switch,
    /// How the title's own pipeline has the tunings; the twin has them the other way.
    own: bool,
}

impl Switch {
    /// How this process has the tuning: as the settings file says, else its line.
    fn own(&self) -> bool {
        savings::tuning(self.name).unwrap_or(self.line)
    }

    fn has(&self, container: &[u8]) -> bool {
        container.get(4..20).is_some_and(|own| tuning::programs().any(|(name, digest)| name == self.name && digest == own))
    }
}

/// The tunings of the program of `container` that the trial `names`.
fn named(container: &[u8], names: impl Fn(&str) -> bool) -> Vec<&'static Switch> {
    SWITCHES.iter().filter(|switch| names(switch.name) && switch.has(container)).collect()
}

/// How the process has all of `switches`; refused when it has them unlike: the
/// title's own pipeline would then be neither side of the trial.
fn own_of(switches: &[&'static Switch]) -> Result<bool> {
    let own = switches[0].own();
    match switches.iter().all(|switch| switch.own() == own) {
        true => Ok(own),
        false => Err(Error::Unsupported { step: Step::Pipeline, shape: "trial-tunings-unlike" }),
    }
}

/// The twin of the compute pipeline of `plan`; `None` in a run whose trial names
/// no tuning, and for every program without one it names.
pub(crate) fn of(device: &ID3D12Device, plan: &ComputePipelinePlan<'_>) -> Result<Option<Twin>> {
    if ab::trial().is_none() || !plan.stage.needs_translation() {
        return Ok(None);
    }
    let switches = named(plan.stage.bytes, ab::names);
    let Some(&switch) = switches.first() else { return Ok(None) };
    let own = own_of(&switches)?;
    let stage = other(plan.stage.bytes, &switches, own).map_err(untranslated)?;
    crate::descriptor::immediate::sync();
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: as `Pipeline::build_compute`: the plan's live root signature,
        // copied as a raw pointer for the host call alone.
        pRootSignature: unsafe { std::mem::transmute_copy(plan.root_signature.raw()) },
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: stage.dxil.as_ptr().cast(), BytecodeLength: stage.dxil.len() },
        NodeMask: plan.node_mask,
        CachedPSO: D3D12_CACHED_PIPELINE_STATE::default(),
        Flags: plan.flags,
    };
    // SAFETY: the bytecode and the root signature outlive the call.
    let host = unsafe { device.CreateComputePipelineState(&desc) }.map_err(|error| Error::Hr { step: Step::Pipeline, code: error.code() })?;
    let tunings = switches.iter().map(|switch| switch.name).collect::<Vec<_>>().join("+");
    tracing::info!(%tunings, on = !own, bytes = stage.dxil.len(), "trial: a program's second form is made");
    Ok(Some(Twin { host, switch, own }))
}

/// [`of`] for the graphics pipeline of `plan`.
pub(crate) fn of_graphics(device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>) -> Result<Option<Twin>> {
    if ab::trial().is_none() {
        return Ok(None);
    }
    let Some((stages, switches, own)) = other_stages(plan, ab::names)? else { return Ok(None) };
    let (switch, tunings) = (switches[0], switches.iter().map(|switch| switch.name).collect::<Vec<_>>().join("+"));
    if plan.stages.iter().any(|stage| stage.stage == ShaderStage::Mesh) {
        // Else the trial would find no difference where it never looked.
        tracing::error!(%tunings, "trial: a mesh pipeline has no second form and is not turned");
        return Ok(None);
    }
    crate::descriptor::immediate::sync();
    let host = |(stage, made): (&ShaderBytecode<'_>, &Option<HostStage>)| made.as_ref().map(|made| (stage.stage, made.dxil.clone()));
    let made: Vec<_> = plan.stages.iter().zip(&stages).map(host).collect();
    let stages: Vec<_> = plan.stages.iter().zip(&made).map(|(own, made)| made.as_ref().map_or(*own, |(stage, bytes)| host_dxil(*stage, bytes))).collect();
    let host = Pipeline::create_graphics(device, &GraphicsPipelinePlan { stages: &stages, ..*plan })?.pso;
    tracing::info!(%tunings, on = !own, "trial: a graphics pipeline's second form is made");
    Ok(Some(Twin { host, switch, own }))
}

fn host_dxil(stage: ShaderStage, bytes: &[u8]) -> ShaderBytecode<'_> {
    ShaderBytecode { stage, bytes, container: ShaderContainer::HostDxil }
}

/// The stages of a graphics plan with the tunings that the trial `names` the other
/// way, in plan order, the tunings, and how the process has them. A stage without
/// one is `None`: the twin has the title's own.
type Others = (Vec<Option<HostStage>>, Vec<&'static Switch>, bool);

fn other_stages(plan: &GraphicsPipelinePlan<'_>, names: impl Fn(&str) -> bool) -> Result<Option<Others>> {
    let of = |stage: &ShaderBytecode<'_>| if stage.needs_translation() { named(stage.bytes, &names) } else { vec![] };
    let each: Vec<_> = plan.stages.iter().map(of).collect();
    let switches: Vec<_> = SWITCHES.iter().filter(|switch| each.iter().flatten().any(|own| own.name == switch.name)).collect();
    if switches.is_empty() {
        return Ok(None);
    }
    let own = own_of(&switches)?;
    let mut stages = vec![];
    for (stage, switches) in plan.stages.iter().zip(&each) {
        stages.push(match switches[..] {
            [] => None,
            _ => Some(other_as(stage.bytes, translator::form(stage.stage, plan.pixel), switches, own).map_err(untranslated)?),
        });
    }
    Ok(Some((stages, switches, own)))
}

#[cold]
fn untranslated(stopped: translator::Stopped) -> Error {
    tracing::error!(shape = stopped.name, why = %stopped.why, "pipeline: the second form of a tuned program is not translated");
    Error::Unsupported { step: Step::Pipeline, shape: stopped.name }
}

/// The host stage of the compute program `container` with `switches` the other way than `own`.
fn other(container: &[u8], switches: &[&'static Switch], own: bool) -> std::result::Result<HostStage, translator::Stopped> {
    other_as(container, translator::form(ShaderStage::Compute, PixelForm::default()), switches, own)
}

fn other_as(container: &[u8], form: Form<'_>, switches: &[&'static Switch], own: bool) -> std::result::Result<HostStage, translator::Stopped> {
    let asked = |name: &str| if switches.iter().any(|switch| switch.name == name) { Some(!own) } else { savings::tuning(name) };
    translator::translate_asked(translator::card(translate::host_device()), container, form, &asked)
}

impl Twin {
    /// Whether the frame's side of the trial has the tuning.
    #[inline]
    fn side(&self) -> bool {
        #[cfg(test)]
        if let Some(side) = tests::SIDE.get() {
            return side;
        }
        self.switch.site.on(self.own)
    }

    /// The twin while the trial's side now is not the title's own form.
    #[inline]
    pub(crate) fn now(&self) -> Option<&ID3D12PipelineState> {
        static BOUND: AtomicBool = AtomicBool::new(false);
        if self.side() == self.own {
            return None;
        }
        if !BOUND.load(Relaxed) && !BOUND.swap(true, Relaxed) {
            tracing::info!(tuning = self.switch.name, on = !self.own, "trial: a second form is bound for the first time");
        }
        Some(&self.host)
    }
}

#[cfg(test)]
#[path = "tests/tuned_twin.rs"]
pub(crate) mod tests;
