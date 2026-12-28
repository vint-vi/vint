//! Optional command boundaries inside phase 1. The usual pipeline mark
//! starts at bind, before input, target and descriptor preparation.
use super::{Cow, HostList, OnceLock, SCOPE, marked, pipeline, profiling};
use crate::pipeline::host::HostPipeline;

fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| {
        if !profiling() {
            return 0;
        }
        match std::env::var("VINT_LIGHTING_PROFILE").as_deref() {
            Ok("1") => 1,
            Ok("2") => 2,
            Ok("3") => 3,
            _ => 0,
        }
    })
}

pub(super) fn enabled() -> bool {
    mode() != 0
}

pub(super) fn counts() -> bool {
    mode() >= 2
}

pub(super) fn count_command(scope: Option<&str>, name: &str) -> bool {
    should_count(scope, name, mode() == 3)
}

fn should_count(scope: Option<&str>, name: &str, draws_only: bool) -> bool {
    if lighting(scope) {
        return command_matches(name, draws_only);
    }
    // The classified pass runs in the water phase. Only these explicitly
    // bracketed commands get counters, never ordinary work from that phase.
    !draws_only
        && (name.starts_with("direct/indirect-dispatch/")
            || name.starts_with("direct/indirect-native-dispatch/")
            || name.starts_with("direct/indirect-resolved-dispatch/"))
        && name.contains(" | compute ")
}

// Keep timestamps on all commands, but spare the many compute dispatches
// the serialising statistics queries when measuring material coverage.
fn command_matches(name: &str, draws_only: bool) -> bool {
    name.starts_with("lit/")
        && name.contains(" | ")
        && (!draws_only
            || matches!(
                name.split('/').nth(1),
                Some(
                    "draw"
                        | "indexed"
                        | "mesh"
                        | "indirect-draw"
                        | "indirect-material-draw"
                        | "indirect-rows-draw"
                        | "indirect-paired-draw"
                        | "indirect-resolved-draw"
                        | "indirect-indexed"
                        | "indirect-mesh"
                )
            ))
}

fn lighting(scope: Option<&str>) -> bool {
    matches!(scope, Some("phase 1: lighting" | "phase 1"))
}

/// Remember the actual variant even if intervening layer marks replace
/// the bind mark. A list can be recorded again by another worker.
pub(crate) fn bind(list: &HostList, p: &HostPipeline) {
    if enabled() && lighting(SCOPE.get()) {
        list.zones.marks().lighting_program = Some(pipeline(p));
    }
}

pub(crate) struct End<'a>(&'a HostList, Option<&'static str>);

impl Drop for End<'_> {
    fn drop(&mut self) {
        // Zero cannot match a regular mark. Force both boundaries even
        // when the next call uses exactly the same PSO and dimensions.
        marked(
            &self.0.list,
            &self.0.zones,
            0,
            self.1,
            Cow::Borrowed(if lighting(self.1) {
                "lit/tail"
            } else {
                "direct/tail"
            }),
        );
    }
}

fn start<'a>(list: &'a HostList, name: impl FnOnce() -> String) -> Option<End<'a>> {
    if !enabled() {
        return None;
    }
    let scope = SCOPE.get();
    if !lighting(scope) {
        return None;
    }
    marked(&list.list, &list.zones, 0, scope, Cow::Owned(name()));
    Some(End(list, scope))
}

pub(crate) fn command<'a>(list: &'a HostList, kind: &str, [x, y, z]: [u32; 3]) -> Option<End<'a>> {
    start(list, || {
        let marks = list.zones.marks();
        let program = marks.lighting_program.as_deref().unwrap_or("unknown");
        format!("lit/{kind}/{x}x{y}x{z} | {program}")
    })
}

/// The signature dimensions are max records, stride in bytes and whether
/// a count buffer is present. Group counts come only from pipeline statistics.
pub(crate) fn classified<'a>(
    list: &'a HostList,
    native: bool,
    shape: [u32; 3],
    program: &str,
) -> Option<End<'a>> {
    let kind = if native {
        "indirect-native-dispatch"
    } else {
        "indirect-dispatch"
    };
    kernel(list, kind, shape, program)
}

/// Bracket an opted-in direct pass outside lighting without counting it
/// against phase 1 or issuing pipeline statistics queries in another scope.
pub(crate) fn direct<'a>(
    list: &'a HostList,
    native: bool,
    compact: bool,
    shape: [u32; 3],
    program: &str,
) -> Option<End<'a>> {
    let kind = if compact {
        "compact-dispatch"
    } else if native {
        "native-dispatch"
    } else {
        "dispatch"
    };
    kernel(list, kind, shape, program)
}

pub(crate) fn kernel<'a>(
    list: &'a HostList,
    kind: &str,
    [x, y, z]: [u32; 3],
    program: &str,
) -> Option<End<'a>> {
    if !enabled() {
        return None;
    }
    let scope = SCOPE.get();
    if lighting(scope) {
        return command(list, kind, [x, y, z]);
    }
    let name = format!("direct/{kind}/{x}x{y}x{z} | compute {program}");
    marked(&list.list, &list.zones, 0, scope, Cow::Owned(name));
    Some(End(list, scope))
}

pub(crate) fn clamp(list: &HostList, (kind, stride, records): (u32, u32, u32)) -> Option<End<'_>> {
    start(list, || format!("lit/clamp/{kind}x{stride}x{records}"))
}

pub(crate) fn barrier<'a>(
    list: &'a HostList,
    kind: &str,
    globals: usize,
    textures: usize,
) -> Option<End<'a>> {
    start(list, || format!("lit/{kind}/{globals}x{textures}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn material_queries_skip_dispatches_and_setup() {
        for kind in [
            "draw",
            "indexed",
            "mesh",
            "indirect-draw",
            "indirect-material-draw",
            "indirect-rows-draw",
            "indirect-paired-draw",
            "indirect-resolved-draw",
            "indirect-indexed",
            "indirect-mesh",
        ] {
            assert!(super::command_matches(
                &format!("lit/{kind}/1x2x3 | draws: pixel a"),
                true
            ));
        }
        for name in [
            "lit/dispatch/1x2x3 | compute a",
            "lit/indirect-part/1x2x3 | compute a",
            "lit/tail",
        ] {
            assert!(!super::command_matches(name, true));
        }
    }

    #[test]
    fn classified_counts_include_only_the_named_record_in_the_water_phase() {
        let scope = Some("phase 11: scene, water");
        for op in [
            "indirect-dispatch",
            "indirect-native-dispatch",
            "indirect-resolved-dispatch",
        ] {
            let name = format!("direct/{op}/1x12x0 | compute 982f3cccd5c04294");
            assert!(super::should_count(scope, &name, false));
            assert!(!super::should_count(scope, &name, true));
        }
        assert!(!super::should_count(scope, "direct/tail", false));
        assert!(!super::should_count(scope, "compute other", false));
    }

    #[test]
    fn only_the_lighting_scope_counts_regular_commands() {
        assert!(super::lighting(Some("phase 1: lighting")));
        assert!(super::lighting(Some("phase 1")));
        assert!(!super::lighting(Some("phase 11: scene, water")));
        assert!(!super::lighting(None));
        assert!(!super::count_command(
            Some("phase 15: scene, post effects"),
            "direct/native-dispatch/60x34x1 | compute fd46520032208bed"
        ));
        let scope = Some("phase 1: lighting");
        assert!(super::count_command(
            scope,
            "lit/indirect-part/2x8x1 | compute a"
        ));
        assert!(!super::count_command(scope, "lit/clamp/1x16x4"));
        assert!(!super::count_command(scope, "lit/tail"));
        assert!(!super::count_command(
            None,
            "lit/dispatch/1x1x1 | compute a"
        ));
    }
}
