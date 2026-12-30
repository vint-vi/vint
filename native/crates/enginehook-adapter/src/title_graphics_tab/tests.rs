use enginehook_seam::sitetable::SiteTable;
use enginehook_settings::group::State;
use enginehook_settings::knobs::{KNOBS, Kind, Knob, by_key};
use enginehook_settings::model::Applies;

use super::decode::*;
use super::hooks::Entry;
use super::*;

const ROWS: &str = include_str!("../../sites/title-graphics-tab.toml");
/// Where the collection is in the test's wrappers.
const AT: usize = 0x450;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn knob(key: &str) -> (usize, &'static Knob) {
    let index = by_key(key).expect("a setting of the table");
    (index, &KNOBS[index])
}

fn tab() -> Tab {
    let table = table();
    let found = table.sites.iter().find_map(|row| match decode(row).unwrap().what {
        What::Redirect { tab, .. } => tab,
        _ => None,
    });
    found.expect("the row that adds the tab")
}

#[test]
fn the_rows_are_the_contracts() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|row| decode(row).unwrap()).collect();
    assert!(shape(&rows).is_ok());
    let calls: Vec<_> = rows
        .iter()
        .filter_map(|row| match row.what {
            What::Redirect { call, callee, .. } => Some((row.rva, call, callee)),
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        [
            (0x23a5665, Call::AddTab, 0x23a5790),
            (0xc3f5fb, Call::Text, 0x37580d0),
            (0x375d28c, Call::Text, 0x37580d0),
            (0x131d111, Call::Changed, 0x23a7a20),
            (0x23a6ffc, Call::Restore, 0x2320120),
            (0x23a7110, Call::Restore, 0x2320120),
        ]
    );
    assert_eq!(tab().id, enginehook_settings::knobs::joaat("Graphics"));
}

#[test]
fn a_wrong_row_a_missing_one_and_another_image_are_refused() {
    for site in 0..table().sites.len() {
        let mut wrong = table();
        wrong.sites[site].bytes[1] ^= 1;
        assert_eq!(decode(&wrong.sites[site]).err(), Some(BAD_ROW));
        let mut short = table();
        short.sites.remove(site);
        assert_eq!(install_table(&short, 0, &short.image), Err(BAD_ROW));
    }
    let table = table();
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, 0, &other), Err(BAD_IMAGE));
}

#[test]
fn the_tab_has_the_76_rows_of_the_hidden_menu() {
    assert_eq!(members().count(), 76);
    // No two share a place: the offset alone tells which one a row is.
    for index in members() {
        assert_eq!(at_offset(KNOBS[index].offset as usize), Some(index));
    }
    assert_eq!(at_offset(0x20), None, "a row of the Display tab");
}

#[test]
fn every_text_is_there_once_and_says_what_matters() {
    let tab = tab();
    let texts = super::texts::all(&tab);
    let text = |key: u32| texts[&key].to_str().unwrap();
    assert_eq!((text(tab.name), text(tab.advanced_section), text(tab.ultra)), ("Graphics", "Advanced Graphics", "Ultra"));
    // The keys do not collide: one per name and one per description.
    let own: usize = members()
        .map(|i| 2 + if KNOBS[i].state.adjustable() && matches!(KNOBS[i].kind, Kind::Choices(_)) { KNOBS[i].kind.count() } else { 0 })
        .sum();
    assert_eq!(texts.len(), own + 7);
    for index in members() {
        let knob = &KNOBS[index];
        assert_eq!(text(super::texts::name_key(index)), knob.label.english());
        let every = std::iter::once(None).chain((0..knob.kind.count() as u8).map(Some));
        for about in every.map(|choice| text(super::texts::about_key(index, choice))) {
            // `~` starts one of the title's own text marks.
            assert!(about.is_ascii() && !about.contains('~') && about.starts_with(knob.about.english()), "{about}");
            match knob.state {
                State::Works => {
                    assert_eq!(about.contains("Advanced: "), knob.advanced.is_some(), "{about}");
                    assert_eq!(about.contains("next start"), knob.applies == Applies::NextLaunch, "{about}");
                }
                state => assert!(about.contains(state.why().unwrap()), "{about}"),
            }
        }
    }
    let (taa, _) = knob("taa");
    assert!(text(super::texts::about_key(taa, Some(0))).contains("Now: Off."));
}

#[test]
fn a_text_entry_answers_as_the_engines_do() {
    let entry = Entry::new(c"Trees".to_owned());
    let (got, text, flags) = entry.ask();
    assert_eq!((got, flags), (1, [0; 4]));
    // SAFETY: the entry's own text, which it still holds.
    assert_eq!(unsafe { std::ffi::CStr::from_ptr(text) }, c"Trees");
}

#[test]
fn a_change_goes_at_least_one_choice_its_way() {
    let real = |value: f32| value.to_bits();
    let label = |key: &str, from: u32, to: u32| {
        let kind = knob(key).1.kind;
        step(kind, from, to).and_then(|choice| kind.label(choice)).unwrap_or("-")
    };
    // The title's own steps of 0.05, 1 and 0.1 are smaller than ours.
    assert_eq!(label("draw_distance", real(0.75), real(0.8)), "1 (default)");
    assert_eq!(label("draw_distance", real(1.0), real(0.95)), "0.75");
    assert_eq!(label("water_reflection_width", 512, 513), "1024");
    assert_eq!(label("water_reflection_width", 512, 511), "256");
    assert_eq!(label("water_reflection_width", 1024, 1025), "-", "nothing beyond");
    assert_eq!(label("screen_space_sun", real(0.0), real(0.1)), "0.25");
    // A long drag lands on the nearest one.
    assert_eq!(label("water_reflection_width", 1024, 300), "256");
    assert_eq!(label("vehicle_detail_bias", real(0.5), real(0.1)), "0 (default)");
    // Levels: the title offers two more values than we do.
    assert_eq!(label("trees", 2, 3), "Ultra");
    assert_eq!(label("trees", 3, 4), "-");
    assert_eq!(label("grass_sun_occlusion", 2, 3), "-");
}

#[test]
fn a_request_of_the_titles_own_keeps_our_members() {
    let (trees, _) = knob("trees");
    let (rt, _) = knob("rt_sun");
    let (tinted, member) = knob("tinted_alpha_occlusion");
    let wrapper = |value: u32| {
        let mut bytes = vec![0xAA; 0x6F8];
        members().for_each(|index| write(&mut bytes, AT, index, value));
        bytes
    };
    let (current, asked) = (wrapper(1), wrapper(0));
    let of = |bytes: &[u8]| [trees, rt, tinted].map(|index| read(bytes, AT, index).unwrap());
    // Nothing waits: what runs now, whatever the screen holds.
    let mut plain = asked.clone();
    keep_ours(&mut plain, &current, None, None, AT);
    assert_eq!(of(&plain), [1, 1, 1]);
    // A change of ours still on its way is not lost.
    let (mut queued, mut parked) = (current.clone(), current.clone());
    write(&mut queued, AT, trees, 2);
    write(&mut parked, AT, tinted, 0);
    let mut both = asked.clone();
    keep_ours(&mut both, &current, Some(&queued), Some(&parked), AT);
    assert_eq!(of(&both), [2, 1, 0]);
    // Members of other tabs, and the byte beside a one-byte member, stay.
    let mut other = asked;
    other[AT + 0x20] = 7;
    keep_ours(&mut other, &current, None, None, AT);
    assert_eq!((other[AT + 0x20], other[AT + member.offset as usize + 1]), (7, 0xAA));
}

mod screen;
