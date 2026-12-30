use super::*;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_decode_into_the_scanners_facts() {
    let table = table();
    let rows: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    assert_eq!(shape(&rows), Ok(()));
    let facts = place(&rows, 0x1_0000_0000);
    assert_eq!(facts.queue_id, (0, 0x534));
    let role = |rva: usize| enginehook_telemetry::roles::of_stack(&[0x1_0000_0000 + rva], &facts.entries);
    assert_eq!(role(0x23c_f104), Some(Role::Render));
    assert_eq!(role(0x43c_4314), Some(Role::Record));
    assert_eq!(role(0x221_c300), Some(Role::Jobs0));
    assert_eq!(role(0x221_5eca), None, "the shared start thunk names nobody");
}

#[test]
fn a_missing_or_changed_row_is_refused() {
    let table = table();
    let rows: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    // The three audio rows share a role: only the last one missing is a hole.
    for skip in rows.iter().enumerate().filter(|(_, r)| !matches!(r, Row::Entry { role: Role::Audio, .. })).map(|(i, _)| i) {
        let mut rest = rows.clone();
        rest.remove(skip);
        assert!(shape(&rest).is_err(), "row {skip} missing");
    }
    let mut twice = rows.clone();
    twice.push(rows[0]);
    assert!(shape(&twice).is_err(), "overlapping entries");
    for at in 0..table.sites.len() {
        let mut changed = table.clone();
        changed.sites[at].bytes[0] ^= 1;
        assert!(decode(&changed.sites[at]).is_err(), "row {at}");
    }
}
