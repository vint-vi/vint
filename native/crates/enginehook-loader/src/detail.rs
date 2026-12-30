use enginehook_seam::sitetable::ImageIdentity;

use crate::title_rows::{Missing, Row, row};

pub fn parse(spec: &str, range: std::ops::RangeInclusive<f32>) -> Option<f32> {
    spec.trim().parse::<f32>().ok().filter(|v| v.is_finite() && range.contains(v))
}

fn asked(var: &str, range: std::ops::RangeInclusive<f32>) -> Option<f32> {
    parse(&std::env::var(var).ok()?, range)
}

pub fn metres(scale: f32) -> f32 {
    scale.clamp(0.0, 1.0) * 950.0 + 50.0
}

/// The title's globals to keep, with the value each one gets: `(rva, value)`.
pub fn held(lod: Option<(&Row, f32)>, cull: Option<(&Row, f32)>) -> Result<Vec<(usize, f32)>, Missing> {
    let mut held = Vec::new();
    if let Some((row, s)) = lod {
        held.push((row.field("global_rva")?, s));
        held.push((row.field("metres_rva")?, metres(s)));
    }
    if let Some((row, t)) = cull {
        held.push((row.field("global_rva")?, t));
    }
    Ok(held)
}

#[cfg(windows)]
#[allow(clippy::missing_safety_doc)]
pub unsafe fn hold_asked(base: usize, size: usize, observed: &ImageIdentity) -> usize {
    let place = |name: &str| {
        let found = row(name, observed).ok().filter(|row| unsafe { row.is_in(base, size) });
        if found.is_none() {
            tracing::warn!(row = name, "detail: the title's bytes are not the ones expected (another build?); the asked value is not kept");
        }
        found
    };
    let lod = asked("ENGINEHOOK_LOD_SCALE", 0.05..=1.0).and_then(|s| Some((place("lod-scale-read")?, s)));
    let cull = asked("ENGINEHOOK_SMALL_CULL", 0.25..=16.0).and_then(|t| Some((place("small-cull-read")?, t)));
    let Ok(held) = held(lod.as_ref().map(|(row, s)| (row, *s)), cull.as_ref().map(|(row, t)| (row, *t))) else {
        return 0;
    };
    let (lod, cull) = (lod.map(|(_, s)| s), cull.map(|(_, t)| t));
    if held.iter().any(|&(at, _)| at + 4 > size) {
        return 0;
    }
    let count = held.len();
    if count == 0 {
        return 0;
    }
    tracing::info!(lod = ?lod, cull = ?cull, "detail: the title's LOD scale and small-object cull kept at the asked values");
    let spawned = std::thread::Builder::new().name("eh-detail".into()).spawn(move || {
        let mut said = 0;
        loop {
            for &(offset, value) in &held {
                let at = (base + offset) as *mut u32;
                let was = unsafe { at.read_volatile() };
                if was != value.to_bits() {
                    unsafe { at.write_volatile(value.to_bits()) };
                    if said < 16 {
                        said += 1;
                        tracing::info!(global = format_args!("{offset:#x}"), was = f32::from_bits(was), now = value, "detail: put back to the asked value");
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
    if spawned.is_err() { 0 } else { count }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::title_rows::known;

    #[test]
    fn the_reads_store_into_the_globals_held() {
        for name in ["lod-scale-read", "small-cull-read"] {
            let row = row(name, &known()).unwrap();
            assert_eq!(Ok(row.leads_to()), row.field("global_rva"), "{name}");
        }
    }

    #[test]
    fn the_scale_is_held_with_its_distance() {
        assert_eq!(metres(0.5), 525.0);
        assert_eq!(metres(1.0), 1000.0);
        let (lod, cull) = (row("lod-scale-read", &known()).unwrap(), row("small-cull-read", &known()).unwrap());
        assert_eq!(
            held(Some((&lod, 0.5)), Some((&cull, 2.0))),
            Ok(vec![(0xa15e200, 0.5), (0x6b520b0, 525.0), (0x684984c, 2.0)])
        );
        assert_eq!(held(None, None), Ok(Vec::new()));
    }

    #[test]
    fn out_of_range_values_are_not_taken() {
        assert_eq!(parse("0.5", 0.05..=1.0), Some(0.5));
        assert_eq!(parse("0", 0.05..=1.0), None);
        assert_eq!(parse("nan", 0.05..=1.0), None);
        assert_eq!(parse("20", 0.25..=16.0), None);
    }
}
