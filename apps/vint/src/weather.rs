//! Dynamic weather progression and seasonal schedule fixes, installed before
//! the title runs (`vint_game::hooks::Weather`).
//!
//! Community weather-transition fix (GPL-3.0-or-later); the
//! hooks here are rebased onto this tree's build table.
//!
//! All seasonal weather equivalences and cycle/subseason hashes are discovered
//! at runtime from the title's own loaded in-memory `SetEntry` / `CycleEntry` /
//! `DayPattern` tables — no title data tables or asset strings are embedded.
//!
//! One weather choice, `VINT_WEATHER=off|fix|varied` ([`choice`]): `off` is
//! the game's own weather, which follows the story chapters, and nothing here
//! or in `vint_weather` is installed; `fix` is these fixes; `varied` is the
//! built-in varied weather (`vint_weather`, ported from Beer 0.13.0). Never
//! both: they drive the same weather and would fight. Unset or empty,
//! `VINT_WEATHER_FIX` decides as it always did.
//!
//! The fixes are installed only when chosen and this build has a weather hook
//! table (`vint_game::hooks::Hooks::weather`). They are not installed, and no
//! state of theirs is armed, otherwise.

pub use vint_weather::seasonal::installed;

/// Whether `VINT_WEATHER_FIX` (or `VINT_WEATHER`) enables the seasonal dynamic weather fix.
/// Enabled by default; `0`, `off`, or `false` disables it.
fn parse_enabled(value: Option<&str>) -> bool {
    match value.map(str::trim) {
        None | Some("") => true,
        Some(v) => !matches!(
            v.to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        ),
    }
}

/// The weather choice (`VINT_WEATHER`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    /// The game's own weather, untouched.
    Off,
    /// The dynamic weather and season fixes of this module.
    Fix,
    /// The built-in varied weather (`vint_weather`).
    Varied,
}

/// The choice `VINT_WEATHER` (`weather`) makes, any case: `off` (or `0`,
/// `false`, `no`), `fix` or `varied` decide on their own. Unset or empty, and
/// the older `on` / `1` / `true` / `yes`, leave it to `VINT_WEATHER_FIX`
/// (`fix`) as before: [`parse_enabled`] picks `fix`, else `off`. Any other
/// value is read as `on`, with the reason.
fn choice(weather: Option<&str>, fix: Option<&str>) -> (Choice, Option<String>) {
    let legacy = || {
        if parse_enabled(fix) {
            Choice::Fix
        } else {
            Choice::Off
        }
    };
    let Some(w) = weather.map(str::trim).filter(|w| !w.is_empty()) else {
        return (legacy(), None);
    };
    match w.to_ascii_lowercase().as_str() {
        "off" | "0" | "false" | "no" => (Choice::Off, None),
        "fix" => (Choice::Fix, None),
        "varied" => (Choice::Varied, None),
        "on" | "1" | "true" | "yes" => (legacy(), None),
        _ => (
            legacy(),
            Some(format!(
                "VINT_WEATHER={w} is not off, fix or varied: read as on"
            )),
        ),
    }
}

/// `VINT_WEATHER_VARIANCE`: `low`, `medium`, `high` (unset: the default) or
/// `extreme`. Anything else is `high`, with the reason.
fn variance(value: Option<&str>) -> (vint_weather::Variance, Option<String>) {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return (vint_weather::Variance::High, None);
    };
    match vint_weather::Variance::parse(v) {
        Some(x) => (x, None),
        None => (
            vint_weather::Variance::High,
            Some(format!(
                "VINT_WEATHER_VARIANCE={v} is not low, medium, high or extreme: high"
            )),
        ),
    }
}

/// Installs what `VINT_WEATHER` asks for in the mapped image at `base`: the
/// fixes ([`vint_weather::seasonal::install`]), the varied weather ([`install_varied`]) or
/// nothing. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let env = |k: &str| std::env::var(k).ok();
    let (chosen, why) = choice(
        env("VINT_WEATHER").as_deref(),
        env("VINT_WEATHER_FIX").as_deref(),
    );
    if let Some(why) = why {
        tracing::warn!("weather: {why}");
    }
    match chosen {
        Choice::Off => tracing::info!(
            "weather: the game's own weather (VINT_WEATHER=off / VINT_WEATHER_FIX=0)"
        ),
        Choice::Fix => {
            // SAFETY: the runner owns the mapped title for the whole session,
            // installs before it starts and checks the image identity.
            if let Err(reason) =
                unsafe { vint_weather::seasonal::install(blake3_hex, base, crate::rain::tick) }
            {
                tracing::warn!("weather: {reason}; weather fix left disabled");
            }
        }
        Choice::Varied
            if vint_game::hooks::hooks(blake3_hex)
                .and_then(|h| h.weather)
                .is_some() =>
        {
            install_varied(base)
        }
        Choice::Varied => {
            tracing::warn!("weather: unsupported image, leaving title weather intact")
        }
    }
}

/// Starts the built-in varied weather (`vint_weather`) on the image at `base`,
/// its variance from `VINT_WEATHER_VARIANCE`, everything else its defaults.
fn install_varied(base: usize) {
    let env = |k: &str| std::env::var(k).ok();
    let (variance, why) = variance(env("VINT_WEATHER_VARIANCE").as_deref());
    if let Some(why) = why {
        tracing::warn!("weather: {why}");
    }
    let settings = vint_weather::Settings {
        variance,
        #[cfg(feature = "diagnostics")]
        dev: vint_weather::Dev::parse(
            env("VINT_WEATHER_DEV").as_deref(),
            env("VINT_WEATHER_FORCE").as_deref(),
        ),
        ..vint_weather::Settings::default()
    };
    // SAFETY: install checked the image hash. The runner holds this
    // mapping and calls us before starting the title.
    match unsafe { vint_weather::start(base, settings) } {
        Ok(()) => tracing::info!("weather: varied weather on, variance {}", variance.name()),
        Err(e) => tracing::warn!(
            "weather: varied weather left off: {}; the game's own weather",
            e.0
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, choice, parse_enabled, variance};

    /// Weather fixes default ON when unset; explicit 0/off/false/no disables them.
    #[test]
    fn weather_fix_defaults_on_and_allows_opt_out() {
        assert!(parse_enabled(None));
        assert!(parse_enabled(Some("")));
        assert!(parse_enabled(Some("1")));
        assert!(parse_enabled(Some(" 1 ")));
        assert!(parse_enabled(Some("true")));
        assert!(parse_enabled(Some("classic")));
        assert!(!parse_enabled(Some("0")));
        assert!(!parse_enabled(Some("off")));
        assert!(!parse_enabled(Some("OFF")));
        assert!(!parse_enabled(Some("false")));
    }

    /// Unset, `VINT_WEATHER_FIX` decides as before; `off`, `fix` and `varied`
    /// decide on their own and never name both; the older `on` still defers to
    /// `VINT_WEATHER_FIX`.
    #[test]
    fn one_weather_choice_keeps_the_fix_default() {
        assert_eq!(choice(None, None), (Choice::Fix, None));
        assert_eq!(choice(Some(""), None), (Choice::Fix, None));
        assert_eq!(choice(Some(" "), Some("1")), (Choice::Fix, None));
        assert_eq!(choice(None, Some("0")), (Choice::Off, None));
        assert_eq!(choice(None, Some("off")), (Choice::Off, None));
        assert_eq!(choice(Some("on"), None), (Choice::Fix, None));
        assert_eq!(choice(Some("ON"), Some("0")), (Choice::Off, None));
        assert_eq!(choice(Some("1"), Some("1")), (Choice::Fix, None));
        assert_eq!(choice(Some("off"), None), (Choice::Off, None));
        assert_eq!(choice(Some("off"), Some("1")), (Choice::Off, None));
        assert_eq!(choice(Some("0"), None), (Choice::Off, None));
        assert_eq!(choice(Some("false"), Some("1")), (Choice::Off, None));
        assert_eq!(choice(Some("no"), None), (Choice::Off, None));
        assert_eq!(choice(Some("fix"), None), (Choice::Fix, None));
        assert_eq!(choice(Some("Fix"), Some("0")), (Choice::Fix, None));
        assert_eq!(choice(Some("varied"), None), (Choice::Varied, None));
        assert_eq!(choice(Some(" VARIED "), Some("1")), (Choice::Varied, None));
        assert_eq!(choice(Some("varied"), Some("0")), (Choice::Varied, None));
        let (c, why) = choice(Some("sunny"), None);
        assert_eq!(c, Choice::Fix);
        assert!(why.is_some());
        let (c, why) = choice(Some("sunny"), Some("0"));
        assert_eq!(c, Choice::Off);
        assert!(why.is_some());
    }

    #[test]
    fn variance_defaults_to_high() {
        use vint_weather::Variance;
        assert_eq!(variance(None), (Variance::High, None));
        assert_eq!(variance(Some("")), (Variance::High, None));
        assert_eq!(variance(Some("low")), (Variance::Low, None));
        assert_eq!(variance(Some("MEDIUM")), (Variance::Medium, None));
        assert_eq!(variance(Some(" high ")), (Variance::High, None));
        assert_eq!(variance(Some("extreme")), (Variance::Extreme, None));
        let (v, why) = variance(Some("wild"));
        assert_eq!(v, Variance::High);
        assert!(why.is_some());
    }
}
