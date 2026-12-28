//! Keep each query and cap intact. Only a nearer hit with the matching
//! material class consumes the instance ID. Bit 12 takes precedence,
//! then bit 11, then bits 14..17, then bit 9.
use anyhow::{Context, Result, ensure};

pub(super) fn classify(source: &str) -> Result<String> {
    let mut text = source.to_owned();
    for (start, end, remove, body) in [
        (
            "bool _1782 =",
            "_1644 = 1u;",
            "uint _1749 = _1618.CandidateInstanceID();",
            r#"uint material3 = _1780 & 0x3da00u;
                   _1646 = _1645; _1648 = _1647;
                   [branch] if ((material3 & 0x1800u) == 0x800u && _1747 < asfloat(_1647)) {
                       _1646 = 1u + (1023u & _1618.CandidateInstanceID()); _1648 = _1748;
                   }
                   uint _1808 = _1642 | _1748;
                   _1643 = (material3 & 0x1000u) ? asuint(((_1808 & 2147483647u) == 0u) ? asfloat(_1808) : min(asfloat(_1642), _1747)) : _1642;
                   if (material3 == 0u) _1618.CommitNonOpaqueTriangleHit();
                   _1642 = _1643;
                   "#,
        ),
        (
            "uint _1326 =",
            "_1220 = _1221;",
            "uint _1293 = _1183.CandidateInstanceID();",
            r#"uint material1 = _1325 & 0x3da00u;
                   _1221 = _1220; _1223 = _1222;
                   [branch] if (material1 == 0x200u && _1291 < asfloat(_1220)) {
                       _1221 = asuint(_1291); _1223 = 1023u & _1183.CandidateInstanceID();
                   }
                   if (material1 == 0u) _1183.CommitNonOpaqueTriangleHit();
                   "#,
        ),
        (
            "bool _1853 =",
            "_1528 = _1529;",
            "uint _1819 = _1492.CandidateInstanceID();",
            r#"uint material2 = _1851 & 0x3da00u;
                    _1529 = _1528;
                    _1533 = _1532;
                    _1535 = _1534;
                    _1537 = _1536;
                    _1539 = _1538;
                    _1541 = _1540;
                    uint _1922 = _1530 | _1818;
                    _1531 = (material2 & 0x1000u) ? asuint(((_1922 & 2147483647u) == 0u) ? asfloat(_1922) : min(asfloat(_1530), _1817)) : _1530;
                    bool takeID9 = material2 == 0x200u && _1817 < asfloat(_1528);
                    bool takeID11 = (material2 & 0x1800u) == 0x800u && _1817 < asfloat(_1538);
                    [branch] if (takeID9 || takeID11) {
                        uint instance = _1492.CandidateInstanceID() & 1023u;
                        _1529 = takeID9 ? _1818 : _1528;
                        _1535 = takeID9 ? instance : _1534;
                        _1537 = takeID11 ? instance + 1u : _1536;
                        _1539 = takeID11 ? _1818 : _1538;
                    }
                    if ((material2 & 0x1800u) == 0u && (material2 & 0x3c000u) != 0u) {
                        uint bit17 = material2 & 0x20000u;
                        _1541 = (bit17 << 14u) | _1540;
                        if (_1817 < asfloat(_1532)) {
                            _1533 = _1818;
                            if (bit17 == 0u) {
                                _1541 = (((_1541 & 2147483648u) | _1826) | (2147450880u & (_1823 << 15u))) | 16384u;
                            }
                        }
                    }
                    if (material2 == 0u) _1492.CommitNonOpaqueTriangleHit();
                    "#,
        ),
    ] {
        for marker in [start, end, remove] {
            ensure!(
                text.matches(marker).count() == 1,
                "unrecognized classifier marker {marker}"
            );
        }
        let i = text.find(start).context("material start")?;
        let j = text.find(end).context("material end")?;
        ensure!(i < j);
        text.replace_range(i..j, body);
        text = text.replacen(remove, "", 1);
    }
    Ok(text)
}
