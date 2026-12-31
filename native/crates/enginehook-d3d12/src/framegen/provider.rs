//! The signed generation DLL can offer both series on one adapter. Keep
//! AMD's order within a series, independent of the upscaling model.

/// Accept bare versions and the SDK's "FSR 4.0.2 *" driver spelling.
pub(super) fn version(name: &str) -> Option<&str> {
    let name = name.trim();
    let value = name.strip_prefix("FSR").unwrap_or(name).trim_start();
    let value = value.strip_suffix('*').unwrap_or(value).trim_end();
    let mut parts = value.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    if !(major == "4" || (major == "3" && minor == "1")) {
        return None;
    }
    value
        .split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
        .then_some(value)
}

/// A requested version is a strict diagnostic pin. Do not silently fall
/// back to a different family when testing a specific provider.
pub(super) fn candidates<'a>(
    available: &'a [(u64, String)],
    request: Option<&str>,
) -> Vec<(u64, &'a str)> {
    let pin = request.map(str::trim).filter(|s| {
        !s.is_empty() && !s.eq_ignore_ascii_case("default") && !s.eq_ignore_ascii_case("auto")
    });
    let mut choices = Vec::new();
    for family in ["4", "3.1"] {
        for (id, name) in available {
            let Some(v) = version(name) else { continue };
            let matches =
                |ask: &str| v == ask || v.strip_prefix(ask).is_some_and(|s| s.starts_with('.'));
            if matches(family) && pin.is_none_or(matches) {
                choices.push((*id, v));
                break;
            }
        }
    }
    choices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefer_four_even_when_three_is_first_and_keep_the_runtime_order() {
        let versions = [
            (1, "3.1.6".into()),
            (2, "FSR 4.0.2 *".into()),
            (3, "4.0.1".into()),
        ];
        for auto in [None, Some(""), Some("default"), Some("Auto")] {
            assert_eq!(candidates(&versions, auto), [(2, "4.0.2"), (1, "3.1.6")]);
        }
        assert_eq!(candidates(&versions[..1], None), [(1, "3.1.6")]);
        assert_eq!(candidates(&versions[1..], None), [(2, "4.0.2")]);
        assert_eq!(candidates(&versions, Some(" 3.1 ")), [(1, "3.1.6")]);
        assert_eq!(candidates(&versions, Some("3.1.6")), [(1, "3.1.6")]);
        assert_eq!(candidates(&versions, Some("4.0.1")), [(3, "4.0.1")]);
        assert!(candidates(&versions, Some("3.1.4")).is_empty());
        assert!(candidates(&versions[1..], Some("3.1")).is_empty());
    }

    #[test]
    fn match_whole_components_only() {
        for name in [
            "40.0.2", "3.10.1", "3.2.4", "4", "4.", "4..2", "3.1.6x", "?", "",
        ] {
            assert_eq!(version(name), None, "{name}");
        }
        let available = [(1, "3.1.60".into()), (2, "3.1.4".into())];
        assert!(candidates(&available, Some("3.1.6")).is_empty());
        assert!(candidates(&available, Some("4")).is_empty());
        assert!(candidates(&[], None).is_empty());
    }
}
