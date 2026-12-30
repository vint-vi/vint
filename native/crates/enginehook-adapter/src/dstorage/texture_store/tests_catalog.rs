use super::*;

fn row(store: u16, page: u32, format: u32, w: u32, h: u32, mips: u16, raw: u64, stored: u64) -> Row {
    Row { store, page, kind: 1, dimension: "2d", format, width: w, height: h, depth: 1, mips, msaa: 0, units: 3, stored_units: 2, raw, stored, console: raw }
}

#[test]
fn buckets_and_formats() {
    assert_eq!(bucket(64, 4), "<=64");
    assert_eq!(bucket(100, 2000), "2048");
    assert_eq!(bucket(8192, 1), ">4096");
    assert!(is_bc(98) && is_bc(71) && !is_bc(28) && !is_bc(61));
    assert_eq!(format_name(98), "BC7_UNORM");
    assert_eq!(format_name(1234), "dxgi_1234");
}

#[test]
fn summary_adds_up_and_ranks() {
    let rows = vec![row(0, 0, 98, 2048, 2048, 12, 4000, 1000), row(0, 1, 28, 64, 64, 7, 100, 90), row(1, 0, 98, 512, 512, 10, 300, 100)];
    let s = summarize(&rows);
    assert_eq!(s.total, Agg { textures: 3, units: 6, raw: 4400, stored: 1190 });
    assert_eq!(s.unstored_units, 3);
    assert_eq!(s.by_format[&98].stored, 1100);
    assert_eq!(s.by_bucket["2048"].textures, 1);
    assert_eq!(s.by_store[&1].raw, 300);
    assert_eq!(s.by_mips[&7].textures, 1);
    assert_eq!(s.top[0].stored, 1000);
    assert_eq!(s.top.len(), 3);
    assert_eq!(s.multisampled, 0);
    let mut msaa = rows[0].clone();
    msaa.msaa = 1;
    assert_eq!(summarize(&[msaa]).multisampled, 1);
}

#[test]
fn tsv_has_header_columns() {
    let line = tsv_line(&row(2, 5, 98, 256, 128, 9, 10, 5));
    assert_eq!(line.split('\t').count(), TSV_HEADER.split('\t').count());
    assert!(line.starts_with("2\t5\t1\t2d\t98\tBC7_UNORM\t256\t128\t1\t9\t0\t"));
}

#[test]
fn markdown_names_no_assets_and_reports_sections() {
    let rows = vec![row(0, 0, 98, 2048, 2048, 12, 4000, 1000), row(0, 1, 28, 64, 64, 7, 100, 90)];
    let s = summarize(&rows);
    let p = Probe { percent: 2, sampled_units: 1, sample_raw: 400, sample_stored: 100, sample_best: 90, sample_twice: 99, by_format: BTreeMap::from([(98, [400, 100, 90, 99])]), dup_groups: 1, dup_extra_units: 2, dup_saved_bytes: 50, index_units: 4, index_stored: 1190, ..Probe::default() };
    let m = markdown(&s, &p, 1);
    for h in ["## Per format", "## Per size class", "## Mip count", "## Per store", "## Top 50", "## Non-BC formats", "## Disk codec estimate", "## Duplicates"] {
        assert!(m.contains(h), "{h}");
    }
    assert!(m.contains("R8G8B8A8_UNORM: 1 textures"));
    assert!(m.contains("1 groups, 2 surplus units"));
    assert!(m.contains("Multisampled textures (descriptor MSAA index other than 0): 0."));
}
