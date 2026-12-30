//! Apply the shared quality preset to the ordinary runner's settings.
use super::{Opt, parse};
use vint_game::ps5_pro::PROFILE;

pub(super) fn apply(opts: &mut [Opt]) {
    for &(key, _, value) in PROFILE {
        if let Some(o) = opts
            .iter_mut()
            .find(|o| o.def.key == key && o.wanted.is_none())
        {
            o.wanted = parse(o.def, value).flatten();
        }
    }
}

#[test]
fn all_ps5_pro_values_resolve_and_explicit_choices_win() {
    let mut opts: Vec<_> = super::SETTINGS
        .iter()
        .map(|def| Opt {
            def,
            wanted: None,
            running: None,
            queued: None,
            title: None,
            env: None,
        })
        .collect();
    apply(&mut opts);
    for key in [
        "rt_directional_shadows",
        "rt_local_shadows",
        "reflection_quality",
        "texture_streaming_quality",
    ] {
        let o = opts.iter().find(|o| o.def.key == key).unwrap();
        assert_eq!(o.wanted, parse(o.def, "high").unwrap(), "{key}");
    }
    for &(key, _, value) in PROFILE {
        let o = opts
            .iter()
            .find(|o| o.def.key == key)
            .unwrap_or_else(|| panic!("{key}"));
        assert!(
            o.wanted.is_some(),
            "{key}={value}: {}",
            super::file::values(o.def)
        );
    }
    assert_eq!(
        opts.iter().filter(|o| o.wanted.is_some()).count(),
        PROFILE.len()
    );
    let i = opts
        .iter()
        .position(|o| o.def.key == "upscaler_mode")
        .unwrap();
    let quality = parse(opts[i].def, "quality").unwrap();
    opts[i].wanted = quality;
    apply(&mut opts);
    assert_eq!(opts[i].wanted, quality);
}
