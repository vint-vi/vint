//! Per-program experiments. Changing a pass on one program must not make
//! the application regenerate a complete pipeline history. The effective
//! additions are part of that program's rules digest in by_hash::rules_for.

use super::{
    OPT_COMPACT_MATH, OPT_LATE_BROADCAST, OPT_PROVEN_OFFSETS, OPT_SELECTIVE_BROADCAST,
    OPT_SINGLE_BROADCAST, OPT_TABLE_SHIFTS, OPT_TABLE_WORDS, OPT_UMAX_SHIFT, OPT_WIDE_SMEM,
};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// This one is deliberately absent from VINT_SHADER_OPT. The host can
/// spend seconds compiling some programs with this transformation.
pub(super) const JOIN_EDGES: u32 = 4194304;
/// Collapse repeated guards on mesh attribute fetches, per program only.
pub(super) const MESH_GUARDS: u32 = 1 << 13;
/// Widen aligned, dynamically indexed pixel scalar reads, per program only.
pub(super) const PIXEL_RECORDS: u32 = 1 << 14;
/// Share the host bias bound across fixed scalar reads. Per program only.
pub(super) const BOUNDED_BIAS: u32 = 1 << 30;
/// Share integer address arithmetic across compute branches, per program only.
pub(super) const SHARE_OFFSETS: u32 = 1 << 31;
const ALLOWED: u32 = OPT_COMPACT_MATH
    | MESH_GUARDS
    | PIXEL_RECORDS
    | SHARE_OFFSETS
    | BOUNDED_BIAS
    | OPT_LATE_BROADCAST
    | OPT_TABLE_WORDS
    | OPT_PROVEN_OFFSETS
    | JOIN_EDGES
    | OPT_WIDE_SMEM
    | OPT_TABLE_SHIFTS
    | OPT_UMAX_SHIFT
    | OPT_SELECTIVE_BROADCAST
    | OPT_SINGLE_BROADCAST
    | super::OPT_SHORT_EXITS
    | super::OPT_ZERO_PAIRS;

/// VINT_SHADER_TUNE=0123456789abcdef=0x40000,fedcba9876543210=524288
/// Only additive, exact passes are selectable here. Ignore an invalid
/// specification as a whole so a typo cannot leave a partial selection.
fn parse(spec: &str) -> Option<BTreeMap<u64, u32>> {
    let mut table = BTreeMap::new();
    if spec.trim().is_empty() {
        return Some(table);
    }
    for item in spec.split(',') {
        let (name, value) = item.trim().split_once('=')?;
        if name.len() != 16 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let hash = u64::from_str_radix(name, 16).ok()?;
        let mask = if let Some(hex) = value.strip_prefix("0x") {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            value.parse::<u32>().ok()?
        };
        if mask & !ALLOWED != 0 || table.insert(hash, mask).is_some() {
            return None;
        }
    }
    Some(table)
}

pub(super) fn extra(hash: u64) -> u32 {
    static TABLE: OnceLock<BTreeMap<u64, u32>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let spec = std::env::var("VINT_SHADER_TUNE").unwrap_or_default();
        parse(&spec).unwrap_or_else(|| {
            eprintln!("VINT_SHADER_TUNE ignored, expected distinct 16-hex-digit hashes and supported pass masks");
            BTreeMap::new()
        })
    });
    let Some(&mask) = table.get(&hash) else {
        return 0;
    };
    let mut extra = mask & !super::shader_opt();
    if extra & JOIN_EDGES != 0 && !super::join_edges() {
        extra &= !JOIN_EDGES;
    }
    extra
}

thread_local! {
    static EXTRA: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static KERNEL: std::cell::Cell<Option<super::LightingKernel>> = const { std::cell::Cell::new(None) };
}

pub(super) fn with_kernel<T>(kernel: super::LightingKernel, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<super::LightingKernel>);
    impl Drop for Restore {
        fn drop(&mut self) {
            KERNEL.set(self.0);
        }
    }
    let _restore = Restore(KERNEL.replace(Some(kernel)));
    f()
}

pub(super) fn direct_probe() -> bool {
    KERNEL.get() == Some(super::LightingKernel::Probe)
}

pub(super) struct Scope(u32);

impl Drop for Scope {
    fn drop(&mut self) {
        EXTRA.set(self.0);
    }
}

pub(super) fn enter(hash: u64) -> Scope {
    // Preserve existing table promotions, which can affect the root layout.
    let kernel = match KERNEL.get() {
        Some(super::LightingKernel::Probe) => SHARE_OFFSETS | super::OPT_SHORT_EXITS,
        Some(super::LightingKernel::Gather) => BOUNDED_BIAS,
        None => return Scope(EXTRA.replace(extra(hash))),
    };
    Scope(EXTRA.replace(extra(hash) | kernel | OPT_PROVEN_OFFSETS | OPT_WIDE_SMEM))
}

/// Translation in this thread only. The process-wide cache key always
/// uses shader_opt() alone, even inside a nested translation.
#[inline]
pub(super) fn options() -> u32 {
    super::shader_opt() | EXTRA.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_deterministic_and_does_not_enable_approximate_forms() {
        let a = parse("0000000000000001=0x40000,FFFFFFFFFFFFFFFF=524288").unwrap();
        let b = parse("ffffffffffffffff=0x80000, 0000000000000001=262144").unwrap();
        assert_eq!(a, b);
        assert_eq!(a[&1], OPT_COMPACT_MATH);
        assert_eq!(
            parse("0000000000000001=16777216").unwrap()[&1],
            OPT_TABLE_SHIFTS
        );
        assert_eq!(a[&u64::MAX], OPT_LATE_BROADCAST);
        assert_eq!(
            parse("0000000000000001=0x40200000").unwrap()[&1],
            BOUNDED_BIAS | OPT_PROVEN_OFFSETS
        );
        assert_eq!(
            parse("0000000000000001=0x80000000").unwrap()[&1],
            SHARE_OFFSETS
        );
        assert!(parse("0000000000000001=0x100000000").is_none());
        assert_eq!(
            parse("0000000000000001=0x24000000").unwrap()[&1],
            super::super::OPT_ZERO_PAIRS | OPT_SELECTIVE_BROADCAST
        );
        assert_eq!(
            parse("0000000000000001=0xc000000").unwrap()[&1],
            OPT_SINGLE_BROADCAST | OPT_SELECTIVE_BROADCAST
        );
        assert_eq!(
            parse("0000000000000001=0x4080000").unwrap()[&1],
            OPT_SELECTIVE_BROADCAST | OPT_LATE_BROADCAST
        );
        assert_eq!(
            parse("0000000000000001=0x2800000").unwrap()[&1],
            OPT_UMAX_SHIFT | OPT_WIDE_SMEM
        );
        assert_eq!(
            parse("0000000000000001=8388608").unwrap()[&1],
            OPT_WIDE_SMEM
        );
        assert_eq!(
            parse("0000000000000001=0x600000").unwrap()[&1],
            OPT_PROVEN_OFFSETS | JOIN_EDGES
        );
        assert!(parse("a=0x40000").is_none());
        assert_eq!(parse("0000000000000001=8192").unwrap()[&1], MESH_GUARDS);
        assert_eq!(parse("0000000000000001=16384").unwrap()[&1], PIXEL_RECORDS);
        assert!(parse("0000000000000001=256").is_none());
        assert!(parse("0000000000000001=0x40000,0000000000000001=0").is_none());
        assert!(parse("0000000000000001=0x40000,x").is_none());
        assert!(parse("").unwrap().is_empty());
    }
}
