use std::collections::HashSet;

use vint_game::prompts::{PadControl, icon_labels, use_bound_keys, use_driving_keys};
use vint_game::settings::{BLOCK_SIZE, Kind, SETTINGS, Target, size_of};
use vint_game::{KNOWN_BUILDS, hooks::hooks, identify, mips::mips};

#[test]
fn build_tables_require_the_complete_digest() {
    for build in KNOWN_BUILDS {
        let digest = build.blake3.to_ascii_uppercase();
        assert_eq!(digest.len(), 64);
        assert_eq!(identify(&digest).unwrap().blake3, build.blake3);
        assert_eq!(hooks(&digest).unwrap().blake3, build.blake3);
        assert_eq!(mips(&digest).unwrap().blake3, build.blake3);
        for unknown in [&digest[..16], &format!("{digest}0"), &"0".repeat(64)] {
            assert!(identify(unknown).is_none());
            assert!(hooks(unknown).is_none());
            assert!(mips(unknown).is_none());
        }
    }
}

#[test]
fn choices_are_unambiguous_and_fields_fit_the_block() {
    let mut keys = HashSet::new();
    let mut used = [false; BLOCK_SIZE];
    for setting in SETTINGS {
        let key = setting.key;
        assert!(keys.insert(key.to_ascii_lowercase()), "{key}");
        assert_eq!(
            setting.target.in_block(),
            setting.target.layer_default().is_none(),
            "{key}"
        );
        assert!(!setting.choices.is_empty(), "{key}");
        for (i, choice) in setting.choices.iter().enumerate() {
            assert!(choice.value.is_finite(), "{key}");
            assert!(!choice.text.eq_ignore_ascii_case("default"), "{key}");
            for other in &setting.choices[..i] {
                assert!(!choice.text.eq_ignore_ascii_case(other.text), "{key}");
                assert!((choice.value - other.value).abs() >= 1e-4, "{key}");
            }
        }
        let mut claim = |at, len| {
            for byte in &mut used[at..at + len] {
                assert!(!*byte, "overlap at {key}");
                *byte = true;
            }
        };
        match setting.target {
            Target::Field { at, kind } => claim(at, if kind == Kind::Bool { 1 } else { 4 }),
            Target::OutputSize {
                width_at,
                height_at,
            } => {
                claim(width_at, 4);
                claim(height_at, 4);
                for choice in setting.choices {
                    let (w, h) = size_of(choice.value);
                    assert_eq!(format!("{w}x{h}"), choice.text);
                }
            }
            Target::Language => {
                for choice in setting.choices {
                    assert_eq!(
                        vint_core::i18n::language_tag(choice.text),
                        Some(choice.text)
                    );
                }
            }
            _ => {}
        }
    }
}

// Binding registration lasts for the process. Keep this out of the unit
// tests that draw the default keyboard layout.
#[test]
fn driving_prompts_fall_back_to_on_foot_keys_until_registered() {
    assert!(use_bound_keys(vec![(PadControl::A, vec![b'Z'])]));
    assert_eq!(icon_labels(true), [(30, vec!["Z"])]);
    assert!(use_driving_keys(vec![(PadControl::A, vec![b'K'])]));
    assert_eq!(icon_labels(true), [(30, vec!["K"])]);
    assert_eq!(icon_labels(false), [(30, vec!["Z"])]);
}
