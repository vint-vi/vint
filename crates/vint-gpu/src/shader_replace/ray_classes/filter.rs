//! Recognise only the exact five-line float class decoder used by the
//! pinned ray programs. Keep its original value capture and reject a class
//! number with any other consumer. No float operations or new live inputs.

use std::collections::HashMap;

fn symbol(text: &str) -> Option<&str> {
    let suffix = text.strip_prefix('_')?;
    (!suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())).then_some(text)
}

fn decoder<'a>(lines: &[&'a str]) -> Option<(&'a str, &'a str)> {
    let [exp, all, zero, kind, class] = *lines else {
        return None;
    };
    let body = class.strip_prefix("uint ")?;
    if !body.contains("4194304u") {
        return None;
    }
    let name = |line: &'a str, ty: &str| symbol(line.strip_prefix(ty)?.split_once(" = ")?.0);
    let e = name(exp, "uint ")?;
    let a = name(all, "bool ")?;
    let z = name(zero, "bool ")?;
    let k = name(kind, "uint ")?;
    let c = name(class, "uint ")?;
    let raw = symbol(exp.split_once(" = (")?.1.split_once(" >> ")?.0)?;
    (exp == format!("uint {e} = ({raw} >> 23u) & 255u;")
        && all == format!("bool {a} = {e} == 255u;")
        && zero == format!("bool {z} = ({raw} & 8388607u) == 0u;")
        && kind == format!("uint {k} = {a} ? 9u : (({e} == 0u) ? ({z} ? 6u : 7u) : 8u);")
        && class == format!(
            "uint {c} = ((!{z}) && {a}) ? uint(({raw} & 4194304u) != 0u) : ((({raw} >> 31u) != 0u) ? (11u - {k}) : {k});"
        ))
    .then_some((c, raw))
}

/// Counts are (decoders, NaN tests, infinity tests). Only masks 3 and
/// 516 merge both signs. Using the magnitude of the original integer bits
/// covers both kinds of NaN, without quieting or flushing any values.
pub fn rewrite(source: &str, expected: (usize, usize, usize)) -> Option<String> {
    let rows: Vec<_> = source.lines().map(str::trim).collect();
    let mut uses = HashMap::new();
    for token in source.split(|c: char| !(c == '_' || c.is_ascii_alphanumeric())) {
        if symbol(token).is_some() {
            *uses.entry(token).or_insert(0usize) += 1;
        }
    }
    let mut text = source.to_owned();
    let mut counts = (0, 0, 0);
    for lines in rows.windows(5) {
        let Some((class, raw)) = decoder(lines) else {
            continue;
        };
        // Capture at the same point, even if the original source word
        // came from a branch. Apply the mask at each use to retain the
        // reviewed instruction placement. DXC folds the dead declarations.
        let nan = format!("((3u >> {class}) & 1u) != 0u");
        let inf = format!("((516u >> {class}) & 1u) != 0u");
        let n = text.matches(nan.as_str()).count();
        let i = text.matches(inf.as_str()).count();
        if n + i == 0 || uses.get(class) != Some(&(1 + n + i)) {
            return None;
        }
        text = text
            .replacen(lines[4], &format!("uint {class} = {raw};"), 1)
            .replace(&nan, &format!("(({class} & 2147483647u) > 2139095040u)"))
            .replace(&inf, &format!("(({class} & 2147483647u) == 2139095040u)"));
        counts.0 += 1;
        counts.1 += n;
        counts.2 += i;
    }
    (counts == expected && counts.0 != 0).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_class_rewrite_requires_exact_decoder_masks_and_all_uses() {
        let source = include_str!("probe.hlsl");
        let rewritten = rewrite(source, (1, 1, 1)).unwrap();
        assert!(rewritten.contains("((_6 & 2147483647u) > 2139095040u)"));
        assert!(rewritten.contains("((_6 & 2147483647u) == 2139095040u)"));
        for invalid in [
            source.replace("11u - _5", "10u - _5"),
            source.replace(">> 23u", ">> 22u"),
            source.replace("3u >> _6", "1u >> _6"),
            source.replace("516u >> _6", "512u >> _6"),
            source.replace("uint _6 =", "uint _7 ="),
            source.replace("(_1 & 4194304u)", "(_2 & 4194304u)"),
            format!("{source}\nuint observed = _6;"),
        ] {
            assert!(rewrite(&invalid, (1, 1, 1)).is_none());
        }
        assert!(rewrite(source, (1, 1, 2)).is_none());
        assert!(rewrite(&rewritten, (1, 1, 1)).is_none());
    }
}
