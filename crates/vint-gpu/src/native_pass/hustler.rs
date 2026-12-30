//! Native counterparts of vint-shader's Hustler history and noise rules.
//! Reuse the exact same bindings. The program and its translated fallback
//! must pass the usual identity checks before any of these PSOs are built.

use std::sync::LazyLock;

type Code = &'static [u8];

#[derive(Default, Clone, Copy)]
struct Settings {
    gi: bool,
    reflections: bool,
}

static ACTIVE: LazyLock<Settings> = LazyLock::new(|| {
    let on = |name| cfg!(test) && std::env::var(name).as_deref() == Ok("1");
    Settings {
        gi: on("VINT_HUSTLER_GI") && on("VINT_NATIVE_TEMPORAL"),
        reflections: on("VINT_HUSTLER_REFLECTIONS") && on("VINT_NATIVE_MASKS"),
    }
});

pub(in crate::native_pass) fn direct(shader: &str, control: Code) -> Code {
    active().code(shader, None).unwrap_or(control)
}

pub(in crate::native_pass) fn compact(
    shader: &str,
    control: Code,
    tiled: bool,
    roots: bool,
) -> Code {
    active()
        .code(shader, Some((tiled, roots)))
        .unwrap_or(control)
}

fn active() -> Settings {
    #[cfg(test)]
    if FIXTURE.get() {
        return Settings {
            gi: true,
            reflections: true,
        };
    }
    *ACTIVE
}

#[cfg(test)]
thread_local! {
    static FIXTURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// Exercise the production selectors without changing process-wide settings.
#[cfg(all(test, windows))]
pub(in crate::native_pass) fn fixtures(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    shader: &str,
    samplers: &[windows::Win32::Graphics::Direct3D12::D3D12_STATIC_SAMPLER_DESC],
) -> anyhow::Result<(Code, Vec<crate::native_pass::compact::Pass>)> {
    use crate::native_pass::compact::Pass;
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            FIXTURE.set(false);
        }
    }
    assert!(!FIXTURE.replace(true));
    let _reset = Reset;
    let mut passes = Vec::new();
    for create in [Pass::fixture, Pass::tile_fixture] {
        passes.push(create(device, shader, samplers)?);
        let mut roots = create(device, shader, samplers)?;
        roots.enable_fixture_windows(device, samplers)?;
        passes.push(roots);
    }
    Ok((direct(shader, &[]), passes))
}

macro_rules! shader {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/hustler_", $name, ".dxil"))
    };
}

impl Settings {
    fn code(self, shader: &str, compact: Option<(bool, bool)>) -> Option<Code> {
        match shader {
            "34fb51b8a0312e82" if self.gi => Some(match compact {
                None => shader!("temporal"),
                Some((false, false)) => shader!("compact_temporal"),
                Some((true, false)) => shader!("compact_tile_temporal"),
                Some((false, true)) => shader!("compact_roots_temporal"),
                Some((true, true)) => shader!("compact_roots_tile_temporal"),
            }),
            "f0c91b4d2578f5bf" if self.reflections => Some(match compact {
                None => shader!("masks"),
                Some((false, false)) => shader!("compact_masks"),
                Some((true, false)) => shader!("compact_tile_masks"),
                Some((false, true)) => shader!("compact_roots_masks"),
                Some((true, true)) => shader!("compact_roots_tile_masks"),
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
#[test]
fn hustler_variants_cover_both_direct_kernels_and_every_compact_layout() {
    let gi = Settings {
        gi: true,
        reflections: false,
    };
    let reflections = Settings {
        gi: false,
        reflections: true,
    };
    let both = Settings {
        gi: true,
        reflections: true,
    };
    let mut hashes = std::collections::HashSet::new();
    for (program, enabled, disabled) in [
        (&super::TEMPORAL, gi, reflections),
        (&super::MASKS, reflections, gi),
    ] {
        let id = &program.source[..16];
        for binding in [
            None,
            Some((false, false)),
            Some((true, false)),
            Some((false, true)),
            Some((true, true)),
        ] {
            for off in [Settings::default(), disabled] {
                assert!(off.code(id, binding).is_none());
            }
            let code = enabled.code(id, binding).unwrap();
            assert!(code.starts_with(b"DXBC"));
            assert_ne!(code, program.code);
            assert_eq!(both.code(id, binding), Some(code));
            assert!(hashes.insert(blake3::hash(code)));
        }
    }
    assert_eq!(hashes.len(), 10);
    for p in &super::PROGRAMS[2..] {
        assert!(both.code(&p.source[..16], None).is_none());
    }
    assert!(
        both.code("2dc364df5d3278b8", Some((false, false)))
            .is_none()
    );
}
