use enginehook_seam::sitetable::{ImageIdentity, SiteTable};

use super::*;

/// A buffer holding exactly the rows' bytes at their RVAs.
fn image_of(table: &SiteTable) -> Vec<u8> {
    let end = table.sites.iter().map(|s| s.rva.unwrap() as usize + s.bytes.len()).max().unwrap();
    let mut image = vec![0u8; end];
    for site in &table.sites {
        let at = site.rva.unwrap() as usize;
        image[at..at + site.bytes.len()].copy_from_slice(&site.bytes);
    }
    image
}

#[test]
fn every_row_decodes_to_its_engine_decision_or_fact() {
    let table = table().expect("table");
    let rows: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).expect("row")).collect();
    let facts: Vec<(Kind, usize, usize)> = rows.iter().map(|r| (r.kind, r.rva, r.target_rva)).collect();
    assert_eq!(
        facts,
        [
            (Kind::Patch(Role::SlotCreate), 0x501f233, 0x501f530),
            (Kind::Patch(Role::SlotConstruct), 0xe9c60, 0x501f1a0),
            (Kind::Patch(Role::Ready), 0x4fd2387, 0x4fd26e0),
            (Kind::Patch(Role::Block), 0x4fd23e8, 0x122ce0),
            (Kind::Patch(Role::Finalise), 0x122091, 0x43c4bf0),
            (Kind::Patch(Role::FlushView), 0x43c52a6, 0x4ecc4f0),
            (Kind::Fact(Fact::LayoutTable), 0x122d21, 0x9c3e1d0),
            (Kind::Fact(Fact::SlotTable), 0x122ea2, 0x9c3e108),
            (Kind::Fact(Fact::PendingHead), 0x1230ae, 0x9c3d808),
            (Kind::Fact(Fact::DoneHead), 0x1230c6, 0x9c3d818),
            (Kind::Fact(Fact::DoneTail), 0x1230d0, 0x9c3d820),
            (Kind::Fact(Fact::Release), 0x1230a1, 0x221c130),
            (Kind::Fact(Fact::BatchSeq), 0x1230ea, 0x1940c0),
            (Kind::Fact(Fact::FileOffset), 0x122eee, 0x4ed31e0),
            (Kind::Fact(Fact::StreamSource), 0x122f00, 0x55c4fe0),
            (Kind::Fact(Fact::DescriptorInit), 0x501f1f6, 0x164db0),
            (Kind::Fact(Fact::ResourceReplace), 0x43c4f8a, 0x5454ca0),
            (Kind::Fact(Fact::PageLocks), 0x10870a, 0x9c3d840),
            (Kind::Fact(Fact::LockAcquire), 0x108721, 0x4b40),
            (Kind::Fact(Fact::LockRelease), 0x10876d, 0x4d9dab0),
        ]
    );
    shape(&rows).expect("one row per role and fact");
    let f = facts_of(&rows);
    assert_eq!((f.layout_table, f.texture_update, f.submit), (0x1_0000 + 0x9c3e1d0, 0x1_0000 + 0x501f530, 7));
    assert_eq!(f.slot_construct, 0x1_0000 + 0x501f1a0);
    assert_eq!(f.descriptor_init, 0x1_0000 + 0x164db0);
    assert_eq!(f.resource_replace, 0x1_0000 + 0x5454ca0, "the eviction's deferred release");
    assert_eq!((f.page_locks, f.lock_acquire, f.lock_release), (0x1_0000 + 0x9c3d840, 0x1_0000 + 0x4b40, 0x1_0000 + 0x4d9dab0));
}

fn facts_of(rows: &[Row<'_>]) -> engine::Facts {
    super::facts(rows, 0x1_0000, 7).unwrap()
}

#[test]
fn a_target_that_disagrees_with_the_bytes_is_refused() {
    for (from, to) in [("target_rva = 0x122ce0", "target_rva = 0x122ce5"), ("target_rva = 0x9c3d818", "target_rva = 0x9c3d810")] {
        let text = ROWS.replace(from, to);
        let table = SiteTable::parse(&text).expect("parses");
        let refused = table.sites.iter().map(decode).filter_map(Result::err).collect::<Vec<_>>();
        assert_eq!(refused.len(), 1, "{from}");
        assert_eq!(refused[0].name(), "texture-stream-site-row");
    }
}

#[test]
fn an_unknown_role_or_fact_is_refused() {
    for (from, to) in [("role = \"ready\"", "role = \"page-retire\""), ("fact = \"done-tail\"", "fact = \"window\"")] {
        let text = ROWS.replace(from, to);
        let table = SiteTable::parse(&text).expect("parses");
        assert!(table.sites.iter().map(decode).any(|r| r.is_err_and(|e| e.name() == "texture-stream-site-row")));
    }
}

#[test]
fn a_missing_or_doubled_row_fails_the_shape() {
    let table = table().expect("table");
    let rows: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    assert_eq!(shape(&rows[1..]).unwrap_err().name(), "texture-stream-site-row");
    assert_eq!(shape(&rows[..rows.len() - 1]).unwrap_err().name(), "texture-stream-site-row");
    let doubled = [&rows[..], &rows[..1]].concat();
    assert_eq!(shape(&doubled).unwrap_err().name(), "texture-stream-site-row");
}

#[test]
fn the_audit_accepts_matching_bytes_and_refuses_a_changed_window() {
    let table = table().expect("table");
    let mut image = image_of(&table);
    let report = audit(&image, &table.image);
    assert!(report.accepted());
    // Only the six call-redirects write code.
    assert_eq!(report.rows.iter().filter(|r| r.patches).count(), 6);
    image[0x4fd23e8 + 2] ^= 0xFF;
    let report = audit(&image, &table.image);
    assert!(!report.accepted());
    let bad: Vec<_> = report.rows.iter().filter(|r| r.verdict.is_err()).map(|r| r.name.as_str()).collect();
    assert_eq!(bad, ["drain_block"]);
}

#[test]
fn the_audit_refuses_another_image() {
    let table = table().expect("table");
    let image = image_of(&table);
    let other = ImageIdentity { blake3: "00".repeat(32), sha256: String::new(), size: table.image.size };
    assert_eq!(audit(&image, &other).whole.unwrap_err().name(), "texture-stream-image-mismatch");
}

#[test]
fn install_refuses_before_any_write_without_the_submit_or_on_changed_bytes() {
    let table = table().expect("table");
    let mut image = image_of(&table);
    let base = image.as_mut_ptr() as usize;
    let before = image.clone();
    assert_eq!(install_table(&table, base, &table.image, 0).unwrap_err().name(), "texture-stream-submit-unresolved");
    image[0x122d21] ^= 1;
    let changed = image.clone();
    assert_eq!(install_table(&table, base, &table.image, 7).unwrap_err().name(), "texture-stream-site-bytes");
    assert_eq!(image, changed);
    assert_ne!(image, before);
}
