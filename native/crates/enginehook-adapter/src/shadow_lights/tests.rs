//! The local-light shadow rows (decode, shape, refusals), the reads of the
//! phase object and the reason given to a light.

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, Row, decode, shape};
use super::*;

const ROWS: &str = include_str!("../../sites/shadow-lights.toml");

fn rows(table: &SiteTable) -> Vec<Row<'_>> {
    table.sites.iter().map(|s| decode(s).unwrap()).collect()
}

#[test]
fn the_rows_decode_and_other_rows_are_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    assert!(table.verify_sites().is_empty());
    let all = rows(&table);
    assert_eq!(shape(&all), Ok(()));
    let of = |form| all.iter().filter(|r| r.form == form).map(|r| (r.rva, r.target_rva)).collect::<Vec<_>>();
    assert_eq!(of(Form::Light), [(0x65_7395, 0x32A_E9F0), (0x65_73B1, 0x32A_E9F0)]);
    assert_eq!(of(Form::Static), [(0x32A_EB5C, 0x6E_E1D0)]);
    assert_eq!(of(Form::Frame), [(0x32A_ECEA, 0x6E_E1D0)]);
    for skip in 0..all.len() {
        let mut rest = all.clone();
        let row = rest.remove(skip);
        assert!(shape(&rest).is_err(), "row {skip} missing");
        rest.extend([row, row]);
        assert!(shape(&rest).is_err(), "row {skip} twice");
        let mut other = all.clone();
        other[skip].target_rva += 1;
        assert!(shape(&other).is_err(), "row {skip} aimed elsewhere");
        let mut changed = table.clone();
        changed.sites[skip].bytes[4] ^= 1;
        assert!(decode(&changed.sites[skip]).is_err(), "row {skip} changed");
    }
}

#[test]
fn a_phase_object_gives_the_titles_decision() {
    let mut words = vec![0u32; 0x1620 / 4];
    words[CACHE_ENTRY / 4] = u32::MAX;
    words[RECORD / 4] = 2;
    words[(RECORD + RECORD_RADIUS) / 4] = 7;
    words[(RECORD + 0x4C) / 4] = 9;
    // Fields between the type and the radius do not make another light.
    words[(RECORD + 4) / 4] = 55;
    let at = words.as_ptr() as usize;
    // SAFETY: a live synthetic object, here and below.
    let d = unsafe { decision(at) };
    let mut record = [0; 18];
    (record[0], record[1], record[17]) = (2, 7, 9);
    assert_eq!(d, Decision { cached: false, redraw: false, casters: false, record });
    words[CACHE_ENTRY / 4] = 83;
    words[STATE / 4] = 0x0103;
    // SAFETY: as above.
    let d = unsafe { decision(words.as_ptr() as usize) };
    assert_eq!((d.cached, d.redraw, d.casters), (true, true, true));
    words[STATE / 4] = 0x0202;
    // SAFETY: as above.
    let d = unsafe { decision(words.as_ptr() as usize) };
    assert_eq!((d.redraw, d.casters), (false, false));
}

#[test]
fn a_redraw_has_one_reason() {
    let d = |cached, redraw, casters| Decision { cached, redraw, casters, record: [0; 18] };
    assert_eq!(redraw_class(&d(true, true, true), false), Class::LightChanged);
    assert_eq!(redraw_class(&d(true, true, false), true), Class::LightStill);
    assert_eq!(redraw_class(&d(true, false, true), true), Class::Casters);
    assert_eq!(redraw_class(&d(true, false, false), true), Class::Sway);
    assert_eq!(class(&d(true, true, true), false), Class::Reused);
    assert_eq!(class(&d(false, false, false), false), Class::Uncached);
    assert_eq!(class(&d(false, false, false), true), Class::UncachedStill);
    assert_eq!([(true, true), (false, true), (false, false)].map(|(s, a)| frame_part(s, a)), [Part::Second, Part::All, Part::Dynamic]);
}
