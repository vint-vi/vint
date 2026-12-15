//! Live picture preferences shared by the HLE settings builder and the GPU.
//! UI writes set a request. Presentation publishes it once per frame. If an
//! optional shader is rejected, keep the original pipeline for the whole
//! effect rather than losing a pass or mixing incompatible variants.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    DepthOfField,
    Vignette,
    TemporalAa,
    HeatHaze,
}

impl Effect {
    const ALL: [Self; 4] = [
        Self::DepthOfField,
        Self::Vignette,
        Self::TemporalAa,
        Self::HeatHaze,
    ];

    /// The unmodified program computes CoC. The stock composite replacement
    /// omits the vignette, with an optional sibling that restores it.
    pub(crate) const fn primary(self) -> bool {
        match self {
            Self::DepthOfField | Self::TemporalAa | Self::HeatHaze => true,
            Self::Vignette => false,
        }
    }

    fn control(self) -> &'static Control {
        &CONTROLS[self as usize]
    }
}

fn startup(effect: Effect, value: Option<&str>) -> bool {
    let value = value.unwrap_or_default().trim().to_ascii_lowercase();
    match effect {
        Effect::DepthOfField | Effect::TemporalAa | Effect::HeatHaze => {
            !matches!(value.as_str(), "off" | "0" | "false" | "no")
        }
        Effect::Vignette => matches!(value.as_str(), "on" | "1" | "true" | "yes"),
    }
}

struct Control {
    initial: bool,
    requested: AtomicBool,
    active: AtomicBool,
    failed: AtomicBool,
    /// 0 unseen, 1 disabled, 2 enabled. Only updated when a consumer
    /// requests the corresponding pipeline, never by the preload workers.
    selected: AtomicU8,
}

impl Control {
    fn new(initial: bool) -> Self {
        Self {
            initial,
            requested: AtomicBool::new(initial),
            active: AtomicBool::new(initial),
            failed: AtomicBool::new(false),
            selected: AtomicU8::new(0),
        }
    }

    fn ask(&self, value: Option<bool>) {
        self.requested
            .store(value.unwrap_or(self.initial), Ordering::Release);
    }

    fn latch(&self, effect: Effect) -> Option<bool> {
        let next = if self.failed.load(Ordering::Acquire) {
            effect.primary()
        } else {
            self.requested.load(Ordering::Acquire)
        };
        if self.active.load(Ordering::Relaxed) == next {
            return None;
        }
        self.selected.store(0, Ordering::Relaxed);
        self.active.store(next, Ordering::Release);
        Some(next)
    }

    fn status(&self, effect: Effect) -> (&'static str, bool) {
        let active = self.active.load(Ordering::Acquire);
        if self.failed.load(Ordering::Acquire) {
            return ("status.picture_unavailable", effect.primary());
        }
        if self.requested.load(Ordering::Acquire) != active {
            return ("status.picture_switching", active);
        }
        if self.selected.load(Ordering::Acquire) != u8::from(active) + 1 {
            return ("status.picture_waiting", active);
        }
        ("status.picture_selected", active)
    }
}

static CONTROLS: LazyLock<[Control; Effect::ALL.len()]> = LazyLock::new(|| {
    Effect::ALL.map(|effect| {
        let key = match effect {
            Effect::DepthOfField => "VINT_DOF",
            Effect::Vignette => "VINT_VIGNETTE",
            Effect::TemporalAa => "VINT_TEMPORAL_AA",
            Effect::HeatHaze => "VINT_HEAT_HAZE",
        };
        Control::new(startup(effect, std::env::var(key).ok().as_deref()))
    })
});

/// `None` restores this process's launch choice.
pub fn ask(effect: Effect, value: Option<bool>) {
    effect.control().ask(value);
}

pub fn active(effect: Effect) -> bool {
    effect.control().active.load(Ordering::Acquire)
}

pub fn status(effect: Effect) -> String {
    let (key, enabled) = effect.control().status(effect);
    let choice = vint_core::i18n::text(if enabled {
        "menu.choice.on"
    } else {
        "menu.choice.off"
    });
    vint_core::i18n::format(key, &[&choice])
}

pub(crate) fn frame_boundary(frame: u64) {
    for effect in Effect::ALL {
        if let Some(enabled) = effect.control().latch(effect) {
            tracing::info!(frame, ?effect, enabled, "picture setting applied");
        }
    }
}

/// True selects the alternate host pipeline. This is called only for
/// programs with both host PSOs already made.
pub(crate) fn alternate(effect: Effect) -> bool {
    let control = effect.control();
    let enabled = control.active.load(Ordering::Acquire);
    let code = u8::from(enabled) + 1;
    if control.selected.load(Ordering::Relaxed) != code {
        control.selected.store(code, Ordering::Release);
        tracing::info!(?effect, enabled, "picture pipeline selected");
    }
    enabled != effect.primary()
}

pub(crate) fn failed(effect: Effect, hash: &str, why: &str) {
    if !effect.control().failed.swap(true, Ordering::AcqRel) {
        tracing::warn!(
            ?effect,
            hash,
            why,
            "picture variant unavailable, keeping the primary pipeline"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_existing_renderer_and_explicit_launcher_switches() {
        for effect in Effect::ALL {
            assert_eq!(startup(effect, None), effect.primary());
            for on in ["on", "1", " YES ", "True"] {
                assert!(startup(effect, Some(on)));
            }
            for off in ["off", "0", " NO ", "False"] {
                assert!(!startup(effect, Some(off)));
            }
        }
    }

    #[test]
    fn last_choice_wins_at_the_boundary_and_default_restores_the_launcher() {
        for effect in Effect::ALL {
            for initial in [false, true] {
                let c = Control::new(initial);
                c.ask(Some(!initial));
                assert_eq!(c.active.load(Ordering::Acquire), initial);
                assert_eq!(c.status(effect), ("status.picture_switching", initial));
                c.ask(None);
                assert_eq!(c.latch(effect), None);
                c.ask(Some(!initial));
                assert_eq!(c.latch(effect), Some(!initial));
                assert_eq!(c.status(effect), ("status.picture_waiting", !initial));
                c.ask(None);
                assert_eq!(c.latch(effect), Some(initial));
            }
        }
    }

    #[test]
    fn a_refused_variant_keeps_the_primary_even_after_another_request() {
        for effect in Effect::ALL {
            let c = Control::new(!effect.primary());
            c.failed.store(true, Ordering::Release);
            assert_eq!(c.latch(effect), Some(effect.primary()));
            c.ask(Some(!effect.primary()));
            assert_eq!(c.latch(effect), None);
            assert_eq!(
                c.status(effect),
                ("status.picture_unavailable", effect.primary())
            );
        }
    }
}
