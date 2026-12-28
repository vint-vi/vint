// SPDX-License-Identifier: GPL-3.0-or-later
//! Adapted from Macko/hustler-amd beta-8 steady_light_tests and floor_grain_tests.
use super::*;

fn rules(key: Key) -> Vec<&'static Code> {
    selected(
        key,
        Settings {
            gi: true,
            reflections: true,
            ..Default::default()
        },
    )
    .collect()
}

#[test]
fn both_switches_are_independent_and_preserve_native_guards() {
    for (key, gi, reflections) in [
        (PROBES, 3, 0),
        (MASKS, 0, 9),
        (REFLECTIONS, 0, 4),
        (REFLECTIONS_FULL, 0, 4),
    ] {
        let all = Settings {
            gi: true,
            reflections: true,
            ..Default::default()
        };
        assert_eq!(selected(key, Settings::default()).count(), 0);
        assert_eq!(
            selected(
                key,
                Settings {
                    reflections: false,
                    ..all
                }
            )
            .count(),
            gi
        );
        assert_eq!(
            selected(key, Settings { gi: false, ..all }).count(),
            reflections
        );
        assert_eq!(selected((key.0 + 4, key.1), all).count(), 0);
        assert_eq!(selected((key.0, key.1 ^ 1), all).count(), 0);
        let native = Settings {
            native_gi: true,
            native_masks: true,
            ..all
        };
        assert_eq!(
            selected(key, native).count(),
            if matches!(key, PROBES | MASKS) { 0 } else { 4 }
        );
    }
}

// Decode a synthetic program through all out-of-line branches. Every
// extension must fall within s_branch's signed 16-bit dword displacement.
#[test]
fn extensions_return_to_the_next_instruction() {
    for key in [PROBES, REFLECTIONS, REFLECTIONS_FULL] {
        let mut code = super::super::S_NOP.to_le_bytes().repeat(key.0 / 4);
        code[key.0 - 4..].copy_from_slice(&0xbf81_0000u32.to_le_bytes());
        for rule in rules(key) {
            if rule.words.len() * 4 <= rule.to - rule.from {
                continue;
            }
            let start = code.len();
            assert!(super::super::hustler_probe::expand(&mut code, rule));
            for (at, target) in [(rule.from, start), (code.len() - 4, rule.to)] {
                let word = u32::from_le_bytes(code[at..at + 4].try_into().unwrap());
                assert_eq!(word >> 16, 0xbf82);
                assert_eq!(
                    at.checked_add_signed(4 + 4 * word as i16 as isize),
                    Some(target)
                );
            }
        }
        let list = crate::gfx10::decode(&code).unwrap();
        assert!(list.iter().all(|i| i.name().is_some()));
        assert_eq!(list.last().unwrap().offset + 4, code.len());
    }
}

/// `words` as instructions, each whole. (The decoder reads up to an `s_endpgm`.)
fn texts(words: &[u32]) -> Vec<String> {
    let code: Vec<u8> = words
        .iter()
        .copied()
        .chain([0xBF81_0000])
        .flat_map(u32::to_le_bytes)
        .collect();
    let insts = crate::gfx10::decode(&code).unwrap();
    assert!(insts.iter().all(|i| i.name().is_some()));
    assert_eq!(
        4 * insts.iter().map(|i| i.words.len()).sum::<usize>(),
        code.len()
    );
    insts[..insts.len() - 1]
        .iter()
        .map(|i| i.text(true))
        .collect()
}

#[test]
fn a_mean_of_few_rays_is_not_certain() {
    let rule = rules(REFLECTIONS)
        .into_iter()
        .find(|r| r.from == 0xCD4)
        .expect("the entry");
    assert_eq!(rule.words.len() * 4, rule.to - rule.from);
    let text = texts(rule.words);
    assert!(
        text[0].contains("v_fmac_f32 v34, v39, v36") && text[1].contains("v_sqrt_f32 v17, v34"),
        "{text:?}"
    );
}

#[test]
fn a_pixel_just_come_into_view_takes_more_rays() {
    for (program, places) in [
        (REFLECTIONS, &[0x1800, 0x1B4C, 0x1C6C][..]),
        (REFLECTIONS_FULL, &[0x105C, 0x1C64, 0x1EAC, 0x1EBC]),
        (PROBES, &[0x1138, 0x11D8, 0x14D4]),
    ] {
        let rules = rules(program);
        for &at in places {
            let rule = rules
                .iter()
                .find(|r| r.from == at)
                .unwrap_or_else(|| panic!("no entry at {at:#x}"));
            assert!(rule.every_host);
            texts(rule.words);
        }
    }
}

/// Two entries over the same words would undo each other.
#[test]
fn no_two_entries_of_a_program_meet() {
    for program in [REFLECTIONS, REFLECTIONS_FULL, PROBES] {
        let mut places: Vec<_> = rules(program).iter().map(|r| (r.from, r.to)).collect();
        places.sort_unstable();
        assert!(places.windows(2).all(|w| w[0].1 <= w[1].0), "{places:x?}");
    }
}

#[test]
fn every_read_of_the_frame_takes_the_whole_number() {
    let rules: Vec<_> = rules(MASKS);
    assert_eq!(
        rules.iter().map(|r| r.from).collect::<Vec<_>>(),
        [
            0x32ac, 0x3368, 0x3428, 0x3690, 0x374c, 0x37fc, 0x39c8, 0x3a84, 0x3b34
        ]
    );
    for r in rules {
        assert!(r.every_host);
        assert_eq!((r.to, r.words.len()), (r.from + 4, 1), "{:#x}", r.from);
        // (the decoder reads up to an s_endpgm)
        let code = [r.words[0], 0xBF81_0000].map(u32::to_le_bytes).concat();
        let text = crate::gfx10::decode(&code).unwrap()[0].text(true);
        assert!(
            text.starts_with("s_mov_b32 s") && text.ends_with(", s48"),
            "{:#x}: {text}",
            r.from
        );
    }
}

/// The program's noise at a pixel. It adds 4 to the frame's number and takes the low byte of the sum.
fn noise(x: f32, y: f32, frame: u32) -> f32 {
    let shift = 5.588_238 * ((frame + 4) & 0xff) as f32;
    (52.982_918 * (0.067_110_56 * (x + shift) + 0.005_837_15 * (y + shift)).fract()).fract()
}

/// The largest gap, over a block of pixels, between a fade and the share of frames that pass it when one frame in `stride` is seen, as one place
/// of a jitter that long sees them: what of the noise stays on the screen.
fn worst_gap(stride: u32, read: fn(u32) -> u32) -> f32 {
    let mut worst = 0.0f32;
    for (x, y) in (0..64).flat_map(|y| (0..64).map(move |x| (x as f32 + 0.5, y as f32 + 0.5))) {
        for fade in [0.25, 0.5, 0.75] {
            let passes = (0..8)
                .filter(|n| fade > noise(x, y, read(n * stride)))
                .count();
            worst = worst.max((passes as f32 / 8.0 - fade).abs());
        }
    }
    worst
}

#[test]
fn the_noise_averages_to_the_fade_at_every_place_of_the_jitter() {
    for stride in [8, 16, 32] {
        let (own, whole) = (worst_gap(stride, |f| f & 7), worst_gap(stride, |f| f));
        assert!(own >= 0.75, "{stride}: {own}");
        assert!(whole <= 0.26, "{stride}: {whole}");
    }
}
