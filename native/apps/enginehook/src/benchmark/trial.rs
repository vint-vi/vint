//! Measuring build only: the options of `benchmark` that make the run an A/B
//! trial (`enginehook_telemetry::ab`).

use std::time::Duration;

use anyhow::{Result, ensure};
use enginehook_telemetry::ab;

#[derive(clap::Args, Clone, Debug)]
pub(crate) struct Options {
    /// The switch to turn, as its place in the code names it. With it the
    /// camera stands after the warm-up and no benchmark result is written.
    #[arg(long = "ab", conflicts_with = "fixed")]
    name: Option<String>,
    /// Switches held at one value for the whole run, from before the title
    /// plays: `name=on` or `name=off`, comma between; `--switch base` holds
    /// none. The run is one side of a comparison between flights;
    /// the camera flies unless `--ab-hold` is given.
    #[arg(long = "switch", value_delimiter = ',', value_parser = fixed)]
    fixed: Vec<Option<(String, bool)>>,
    /// The same thing against itself: the switch is never turned.
    #[arg(long = "ab-same")]
    same: bool,
    /// Frames of a block.
    #[arg(long = "ab-block", default_value_t = 40)]
    block: u32,
    /// Frames at each block's start that are not counted.
    #[arg(long = "ab-skip", default_value_t = 10)]
    skip: u32,
    /// Quartets of blocks (A B B A, then B A A B).
    #[arg(long = "ab-quartets", default_value_t = 100)]
    quartets: u32,
    /// The engine passes (comma between) whose GPU time is kept per frame: a
    /// marker value in hexadecimal, or `phase:<n>` for what that render phase
    /// does outside every marker, both as `gpu-passes.tsv` names them.
    #[arg(long = "ab-pass", value_delimiter = ',')]
    passes: Vec<enginehook_telemetry::ab::Pass>,
    /// Names of counters (comma between) whose events are kept per block.
    #[arg(long = "ab-count", value_delimiter = ',')]
    counters: Vec<String>,
    /// Seconds along the benchmark's route at which the camera stands.
    #[arg(long = "ab-hold")]
    hold: Option<f32>,
    /// The camera flies the route again and again instead of standing: for
    /// what comes with new places (slow frames while the world streams in).
    #[arg(long = "ab-fly", conflicts_with = "hold")]
    fly: bool,
}

fn fixed(text: &str) -> Result<Option<(String, bool)>, String> {
    match text.split_once('=') {
        None if text == "base" => Ok(None),
        Some((name, "on")) if !name.is_empty() => Ok(Some((name.to_owned(), true))),
        Some((name, "off")) if !name.is_empty() => Ok(Some((name.to_owned(), false))),
        _ => Err(format!("`{text}` is not name=on, name=off or base")),
    }
}

impl Options {
    /// Names the run's trial, if the options ask for one.
    pub(super) fn set(&self) -> Result<()> {
        let held: Vec<(String, bool)> = self.fixed.iter().flatten().cloned().collect();
        let name = match (self.name.clone(), self.fixed.is_empty()) {
            (Some(name), _) => name,
            (None, false) => "fixed".to_owned(),
            (None, true) => {
                ensure!(!self.same, "--ab-same needs --ab <name>: the name the files carry");
                return Ok(());
            }
        };
        let fixed_run = !self.fixed.is_empty();
        ensure!(self.block > self.skip, "--ab-block must be more than --ab-skip");
        ensure!(self.quartets >= 2 && self.quartets % 2 == 0, "--ab-quartets must be even: the order is balanced over pairs");
        ensure!(u64::from(self.quartets) * 4 * u64::from(self.block) <= 4_000_000, "the plan is longer than 4 million frames");
        ensure!(self.hold.is_none_or(|at| (0.0..=60.0).contains(&at)), "--ab-hold is a second of the 60 s route");
        // A trial stands 20 s along the route unless told; a flight with held switches flies.
        let stand = if self.fly { None } else { self.hold.or((!fixed_run).then_some(20.0)) };
        ab::set(ab::Trial {
            name,
            same: self.same || fixed_run,
            block: self.block,
            skip: self.skip,
            quartets: self.quartets,
            passes: self.passes.clone(),
            counters: self.counters.clone(),
            hold: stand.map(Duration::from_secs_f32),
            fixed: held,
        });
        Ok(())
    }
}
