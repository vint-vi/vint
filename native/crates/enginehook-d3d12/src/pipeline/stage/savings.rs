//! Which passes of the translator that only make a program cheaper run in this
//! process: the product's own list for the driver ([`Savings::of`]) with what the
//! settings file says of single ones, which goes before it. The file is read
//! before the store of translated stages opens, whose identity names the choice
//! ([`super::super::prepare::disk::stage_identity`]): each has a folder of its own, and going
//! back to one finds its shaders again.
//!
//! The same table of the file turns the tunings of single programs on and off by
//! their names ([`tuning`]). Those are no part of the store's identity: a tuning
//! is in the names of its own programs' stages ([`super::own_rows`]), so a change
//! translates these again and no other.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use enginehook_contract::refusal::Refusal;
use enginehook_decompiler::engine::Driver;
use enginehook_decompiler::savings::{ROWS, Savings};
use enginehook_shader_tuning as tunings;

/// The settings file names a pass that is none of [`ROWS`] and no tuning.
pub const UNKNOWN: Refusal = Refusal::new("shader-savings-unknown-name");
/// Settled a second time, or after a shader was asked for.
pub const LATE: Refusal = Refusal::new("shader-savings-late");

static ASKED: OnceLock<BTreeMap<String, bool>> = OnceLock::new();

/// The passes that run on a card with `driver`.
pub(in crate::pipeline) fn savings(driver: Driver) -> Savings {
    let asked = ASKED.get_or_init(BTreeMap::new);
    with(driver, asked).expect("`set_shader_savings` took these names")
}

/// The choice, whatever the driver is, for the store's identity: a stage's key
/// names the driver ([`super::super::stage_key`]).
pub(in crate::pipeline) fn choice() -> String {
    [Driver::Amd, Driver::Radv].map(|driver| savings(driver).names()).join(";")
}

/// What the settings file says of the tuning called `name`; `None`: nothing, and
/// it is as its line in the tuning crate has it.
pub(in crate::pipeline) fn tuning(name: &str) -> Option<bool> {
    ASKED.get_or_init(BTreeMap::new).get(name).copied()
}

/// Takes `[shaders.savings]` of the settings file for this process.
pub fn set_shader_savings(asked: &BTreeMap<String, bool>) -> Result<(), Refusal> {
    with(Driver::Other, asked)?;
    ASKED.set(asked.clone()).map_err(|_| LATE)?;
    if !asked.is_empty() {
        tracing::info!(?asked, "pipeline: shader passes as the settings file says");
    }
    Ok(())
}

/// Every name the settings file may use, for the message of [`UNKNOWN`].
pub fn shader_saving_names() -> Vec<&'static str> {
    ROWS.iter().map(|r| r.name).chain(tunings::choices().map(|(name, _)| name)).collect()
}

fn with(driver: Driver, asked: &BTreeMap<String, bool>) -> Result<Savings, Refusal> {
    let passes = asked.iter().filter(|(name, _)| tunings::choices().all(|(tuning, _)| tuning != *name));
    passes.into_iter().try_fold(Savings::of(driver), |all, (name, on)| all.with(name, *on)).ok_or(UNKNOWN)
}

#[cfg(test)]
mod tests {
    use enginehook_decompiler::savings::Saving;

    use super::*;

    #[test]
    fn the_file_changes_what_it_names_and_no_other_name_passes() {
        let own = Savings::of(Driver::Amd);
        let asked = |name: &str, on| with(Driver::Amd, &BTreeMap::from([(name.to_owned(), on)]));
        assert_eq!(with(Driver::Amd, &BTreeMap::new()), Ok(own));
        assert_eq!(asked("above", false), Ok(own.with("above", false).unwrap()));
        assert_ne!(asked("neighbours", true), asked("neighbours", false));
        assert_eq!(asked("levels", false), Err(UNKNOWN), "a correction is no choice");
    }

    /// A tuning's name passes, and the store's identity does not hear of it:
    /// its own programs alone are translated again ([`super::super::own_rows`]).
    #[test]
    fn a_tuning_by_its_name_is_no_other_choice_of_passes() {
        for (name, _) in tunings::choices() {
            assert!(shader_saving_names().contains(&name));
            assert!(ROWS.iter().all(|row| row.name != name), "{name}: one name, one thing");
            for on in [false, true] {
                let asked = BTreeMap::from([(name.to_owned(), on), ("above".to_owned(), false)]);
                assert_eq!(with(Driver::Amd, &asked), Savings::of(Driver::Amd).with("above", false).ok_or(UNKNOWN));
            }
        }
        assert_eq!(tuning("sun-march"), None, "nothing is asked in a test: off, as its line has it");
        assert!(tunings::choices().any(|row| row == ("sun-march", false)));
    }

    #[test]
    fn the_file_goes_before_what_the_driver_asks_for() {
        for driver in [Driver::Amd, Driver::Radv] {
            for on in [false, true] {
                let asked = BTreeMap::from([("shared-rays".to_owned(), on)]);
                assert_eq!(with(driver, &asked).unwrap().has(Saving::SharedRays), on, "{driver:?}");
            }
        }
        assert!(savings(Driver::Radv).has(Saving::SharedRays) && !savings(Driver::Amd).has(Saving::SharedRays));
    }
}
