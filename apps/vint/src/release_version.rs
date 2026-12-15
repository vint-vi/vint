//! Match the launcher's RunnerAsset.ParseVersion and the ZIP packager's
//! release_date. A runner with an invalid resource cannot be updated.

pub fn parse(version: &str) -> Option<[u16; 4]> {
    let mut parts = version.split('.');
    let mut numbers = [0; 4];
    for (i, n) in numbers.iter_mut().enumerate() {
        let part = parts.next()?;
        let width_ok = match i {
            0 => part.len() == 4,
            1 | 2 => part.len() == 2,
            _ => part.len() <= 5 && !part.starts_with('0'),
        };
        if !width_ok || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *n = part.parse::<u16>().ok()?;
    }
    let [year, month, day, _] = numbers;
    let days = match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    (parts.next().is_none() && (1980..=2107).contains(&year) && (1..=days).contains(&day))
        .then_some(numbers)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn resource_matches_packager_and_launcher() {
        assert_eq!(parse("1980.01.01.1"), Some([1980, 1, 1, 1]));
        assert_eq!(parse("2000.02.29.8"), Some([2000, 2, 29, 8]));
        assert_eq!(parse("2107.12.31.65535"), Some([2107, 12, 31, 65535]));
        for invalid in [
            "1979.12.31.1",
            "2108.01.01.1",
            "2100.02.29.1",
            "2026.04.31.1",
            "2026.00.01.1",
            "2026.01.00.1",
            "2026.13.01.1",
            "2026.1.01.1",
            "2026.01.01.",
            "2026.01.01.0",
            "2026.01.01.01",
            "2026.01.01.+1",
            "2026.01.01.65536",
            "2026.01.01.1.0",
        ] {
            assert_eq!(parse(invalid), None, "{invalid}");
        }
    }
}
