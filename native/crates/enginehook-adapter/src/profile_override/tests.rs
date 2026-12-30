//! The rows, the plan, the values and the write.

use enginehook_seam::sitetable::{SiteEntry, SiteTable};
use enginehook_settings::model::Language;

use enginehook_settings::knobs::{self, KNOB_COUNT, Store};

use super::decode::{APPLY_ENTRY, Layout, Values, in_wrapper, plan, record_member, store_of, values, write, write_start};
use super::{BAD_ROW, SEAM};

const ROWS: &str = include_str!("../../sites/profile-override.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_decode_into_the_plan() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert!(table.image.is_known());
    let rows: Vec<&SiteEntry> = table.by_seam(SEAM).collect();
    assert_eq!(rows.len(), 4);
    let plan = plan(&rows).expect("the plan");
    assert_eq!(plan.apply_rva, 0x1d70c40);
    assert_eq!(plan.apply_bytes, APPLY_ENTRY);
    // Root at +0x10 in a wrapper, `general` at +0x3F0, `language` at +0x24.
    assert_eq!(plan.layout.language, 0x424);
    // `hud.subtitles` as the title's profile load writes it, "on" = 2.
    assert_eq!(plan.layout.subtitles, 0x360);
    assert_eq!(plan.layout.subtitles_on, 2);
}

#[test]
fn a_missing_or_doubled_row_is_refused() {
    let table = table();
    let rows: Vec<&SiteEntry> = table.by_seam(SEAM).collect();
    assert_eq!(plan(&rows[..3]), Err(BAD_ROW));
    let doubled = [rows[0], rows[0], rows[1], rows[2], rows[3]];
    assert_eq!(plan(&doubled), Err(BAD_ROW));
}

#[test]
fn a_record_or_store_of_another_shape_is_refused() {
    let root = hex("48391c8c400400008005100000006000000040010000a8020000f0030000");
    assert_eq!(record_member(&root, 0x8c1c_3948, 4), Some(0x3f0));
    assert_eq!(record_member(&root, 0x6337_d6af, 4), None, "another record");
    assert_eq!(record_member(&root, 0x8c1c_3948, 5), None, "past the window");
    assert_eq!(store_of(&hex("b802000000898660030000")), Some((0x360, 2)));
    assert_eq!(store_of(&hex("b802000000898e60030000")), None, "another register");
    assert_eq!(store_of(&hex("b80200000089866003")), None);
}

#[test]
fn the_values_are_the_titles_codes_and_on_value() {
    let layout = Layout { language: 0x424, subtitles: 0x360, subtitles_on: 2 };
    // Seen in the title's own profiles: `it` and `ru`.
    assert_eq!(values(&layout, Language::Italian, true), Some(Values { language: 0x16e0_b732, subtitles: 2 }));
    assert_eq!(values(&layout, Language::Russian, false), Some(Values { language: 0xcf07_9985, subtitles: 0 }));
    assert_eq!(values(&layout, Language::Auto, true), None, "auto is resolved first");
    for language in Language::ALL.into_iter().filter(|l| *l != Language::Auto) {
        assert!(values(&layout, language, true).is_some());
    }
}

#[test]
fn the_write_lands_on_the_two_members_only() {
    let layout = Layout { language: 0x424, subtitles: 0x360, subtitles_on: 2 };
    let mut wrapper = vec![0xAAu8; 0x6f8];
    assert!(write(&mut wrapper, &layout, Values { language: 0x16e0_b732, subtitles: 2 }));
    assert_eq!(&wrapper[0x424..0x428], &0x16e0_b732u32.to_le_bytes());
    assert_eq!(&wrapper[0x360..0x364], &2u32.to_le_bytes());
    assert_eq!(wrapper.iter().filter(|b| **b != 0xAA).count(), 8, "only the two members change");
    let mut short = vec![0u8; 0x400];
    assert!(!write(&mut short, &layout, Values { language: 1, subtitles: 2 }));
}

#[test]
fn the_start_members_land_at_their_place_in_the_wrapper_only() {
    let index = knobs::by_key(knobs::VARIABLE_RATE_SHADING).expect("the row");
    for (choice, value) in [(None, 0u8), (Some(0), 0), (Some(1), 1)] {
        let mut choices = [None; KNOB_COUNT];
        choices[index] = choice;
        let start: Vec<Store> = knobs::start_stores(&choices, |_| None);
        let bytes: usize = start.iter().map(|s| usize::from(s.width)).sum();
        let start = in_wrapper(start, 0x450, 0x6f8).expect("inside a wrapper");
        let mut wrapper = vec![0xAAu8; 0x6f8];
        assert!(write_start(&mut wrapper, &start));
        assert_eq!(wrapper[0x619], value, "vrsEnabled at +0x450 +0x1C9");
        assert_eq!(wrapper.iter().filter(|b| **b != 0xAA).count(), bytes);
    }
    let store = |offset, width| vec![Store { offset, value: 1, width, deferred: false }];
    assert!(in_wrapper(store(0x2a7, 1), 0x450, 0x6f8).is_some(), "the last byte");
    assert_eq!(in_wrapper(store(0x2a8, 1), 0x450, 0x6f8), None);
    assert_eq!(in_wrapper(store(0x2a5, 4), 0x450, 0x6f8), None);
    assert_eq!(in_wrapper(store(u32::MAX, 1), 0x450, 0x6f8), None);
    assert_eq!(in_wrapper(store(0, 2), 0x450, 0x6f8), None, "no member of two bytes");
    assert!(!write_start(&mut [0; 4], &store(4, 1)));
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex")).collect()
}

#[cfg(windows)]
#[test]
fn the_audit_refuses_what_the_install_plan_refuses() {
    use enginehook_seam::sitetable::ImageIdentity;
    let identity = |t: &SiteTable| ImageIdentity {
        blake3: t.image.blake3.clone(),
        sha256: t.image.sha256.clone(),
        size: t.image.size,
    };
    let table = table();
    let end = |e: &SiteEntry| e.rva.expect("rva") as usize + e.bytes.len();
    let mut image = vec![0u8; table.sites.iter().map(end).max().expect("rows")];
    for entry in &table.sites {
        image[end(entry) - entry.bytes.len()..end(entry)].copy_from_slice(&entry.bytes);
    }
    let report = super::install::audit_table(&table, &image, &identity(&table));
    assert!(report.accepted(), "{:?}", report.whole);
    assert_eq!(report.rows.iter().filter(|row| row.patches).count(), 1, "only the apply is written");
    // A member index past the record: every row still verifies on its own,
    // the plan does not.
    let wrong = SiteTable::parse(&ROWS.replace("language_member = 6", "language_member = 7")).expect("parses");
    let report = super::install::audit_table(&wrong, &image, &identity(&wrong));
    assert!(report.rows.iter().all(|row| row.verdict.is_ok()));
    assert_eq!(report.whole, Err(BAD_ROW));
    // A changed byte at a compared row.
    let mut changed = image.clone();
    changed[0x1d6fec4] ^= 1;
    assert!(!super::install::audit_table(&table, &changed, &identity(&table)).accepted());
}
