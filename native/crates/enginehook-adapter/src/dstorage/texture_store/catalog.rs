//! The texture catalog's model and report (offline tooling, no engine seam):
//! one [`Row`] per streamed texture (a page of a `.ttpf` store), the
//! aggregation over rows and the Markdown / TSV text. The walk that fills the
//! rows is [`super::catalog_scan`].

use std::collections::BTreeMap;
use std::fmt::Write as _;

use enginehook_contract::plan::Dimension;

/// One streamed texture: a page of a store, its facts from the descriptor
/// ([`super::convert_list::Facts::of_desc`]) and the cache's bytes for its units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub store: u16,
    pub page: u32,
    /// The descriptor's kind byte (1/2: 2D, 3: volume).
    pub kind: u8,
    pub dimension: &'static str,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u16,
    pub mips: u16,
    /// The descriptor's MSAA index (byte 9; 0 = one sample). The layout builder
    /// passes 0 to an engine function, so a shipped store never names another.
    pub msaa: u8,
    /// Distinct units the walk keys for the page.
    pub units: u32,
    /// Of those, units the cache holds.
    pub stored_units: u32,
    /// Converted (host) bytes and stored (compressed) bytes of the held units.
    pub raw: u64,
    pub stored: u64,
    /// Console bytes of all the page's units.
    pub console: u64,
}

pub fn dimension_name(d: Dimension) -> &'static str {
    match d {
        Dimension::Texture1D => "1d",
        Dimension::Texture2D => "2d",
        Dimension::Texture3D => "3d",
    }
}

/// The DXGI name of a host format number (the common ones; others `dxgi_N`).
pub fn format_name(f: u32) -> String {
    let n = match f {
        0 => "UNKNOWN",
        2 => "R32G32B32A32_FLOAT",
        10 => "R16G16B16A16_FLOAT",
        11 => "R16G16B16A16_UNORM",
        16 => "R32G32_FLOAT",
        24 => "R10G10B10A2_UNORM",
        26 => "R11G11B10_FLOAT",
        28 => "R8G8B8A8_UNORM",
        29 => "R8G8B8A8_UNORM_SRGB",
        34 => "R16G16_FLOAT",
        35 => "R16G16_UNORM",
        37 => "R16G16_SNORM",
        41 => "R32_FLOAT",
        49 => "R8G8_UNORM",
        51 => "R8G8_SNORM",
        54 => "R16_FLOAT",
        56 => "R16_UNORM",
        61 => "R8_UNORM",
        63 => "R8_SNORM",
        65 => "A8_UNORM",
        71 => "BC1_UNORM",
        72 => "BC1_UNORM_SRGB",
        74 => "BC2_UNORM",
        75 => "BC2_UNORM_SRGB",
        77 => "BC3_UNORM",
        78 => "BC3_UNORM_SRGB",
        80 => "BC4_UNORM",
        81 => "BC4_SNORM",
        83 => "BC5_UNORM",
        84 => "BC5_SNORM",
        87 => "B8G8R8A8_UNORM",
        91 => "B8G8R8A8_UNORM_SRGB",
        95 => "BC6H_UF16",
        96 => "BC6H_SF16",
        98 => "BC7_UNORM",
        99 => "BC7_UNORM_SRGB",
        _ => return format!("dxgi_{f}"),
    };
    n.to_owned()
}

/// Whether host format `f` is a block-compressed one (BC1..BC7, typeless
/// and view members).
pub fn is_bc(f: u32) -> bool {
    (70..=84).contains(&f) || (94..=99).contains(&f)
}

/// Size class of a texture by its larger edge.
pub fn bucket(w: u32, h: u32) -> &'static str {
    match w.max(h) {
        0..=64 => "<=64",
        65..=128 => "128",
        129..=256 => "256",
        257..=512 => "512",
        513..=1024 => "1024",
        1025..=2048 => "2048",
        2049..=4096 => "4096",
        _ => ">4096",
    }
}

const BUCKETS: [&str; 8] = ["<=64", "128", "256", "512", "1024", "2048", "4096", ">4096"];

/// Counts and bytes of a group of textures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Agg {
    pub textures: u64,
    pub units: u64,
    pub raw: u64,
    pub stored: u64,
}

impl Agg {
    pub fn add(&mut self, r: &Row) {
        self.textures += 1;
        self.units += u64::from(r.stored_units);
        self.raw += r.raw;
        self.stored += r.stored;
    }
}

/// The aggregation of all rows.
#[derive(Debug, Default)]
pub struct Summary {
    pub total: Agg,
    pub unstored_units: u64,
    pub by_format: BTreeMap<u32, Agg>,
    pub by_bucket: BTreeMap<&'static str, Agg>,
    pub by_store: BTreeMap<u16, Agg>,
    pub by_mips: BTreeMap<u16, Agg>,
    pub by_dimension: BTreeMap<&'static str, Agg>,
    /// Textures whose descriptor names an MSAA index other than 0.
    pub multisampled: u64,
    pub top: Vec<Row>,
}

pub const TOP: usize = 50;

pub fn summarize(rows: &[Row]) -> Summary {
    let mut s = Summary::default();
    for r in rows {
        s.total.add(r);
        s.unstored_units += u64::from(r.units - r.stored_units);
        s.by_format.entry(r.format).or_default().add(r);
        s.by_bucket.entry(bucket(r.width, r.height)).or_default().add(r);
        s.by_store.entry(r.store).or_default().add(r);
        s.by_mips.entry(r.mips).or_default().add(r);
        s.by_dimension.entry(r.dimension).or_default().add(r);
        s.multisampled += u64::from(r.msaa != 0);
    }
    let mut order: Vec<&Row> = rows.iter().collect();
    order.sort_by(|a, b| b.stored.cmp(&a.stored).then(a.store.cmp(&b.store)).then(a.page.cmp(&b.page)));
    s.top = order.into_iter().take(TOP).cloned().collect();
    s
}

pub const TSV_HEADER: &str = "store\tpage\tkind\tdimension\tformat\tformat_name\twidth\theight\tdepth_or_array\tmips\tmsaa\tunits\tstored_units\tconsole_bytes\traw_bytes\tstored_bytes";

pub fn tsv_line(r: &Row) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        r.store, r.page, r.kind, r.dimension, r.format, format_name(r.format), r.width, r.height, r.depth, r.mips, r.msaa, r.units, r.stored_units, r.console, r.raw, r.stored
    )
}

pub fn mib(b: u64) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

fn ratio(a: &Agg) -> f64 {
    if a.stored == 0 { 0.0 } else { a.raw as f64 / a.stored as f64 }
}

fn table<K: std::fmt::Display>(out: &mut String, head: &str, rows: impl Iterator<Item = (K, Agg)>, total: &Agg) {
    let _ = writeln!(out, "| {head} | textures | units | raw MiB | stored MiB | ratio | % of stored |");
    let _ = writeln!(out, "|---|---:|---:|---:|---:|---:|---:|");
    for (k, a) in rows {
        let pct = if total.stored == 0 { 0.0 } else { 100.0 * a.stored as f64 / total.stored as f64 };
        let _ = writeln!(out, "| {k} | {} | {} | {:.0} | {:.0} | {:.2} | {:.1} |", a.textures, a.units, mib(a.raw), mib(a.stored), ratio(&a), pct);
    }
    out.push('\n');
}

/// What the sampled codec and dedup passes found (see the scan).
#[derive(Clone, Debug, Default)]
pub struct Probe {
    /// Sample rate used for the codec estimate (percent of units).
    pub percent: u32,
    pub sampled_units: u64,
    pub sample_raw: u64,
    pub sample_stored: u64,
    /// The sample recompressed at the best-ratio level.
    pub sample_best: u64,
    /// The sample's stored bytes compressed a second time (default level).
    pub sample_twice: u64,
    /// Per format (sampled raw, stored, best, twice).
    pub by_format: BTreeMap<u32, [u64; 4]>,
    /// Dedup over the whole manifest: identical stored payloads under different
    /// keys (same raw length, stored length and checksum).
    pub dup_groups: u64,
    pub dup_extra_units: u64,
    pub dup_saved_bytes: u64,
    /// Entries of the manifest no walked unit names, and their stored bytes.
    pub orphan_units: u64,
    pub orphan_stored: u64,
    pub index_units: u64,
    pub index_stored: u64,
}

fn pct(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { 100.0 * a as f64 / b as f64 }
}

/// The Markdown report of `s` and `p` (aggregates only: no names).
pub fn markdown(s: &Summary, p: &Probe, stores: usize) -> String {
    let t = &s.total;
    let mut o = String::new();
    let _ = writeln!(o, "# Texture catalog\n");
    let _ = writeln!(
        o,
        "{} textures in {stores} stores; {} units held in the cache ({} walked units not stored). Converted {:.0} MiB, stored {:.0} MiB (ratio {:.2}).\n",
        t.textures, t.units, s.unstored_units, mib(t.raw), mib(t.stored), ratio(t)
    );
    let _ = writeln!(o, "Multisampled textures (descriptor MSAA index other than 0): {}.\n", s.multisampled);
    let _ = writeln!(o, "## Per format\n");
    let mut f: Vec<(u32, Agg)> = s.by_format.iter().map(|(k, v)| (*k, *v)).collect();
    f.sort_by(|a, b| b.1.stored.cmp(&a.1.stored));
    table(&mut o, "format", f.iter().map(|(k, v)| (format_name(*k), *v)), t);
    let _ = writeln!(o, "## Per size class (larger edge)\n");
    table(&mut o, "edge", BUCKETS.iter().filter_map(|b| s.by_bucket.get(b).map(|v| (*b, *v))), t);
    let _ = writeln!(o, "## Per dimension\n");
    table(&mut o, "dimension", s.by_dimension.iter().map(|(k, v)| (*k, *v)), t);
    let _ = writeln!(o, "## Mip count\n");
    table(&mut o, "mips", s.by_mips.iter().map(|(k, v)| (*k, *v)), t);
    let _ = writeln!(o, "## Per store\n");
    table(&mut o, "store", s.by_store.iter().map(|(k, v)| (format!("{k:02}"), *v)), t);
    let _ = writeln!(o, "## Top {TOP} textures by stored size\n");
    let _ = writeln!(o, "| # | store | page | format | size | depth | mips | units | raw MiB | stored MiB |");
    let _ = writeln!(o, "|---:|---:|---:|---|---|---:|---:|---:|---:|---:|");
    for (i, r) in s.top.iter().enumerate() {
        let _ = writeln!(
            o,
            "| {} | {} | {} | {} | {}x{} | {} | {} | {} | {:.1} | {:.1} |",
            i + 1, r.store, r.page, format_name(r.format), r.width, r.height, r.depth, r.mips, r.stored_units, mib(r.raw), mib(r.stored)
        );
    }
    o.push('\n');
    let _ = writeln!(o, "## Non-BC formats (not block-compressed textures)\n");
    let (mut raw, mut stored) = (0, 0);
    for (k, a) in s.by_format.iter().filter(|(k, _)| !is_bc(**k)) {
        raw += a.raw;
        stored += a.stored;
        let _ = writeln!(o, "- {}: {} textures, raw {:.0} MiB, stored {:.0} MiB", format_name(*k), a.textures, mib(a.raw), mib(a.stored));
    }
    let _ = writeln!(
        o,
        "\nEvery stored entry is GDeflate-compressed; these formats are the ones whose texels are not BC blocks. Non-BC formats total raw {:.0} MiB, stored {:.0} MiB ({:.1}% of all stored bytes). BC formats hold {:.0} MiB stored.\n",
        mib(raw), mib(stored), pct(stored, t.stored), mib(t.stored - stored)
    );
    let _ = writeln!(o, "## Disk codec estimate (sample)\n");
    if p.sampled_units == 0 {
        let _ = writeln!(o, "No sample taken.\n");
    } else {
        let f = |a: u64, b: u64| if b == 0 { 0.0 } else { a as f64 / b as f64 };
        let _ = writeln!(
            o,
            "Stored entries are GDeflate and may use different compression levels. A {}% sample ({} units, {:.0} MiB raw, {:.0} MiB stored) was decompressed and recompressed at the best-ratio level, and its stored bytes were compressed a second time.\n",
            p.percent, p.sampled_units, mib(p.sample_raw), mib(p.sample_stored)
        );
        let _ = writeln!(
            o,
            "- Best-ratio level: {:.1}% of the stored size (saves {:.0} MiB over the whole store, extrapolated).\n- Second pass over the stored bytes: {:.1}% of the stored size (saves {:.0} MiB, extrapolated).\n",
            100.0 * f(p.sample_best, p.sample_stored),
            mib(t.stored) * (1.0 - f(p.sample_best, p.sample_stored)),
            100.0 * f(p.sample_twice, p.sample_stored),
            mib(t.stored) * (1.0 - f(p.sample_twice, p.sample_stored)),
        );
        let _ = writeln!(o, "| format | sample raw MiB | sample stored MiB | ratio | best level / stored | second pass / stored |");
        let _ = writeln!(o, "|---|---:|---:|---:|---:|---:|");
        let mut rows: Vec<_> = p.by_format.iter().collect();
        rows.sort_by(|a, b| b.1[1].cmp(&a.1[1]));
        for (k, v) in rows {
            let _ = writeln!(o, "| {} | {:.0} | {:.0} | {:.2} | {:.3} | {:.3} |", format_name(*k), mib(v[0]), mib(v[1]), f(v[0], v[1]), f(v[2], v[1]), f(v[3], v[1]));
        }
        o.push('\n');
    }
    let _ = writeln!(o, "## Duplicates and orphans\n");
    let _ = writeln!(
        o,
        "Identical stored payloads under different keys (same raw length, stored length and checksum, over the whole manifest): {} groups, {} surplus units, {:.0} MiB that one shared copy would save ({:.1}% of stored).\n",
        p.dup_groups, p.dup_extra_units, mib(p.dup_saved_bytes), pct(p.dup_saved_bytes, p.index_stored)
    );
    let _ = writeln!(
        o,
        "Index: {} entries, {:.0} MiB stored; {} entries ({:.0} MiB) are named by no unit of the store walk (play's list or stale keys).",
        p.index_units, mib(p.index_stored), p.orphan_units, mib(p.orphan_stored)
    );
    o
}

#[cfg(test)]
#[path = "tests_catalog.rs"]
mod tests;
