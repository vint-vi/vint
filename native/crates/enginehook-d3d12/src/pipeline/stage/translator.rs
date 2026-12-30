//! The one place that calls the shader translator
//! ([`enginehook_decompiler::engine`]): a console container and the form asked
//! for in, the stage the store keeps out. Between its last pass and its writer
//! a few programs are tuned ([`enginehook_shader_tuning`]).
//!
//! The translator keeps nothing between two calls; what it needs of this
//! process is given here: the card the stages run on, the book of the sampler
//! heap, and the memory a thread lends it.

use std::cell::Cell;
use std::sync::{Arc, Mutex, PoisonError};

use enginehook_decompiler::clean::{Border, Clean, Filter, Fold, Sampler, Test, Wrap};
use enginehook_decompiler::effects::Effects;
use enginehook_decompiler::engine::{self, Behind, Card, Driver, Form, Kind, MeshForm, QuadMask, Request};
use enginehook_decompiler::write::dxil::Writer;
use enginehook_shader_tuning as tuning;

use super::stage_key::{left_out, source_key};
use super::stages::{HostStage, ImmediateSlot};
use super::translate::Device;
use super::super::{PixelForm, ShaderStage};
use crate::descriptor::immediate::slots::{self, IMMEDIATE_SAMPLER_BASE, ImmediateSampler};
use crate::gpu_build;

pub(in crate::pipeline) use enginehook_decompiler::engine::{NEEDS_LINK, Stopped};

/// The card of `device` ([`super::translate::set_host_device`]) as the
/// translator is told of it.
pub(in crate::pipeline) fn card(device: Option<Device>) -> Card {
    let (driver, fused_by_name, points_cut) = driver(device);
    Card {
        driver,
        lanes: if gpu_build::LANES == 0 { (32, 64) } else { (gpu_build::LEAST_LANES as u8, gpu_build::LANES as u8) },
        fused_by_name,
        points_cut,
        savings: super::savings::savings(driver),
        last_view: (gpu_build::VIEW_SLOTS != u32::MAX).then(|| gpu_build::VIEW_SLOTS - 1),
    }
}

/// What a [`Card`] says of the device alone, which a stage's key names: the
/// driver, whether it takes the fused multiplies by name, and whether the
/// device says its point samplers cut, where the driver does not say it already.
pub(in crate::pipeline) fn driver(device: Option<Device>) -> (Driver, bool, bool) {
    let (vendor, through_ags, bits, radv, points_cut) = device.unwrap_or((gpu_build::VENDOR, false, 0, false, false));
    let (amd, extensions) = super::translate::host_forms(vendor, through_ags, bits);
    let driver = match (amd, radv) {
        (true, true) => Driver::Radv,
        (true, false) => Driver::Amd,
        // The word its programs read the rows with is set in this flavour alone.
        (false, _) if gpu_build::NVIDIA && vendor == gpu_build::VENDOR => Driver::Nvidia,
        (false, _) if gpu_build::INTEL && vendor == gpu_build::VENDOR => Driver::Intel,
        (false, _) => Driver::Other,
    };
    (driver, amd && (extensions || !gpu_build::AGS), points_cut && driver != Driver::Nvidia)
}

/// What the create's inputs ask of a stage of its own (not one of a pair).
pub(in crate::pipeline) fn form(stage: ShaderStage, pixel: PixelForm) -> Form<'static> {
    match stage {
        ShaderStage::Pixel => Form::Pixel(pixel_form(pixel, false)),
        ShaderStage::Mesh => Form::Mesh(MeshForm { limited: pixel.mesh_limit, linked: None }),
        _ => Form::Plain,
    }
}

/// The masked form ignores the force flag, as its key does
/// ([`super::super::stage_key`]).
fn pixel_form(form: PixelForm, linked: bool) -> engine::PixelForm {
    engine::PixelForm {
        forced_order: form.force_z_order && !form.quad_mask,
        quad_mask: form.quad_mask.then(|| QuadMask {
            position_row: form.mask_row.map(|row| row as u8),
            keeps_early: form.mask_early,
        }),
        linked,
    }
}

/// The pixel stage a mesh links to: only the inputs it reads.
pub(in crate::pipeline) fn linked_pixel(container: &[u8], form: PixelForm) -> Result<HostStage, Stopped> {
    translate(container, Form::Pixel(pixel_form(form, true)))
}

/// The mesh stage in front of `pixel`, the host program of the linked pixel
/// stage: only the outputs that one reads.
pub(in crate::pipeline) fn linked_mesh(container: &[u8], pixel: Option<&[u8]>, limited: bool) -> Result<HostStage, Stopped> {
    let behind = pixel.map_or(Behind::Nobody, Behind::Pixel);
    translate(container, Form::Mesh(MeshForm { limited, linked: Some(behind) }))
}

thread_local! {
    /// Taken for a call and put back after it: a panic drops it.
    static WRITER: Cell<Option<Box<Writer>>> = const { Cell::new(None) };
}

/// The host stage of `container` in `form`, with its samplers booked.
pub(in crate::pipeline) fn translate(container: &[u8], form: Form<'_>) -> Result<HostStage, Stopped> {
    translate_for(card(super::translate::host_device()), container, form)
}

/// The screen effects this process leaves out of `container`, as its stage key
/// says ([`super::stage_key::host_key`]): every form of one program has the same. A linked
/// pair stays whole, its keys name no effect.
fn without(container: &[u8], form: Form<'_>) -> Effects {
    match form {
        Form::Pixel(engine::PixelForm { linked: true, .. }) | Form::Mesh(_) => Effects::NONE,
        _ => left_out(&source_key(container, PixelForm::default())),
    }
}

/// Between the translator's last pass and its writer, for a program with a row
/// ([`super::own_rows`]): no other ever comes here. A row that no longer finds
/// its form leaves a program that is right, and slower: the log says so once.
fn tune(container: &[u8], p: &mut Clean, asked: tuning::Asked<'_>) -> Result<(), Stopped> {
    static SAID: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    for name in tuning::tune(container, p, asked)?.missed {
        let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
        if !said.contains(&name) {
            said.push(name);
            tracing::warn!(row = name, "pipeline: a shader tuning does not find its form, its programs run without it");
        }
    }
    Ok(())
}

/// [`translate`] for another card than this process's.
pub(in crate::pipeline) fn translate_for(card: Card, container: &[u8], form: Form<'_>) -> Result<HostStage, Stopped> {
    translate_asked(card, container, form, &super::savings::tuning)
}

/// [`translate_for`] with the tunings that `asked` turns on and off.
pub(in crate::pipeline) fn translate_asked(card: Card, container: &[u8], form: Form<'_>, asked: tuning::Asked<'_>) -> Result<HostStage, Stopped> {
    let samplers = Book(Cell::new(None));
    let tune = |p: &mut Clean| tune(container, p, asked);
    let tune: Option<&dyn Fn(&mut Clean) -> Result<(), Stopped>> = if super::own_rows::proven_as(container, asked)? { Some(&tune) } else { None };
    let request = Request { container, card, samplers: &samplers, form, without: without(container, form), tune };
    let answer = with_writer(|writer, _| engine::translate(&request, writer));
    let answer = answer.map_err(|stopped| match samplers.0.get() {
        // The book's own refusal, not the program's (`precompile::persistent`).
        Some(name) => Stopped { name, why: stopped.why },
        None => stopped,
    })?;
    let samplers = answer.samplers.iter().map(|own| ImmediateSlot {
        slot: own.slot - IMMEDIATE_SAMPLER_BASE,
        bits: description(&own.sampler, own.compares).bits(),
    });
    Ok(HostStage { stage: stage(answer.kind), samplers: samplers.collect(), dxil: Arc::from(answer.dxil) })
}

const fn stage(kind: Kind) -> ShaderStage {
    match kind {
        Kind::Compute => ShaderStage::Compute,
        Kind::Vertex => ShaderStage::Vertex,
        Kind::Pixel => ShaderStage::Pixel,
        Kind::Geometry => ShaderStage::Geometry,
        Kind::Mesh => ShaderStage::Mesh,
    }
}

/// The geometry stage of a rectangle list, between two stages of this
/// translator or of the title's host programs.
pub(in crate::pipeline) fn rectangle_list(vertex: &[u8], pixel: Option<&[u8]>) -> Result<Vec<u8>, Stopped> {
    with_writer(|writer, card| engine::rectangle_list(vertex, pixel, card, writer))
}

/// The pixel stage of a masked draw of a pipeline without one.
pub(in crate::pipeline) fn masked_nothing(position_row: u8) -> Result<Vec<u8>, Stopped> {
    with_writer(|writer, card| engine::masked_nothing(position_row, card, writer))
}

fn with_writer<T>(f: impl FnOnce(&mut Writer, Card) -> T) -> T {
    let mut writer = WRITER.take().unwrap_or_default();
    let made = f(&mut writer, card(super::translate::host_device()));
    WRITER.set(Some(writer));
    made
}

/// The process's book of the samplers that programs hold, and why it last
/// gave no slot.
struct Book(Cell<Option<&'static str>>);

impl engine::Samplers for Book {
    fn slot(&self, sampler: &Sampler, compares: bool) -> Result<u32, &'static str> {
        slots::slot(&description(sampler, compares))
            .map(|slot| IMMEDIATE_SAMPLER_BASE + slot)
            .inspect_err(|name| self.0.set(Some(name)))
    }
}

/// The D3D12 description of a program's own sampler: the words of
/// `D3D12_FILTER`, `D3D12_TEXTURE_ADDRESS_MODE` and `D3D12_COMPARISON_FUNC`.
fn description(s: &Sampler, compares: bool) -> ImmediateSampler {
    let linear = |f: Filter| u32::from(f != Filter::Point);
    let basic = if s.min == Filter::Anisotropic {
        0x54 | linear(s.mip)
    } else {
        linear(s.min) << 4 | linear(s.mag) << 2 | linear(s.mip)
    };
    let kind = match s.fold {
        _ if compares => 1,
        Fold::Average => 0,
        Fold::Minimum => 2,
        Fold::Maximum => 3,
    };
    ImmediateSampler {
        filter: basic | kind << 7,
        address: s.wrap.map(|w| match w {
            Wrap::Wrap => 1,
            Wrap::Mirror => 2,
            Wrap::Clamp => 3,
            Wrap::Border => 4,
            Wrap::MirrorOnce => 5,
        }),
        mip_lod_bias: f32::from(s.lod_bias) / 256.0,
        max_anisotropy: s.anisotropy.into(),
        comparison: match s.test {
            Test::Never => 1,
            Test::Less => 2,
            Test::Equal => 3,
            Test::LessEqual => 4,
            Test::Greater => 5,
            Test::NotEqual => 6,
            Test::GreaterEqual => 7,
            Test::Always => 8,
        },
        border: match s.border {
            Border::TransparentBlack => 0,
            Border::OpaqueBlack => 1,
            Border::OpaqueWhite => 2,
        },
        min_lod: f32::from(s.least_lod) / 256.0,
        max_lod: f32::from(s.most_lod) / 256.0,
    }
}

#[cfg(test)]
#[path = "tests/translator.rs"]
mod tests;
