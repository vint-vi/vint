//! The two offline add-ons used by shared saves. Both hosts use the same
//! selection, including the original all-or-nothing launch setting.

const ULTIMATE: &str = "9PN4LLBR8RCH";
const VINTAGE: &str = "9PLVSSH8849X";

/// Match only complete durable IDs. The original runner enabled both unless
/// VINT_OWNED_ADDONS was exactly "0".
pub fn owns_durable(store_id: Option<&str>) -> bool {
    selected(store_id, std::env::var("VINT_OWNED_ADDONS").ok().as_deref())
}

fn selected(store_id: Option<&str>, selection: Option<&str>) -> bool {
    match selection {
        Some("0") => false,
        Some("ultimate") => store_id == Some(ULTIMATE),
        Some("vintage") => store_id == Some(VINTAGE),
        _ => matches!(store_id, Some(ULTIMATE | VINTAGE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_legacy_modes_and_individual_packs_are_exact() {
        for (selection, ultimate, vintage) in [
            (None, true, true),
            (Some("1"), true, true),
            (Some("0"), false, false),
            (Some("ultimate"), true, false),
            (Some("vintage"), false, true),
        ] {
            assert_eq!(selected(Some("9PN4LLBR8RCH"), selection), ultimate);
            assert_eq!(selected(Some("9PLVSSH8849X"), selection), vintage);
            for other in [
                None,
                Some(""),
                Some("9PN4LLBR8RC"),
                Some("9PLVSSH8849X/0010"),
            ] {
                assert!(!selected(other, selection));
            }
        }
    }
}
