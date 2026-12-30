// SPDX-License-Identifier: GPL-3.0-or-later
//! Adapted from Macko/hustler-amd beta-8 (651340dc), emit/by_hash/{young_light,
//! few_rays,code}.rs. The denoisers are from Tempo 0.6.2 by sethwololo.
//! The mask change is from larp-more-better PR 552 by Bionov.
//!
//! Native temporal and mask kernels retain their pinned reference translation.
//! For translated kernels rules_for hashes the exact words emitted below.

use super::Code;
use std::sync::LazyLock;

#[cfg(test)]
#[path = "hustler_tests.rs"]
mod tests;
#[path = "hustler_light.rs"]
mod young_light;
// Not from Hustler-AMD: here because this file, unlike by_hash.rs, is outside the translator's
// identity, so a new switch leaves every other program's cached translation valid.
#[path = "tree_edges.rs"]
mod tree_edges;
#[path = "tree_hold.rs"]
mod tree_hold;

type Key = (usize, u64);
const PROBES: Key = (7808, 0xe36f_ad00_adf6_e332); // 34fb51b8a0312e82
const REFLECTIONS: Key = (8512, 0x425f_4f8e_ab8c_7578); // 71883e40620a567a
const REFLECTIONS_FULL: Key = (8768, 0xe827_beb1_db4e_c962); // 4031c6c05fa7ec48
const MASKS: Key = (16512, 0xdba2_8495_e5b3_36c0); // f0c91b4d2578f5bf

// Account for uncertainty when just one or two rays contribute. Add
// mean² / sum(weights) to variance before taking its square root.
static FEW: Code = Code {
    len: REFLECTIONS.0,
    fnv: REFLECTIONS.1,
    from: 0xcd4,
    to: 0xcdc,
    words: &[0x5644_4927, 0x7e22_6722],
};

// All nine branches of the material mask use the frame counter. The
// subsequent byte extraction already bounds the noise period to 256.
const fn frame(from: usize, words: &'static [u32]) -> Code {
    Code {
        len: MASKS.0,
        fnv: MASKS.1,
        from,
        to: from + 4,
        words,
    }
}

const NOISE: &[Code] = &[
    frame(0x32ac, &[0xbe97_0330]),
    frame(0x3368, &[0xbe97_0330]),
    frame(0x3428, &[0xbe97_0330]),
    frame(0x3690, &[0xbe97_0330]),
    frame(0x374c, &[0xbe97_0330]),
    frame(0x37fc, &[0xbe97_0330]),
    frame(0x39c8, &[0xbe94_0330]),
    frame(0x3a84, &[0xbe94_0330]),
    frame(0x3b34, &[0xbe84_0330]),
];

#[derive(Clone, Copy, Default)]
struct Settings {
    gi: bool,
    reflections: bool,
    native_gi: bool,
    native_masks: bool,
}

pub(super) fn rules(len: usize, fnv: u64) -> impl Iterator<Item = &'static Code> {
    static SETTINGS: LazyLock<Settings> = LazyLock::new(|| {
        let on = |name| std::env::var(name).as_deref() == Ok("1");
        Settings {
            gi: on("VINT_HUSTLER_GI"),
            reflections: on("VINT_HUSTLER_REFLECTIONS"),
            native_gi: on("VINT_NATIVE_TEMPORAL"),
            native_masks: on("VINT_NATIVE_MASKS"),
        }
    });
    selected((len, fnv), *SETTINGS).chain(
        tree_edges::rules()
            .iter()
            .chain(tree_hold::rules())
            .filter(move |r| (r.len, r.fnv) == (len, fnv)),
    )
}

fn selected(key: Key, settings: Settings) -> impl Iterator<Item = &'static Code> {
    let (extra, light): (&'static [Code], &'static [Code]) = match key {
        MASKS if settings.reflections && !settings.native_masks => (NOISE, &[]),
        PROBES if settings.gi && !settings.native_gi => (&[], young_light::entries()),
        REFLECTIONS if settings.reflections => (std::slice::from_ref(&FEW), young_light::entries()),
        REFLECTIONS_FULL if settings.reflections => (&[], young_light::entries()),
        _ => (&[], &[]),
    };
    extra
        .iter()
        .chain(light)
        .filter(move |r| (r.len, r.fnv) == key)
}
