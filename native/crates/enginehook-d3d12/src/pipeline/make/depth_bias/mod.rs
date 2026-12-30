//! A pipeline's depth bias, set in the list instead of baked into the
//! pipeline.
//!
//! The title makes one pipeline for every depth bias, clamp and slope it draws
//! a shape with: each shadow shape four times per graphics level, since each
//! level has clamps and slopes of its own. D3D12 takes the three values from
//! the list when the pipeline is made for it
//! (`D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS`,
//! `ID3D12GraphicsCommandList9::RSSetDepthBias`), so on a card that has it one
//! host pipeline serves all of them:
//!
//! - at the title's create ([`settle`]) the three values leave the plan, which
//!   gets the flag: the pipeline's name, its stored record and every variant
//!   made from the plan follow, and the title's object keeps the values;
//! - at the title's bind of that object the list is told them
//!   (`console/list/depth_bias`).
//!
//! A bind sets the list's values back to the pipeline's own (D3D12: "setting
//! a PSO sets the depth bias according to its description"), which are zero
//! here, so a pipeline made this way always has its values sent after it.
//!
//! Only a pipeline that has a bias is touched: one whose three values are all
//! zero keeps its plan, its name and its bind. Where the card has no such
//! word ([`in_list`] false) every pipeline does.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS, D3D12_PIPELINE_STATE_FLAGS, D3D12_RASTERIZER_DESC,
};

use super::super::prepare::precreate::list::Record;

/// The three values of one title pipeline, as `RSSetDepthBias` takes them.
#[derive(Clone, Copy, Debug)]
pub struct Bias {
    pub bias: f32,
    pub clamp: f32,
    pub slope: f32,
}

impl Bias {
    fn bits(self) -> [u32; 3] {
        [self.bias.to_bits(), self.clamp.to_bits(), self.slope.to_bits()]
    }
}

/// By the bits: what the list was told, not what compares equal.
impl PartialEq for Bias {
    fn eq(&self, other: &Self) -> bool {
        self.bits() == other.bits()
    }
}

impl Eq for Bias {}

/// The card's word, as [`set_in_list`] was told.
static IN_LIST: AtomicBool = AtomicBool::new(false);

/// Tells the pipelines whether the card takes the depth bias from the list
/// ([`crate::device::DeviceInfo::depth_bias_in_list`]): once, at device
/// creation, before the pre-create list is read and the first pipeline made.
/// A fact of the card, not a switch.
pub fn set_in_list(card: bool) {
    IN_LIST.store(card, Ordering::Relaxed);
    tracing::info!("pipelines: depth bias {}", if card { "in the list" } else { "in the pipeline (the card has no other)" });
}

/// Whether the depth bias is set in the list here.
pub(crate) fn in_list() -> bool {
    #[cfg(test)]
    if let Some(card) = TEST.get() {
        return card;
    }
    IN_LIST.load(Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    static TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` as if the card had answered `card`, on this thread alone.
#[cfg(test)]
pub(crate) fn with_card<R>(card: bool, f: impl FnOnce() -> R) -> R {
    let before = TEST.replace(Some(card));
    let out = f();
    TEST.set(before);
    out
}

/// The values of `rasterizer` when the list is to set them: a bias, a clamp or
/// a slope is not zero, the pipeline is not made for it already, and the
/// integer bias is one a float holds (the title's is a byte).
fn left_to_the_list(rasterizer: &D3D12_RASTERIZER_DESC, flags: D3D12_PIPELINE_STATE_FLAGS) -> Option<Bias> {
    let bias = rasterizer.DepthBias as f32;
    let values = Bias { bias, clamp: rasterizer.DepthBiasClamp, slope: rasterizer.SlopeScaledDepthBias };
    let any = values.bits() != [0; 3];
    let exact = bias as i32 == rasterizer.DepthBias;
    let made_for_it = flags.0 & D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS.0 != 0;
    (any && exact && !made_for_it).then_some(values)
}

/// Takes the depth bias out of a pipeline's state where the list sets it
/// (`card`): the three values become zero and `flags` say that the list
/// changes them. Answers the values the title asked for, for its object;
/// `None` for a pipeline left as it is.
pub fn settle(rasterizer: &mut D3D12_RASTERIZER_DESC, flags: &mut D3D12_PIPELINE_STATE_FLAGS, card: bool) -> Option<Bias> {
    let values = card.then(|| left_to_the_list(rasterizer, *flags)).flatten()?;
    rasterizer.DepthBias = 0;
    rasterizer.DepthBiasClamp = 0.0;
    rasterizer.SlopeScaledDepthBias = 0.0;
    flags.0 |= D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS.0;
    Some(values)
}

/// A record of the pre-create list as this card's creates name it: one
/// recorded with a bias of its own is the record of its shape. Whether it
/// changed.
pub(in crate::pipeline) fn settle_record(record: &mut Record, card: bool) -> bool {
    match record {
        Record::Graphics(g) => settle(&mut g.rasterizer, &mut g.flags, card).is_some(),
        Record::Mesh(m) => settle(&mut m.state.rasterizer, &mut m.state.flags, card).is_some(),
        Record::Compute(_) | Record::Root(_) => false,
    }
}

#[cfg(test)]
mod tests;
