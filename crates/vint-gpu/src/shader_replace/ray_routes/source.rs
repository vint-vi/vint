//! Shared by the pinned build-time transformation and differential tests.
use anyhow::{Context, Result, ensure};

pub(super) const ID: &str = "f22a76fcb967ee59";
const CONTROL: &str = "0c4bf35e821eeb5d79274fd2e5386a1f78044dcd4002a61d1e3ef76890666d22";
const BEGIN: &str = "bool _1946 = 0u == _1941;";
const END: &str = "uint _3997;";
const ENTER: &str = "uint _2128;";
const SITE4: &str = "bool _2013 =";
const SITE5: &str = "bool _2203 =";

fn unique(text: &str, token: &str) -> Result<usize> {
    let mut matches = text.match_indices(token);
    let (at, _) = matches.next().with_context(|| format!("missing {token}"))?;
    ensure!(matches.next().is_none(), "ambiguous {token}");
    Ok(at)
}

fn section<'a>(text: &'a str, first: &str, end: &str) -> Result<&'a str> {
    let start = unique(text, first)?;
    let stop = unique(text, end)?;
    ensure!(start < stop, "reversed {first} and {end}");
    Ok(&text[start..stop])
}

fn traversal<'a>(text: &'a str, guard: &str, end: &str) -> Result<&'a str> {
    let site = unique(text, guard)?;
    let start = text[..site].rfind("_48[").context("far stack write")?;
    Ok(&text[start..unique(text, end)?])
}

#[cfg(test)]
pub(super) fn control() -> String {
    include_str!("../../../../../shaders/replace/f22a76fcb967ee59.compute.hlsl")
        .replace("\r\n", "\n")
}

/// A = (_1946 || _1947). In the A arm, site 4 runs exactly when _448.
/// In the other arm _2128 = _442 and site 5 runs if (_1936 | _442) == 0.
/// _448 is precisely (_442 == 0). The sites are disjoint per lane.
/// Both walks use the same TLAS, ray, flags and cap. In site 4 the extra
/// front-face condition reduces to the same test under A && _448.
pub(super) fn merge(text: &str) -> Result<String> {
    ensure!(
        blake3::hash(text.as_bytes()).to_hex().as_str() == CONTROL,
        "unsupported ray source"
    );
    let block = section(text, BEGIN, END)?;
    let four = traversal(block, SITE4, "uint _4173;")?;
    let five = traversal(block, SITE5, "uint _4168;")?;
    let status4 = section(block, "bool _2049;", "bool _2054 =")?;
    let status5 = section(block, "bool _2217;", "bool _2222 =")?;
    let validity = |part: &str| {
        part.lines()
            .nth(1)
            .and_then(|l| l.split_once(" = "))
            .map(|(_, test)| test.to_owned())
    };
    ensure!(validity(four).is_some() && validity(four) == validity(five));
    for body in [four, five] {
        unique(
            body,
            "{float3(_658, _661, _664), 0.0f, float3(_460, _471, _476), 10000.0f}",
        )?;
        unique(body, ".TraceRayInline(_38, 2u, 255u,")?;
        unique(body, ".Abort();")?;
        unique(body, ".CommitNonOpaqueTriangleHit();")?;
    }

    // Retain each lane's original SRV read before traversal. Neither
    // branch speculates a read of the other branch's record.
    let a = section(block, "uint _1972 =", "uint _4174;")?;
    let b = section(block, "uint _2132 =", "uint _4169;")?;
    let read_a = a.replacen("uint _1972 =", "_1972 =", 1);
    let read_b = b.replacen("uint _2162 =", "_2162 =", 1);
    let joined = format!(
        r#"
        uint _1972 = 0u, _2162 = 0u;
        if (_1946 || _1947) {{ {read_a} }} else {{ {read_b} }}
        uint joinedFront = 1176256512u;
        bool joinedHit = false, joinedCap = false, joinedExit = false, joinedFlag = false;
        float joinedT = 0.0f;
        if (_448 && (_1946 || _1947 || _1936 == 0u))
        {{
            {five}
            {status5}
            joinedFront = _2208;
            joinedHit = _2217;
            joinedCap = _capped5;
            joinedExit = _3987;
            joinedFlag = _4452;
            joinedT = _2218;
        }}
        {ENTER}"#
    );
    // Keep all downstream material selection, hit testing, stores,
    // barriers and bin counting unchanged.
    let merged = block
        .replacen(a, "", 1)
        .replacen(b, "", 1)
        .replacen(four, "uint _2019 = joinedFront; bool _capped4 = joinedCap, _3983 = joinedExit, _4449 = joinedFlag;\n", 1)
        .replacen(five, "uint _2208 = joinedFront; bool _capped5 = joinedCap, _3987 = joinedExit, _4452 = joinedFlag;\n", 1)
        .replacen(status4, "bool _2049 = joinedHit; float _2050 = joinedT;\n", 1)
        .replacen(status5, "bool _2217 = joinedHit; float _2218 = joinedT;\n", 1)
        .replacen(ENTER, &joined, 1);
    unique(&merged, ".TraceRayInline(_38, 2u, 255u,")?;
    Ok(text.replacen(block, &merged, 1))
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Variant {
    Original,
    Joined,
    MissingSite,
    LateCap,
}

/// Use the actual two shader regions for the comparison. Only the root
/// bindings and lane inputs are synthetic. Capture the complete ordered
/// candidate stream, including the candidate that reaches the cap.
#[cfg(test)]
pub(super) fn probe(variant: Variant) -> Result<String> {
    let source = control();
    let source = if variant == Variant::Original {
        source
    } else {
        merge(&source)?
    };
    let mut block = section(&source, BEGIN, END)?.to_owned();
    match variant {
        Variant::MissingSite => {
            block = block.replace("_1946 || _1947 || _1936 == 0u", "_1946 || _1947")
        }
        Variant::LateCap => block = block.replace("_cap <= _2206", "_cap < _2206"),
        _ => {}
    }
    for (object, count) in [("_1984", "_2017"), ("_2174", "_2206")] {
        let trace = format!("{object}.TraceRayInline(");
        if !block.contains(&trace) {
            continue;
        }
        let increment = format!("{count} += 1u;");
        unique(&block, &increment)?;
        block = block.replacen(&trace, &format!("issued++; {trace}"), 1)
            .replacen(&increment, &format!(r#"
                if (events < 8u)
                    result.Store4(row + 64u + 16u * events, uint4(
                        {object}.CandidateInstanceID(), {object}.CandidatePrimitiveIndex(),
                        asuint({object}.CandidateTriangleRayT()), uint({object}.CandidateTriangleFrontFace())));
                events++;
                {increment}"#), 1);
    }
    block = block.replace("_48[", "admitted++; _48[")
        .replacen("bool _2054 =", "result.Store4(row + 16u, uint4(4u | (uint(_2049) << 8u), uint(_capped4), _2049 ? asuint(_2050) : 0u, _2019)); bool _2054 =", 1)
        .replacen("bool _2222 =", "result.Store4(row + 16u, uint4(5u | (uint(_2217) << 8u), uint(_capped5), _2217 ? asuint(_2218) : 0u, _2208)); bool _2222 =", 1);
    Ok(include_str!("probe.hlsl").replace("/* SITES */", &block))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_query_merge_preserves_other_sites_and_rejects_unpinned_source() -> Result<()> {
        let input = control();
        let trial = merge(&input)?;
        ensure!(merge(&(input.clone() + "\n")).is_err());
        ensure!(input.matches(".TraceRayInline(").count() == 5);
        ensure!(trial.matches(".TraceRayInline(").count() == 4);
        ensure!(input.split_once(BEGIN).unwrap().0 == trial.split_once(BEGIN).unwrap().0);
        ensure!(input.split_once(END).unwrap().1 == trial.split_once(END).unwrap().1);
        for (v, n) in [(Variant::Original, 2), (Variant::Joined, 1)] {
            let text = probe(v)?;
            ensure!(text.matches(".TraceRayInline(").count() == n);
            ensure!(text.matches("events++;").count() == n);
        }
        Ok(())
    }
}
