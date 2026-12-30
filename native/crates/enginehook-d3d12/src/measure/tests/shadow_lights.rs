//! The local-light shadow sums: tags, reasons, the still test and the rows.

use super::*;

#[test]
fn every_class_and_part_has_its_own_tag() {
    let mut tags: Vec<usize> = Class::ALL.iter().flat_map(|c| Part::ALL.map(|p| cell(*c, p) + 1)).collect();
    tags.sort_unstable();
    assert_eq!(tags, (1..TAGS).collect::<Vec<_>>());
}

/// One test: the sums are the process's.
#[test]
fn a_light_is_summed_under_the_reason_its_part_names() {
    take();
    // Outside a part nothing is counted.
    mesh(Some(7));
    draw();
    light(Class::Reused, false, || {
        part(Part::Static, Some(Class::Casters), || {
            assert_eq!(usize::from(tag()), cell(Class::Casters, Part::Static) + 1);
            mesh(Some(40));
            mesh(None);
        });
        assert_eq!(tag(), 0);
        part(Part::Dynamic, None, draw);
    });
    light(Class::Reused, false, || part(Part::Dynamic, None, || ()));
    // The second pass is no further light.
    light(Class::Uncached, true, || part(Part::Second, None, draw));
    let p = take();
    assert_eq!(p.lights[Class::Casters as usize], (1, 0));
    assert_eq!(p.lights[Class::Reused as usize], (1, 1));
    assert_eq!(p.lights[Class::Uncached as usize], (0, 0));
    let of = |c, k| Sums { ns: 0, ..p.parts[cell(c, k)] };
    assert_eq!(of(Class::Casters, Part::Static), Sums { parts: 1, meshes: 2, bound: 40, others: 0, most: 2, ns: 0 });
    assert_eq!(of(Class::Casters, Part::Dynamic), Sums { parts: 1, others: 1, most: 1, ..Sums::default() });
    assert_eq!(of(Class::Reused, Part::Dynamic), Sums { parts: 1, ..Sums::default() });
    assert_eq!(of(Class::Uncached, Part::Second).others, 1);
    assert_eq!(take(), Period::default());
}

#[test]
fn a_light_is_still_when_its_record_was_drawn_lately() {
    let mut seen = Seen::new();
    assert!(!seen.still(1, 10));
    assert!(seen.still(1, 11));
    assert!(seen.still(1, 11 + STILL_FRAMES));
    assert!(!seen.still(1, 12 + 2 * STILL_FRAMES));
    assert!(!seen.still(2, 11));
    for light in 0..2 * REMEMBERED as u64 {
        seen.still(100 + light, 100 + light);
    }
    assert!(seen.0.len() <= REMEMBERED);
}

#[test]
fn the_rows_have_the_files_columns() {
    let mut p = Period::default();
    p.lights[Class::LightStill as usize] = (6, 1);
    p.parts[cell(Class::LightStill, Part::Static)].add(Draws { meshes: 3, bound: 90, others: 2 }, 4_000_000);
    let mut groups = [0; TAGS];
    groups[cell(Class::LightStill, Part::Static) + 1] = 55;
    let text = rows(&p, &groups, 2, 9);
    assert_eq!(text, "9\tshadow-light\tlight-still\t2\t6\t\t\t\t\t1\t\n9\tshadow-part\tlight-still/static\t2\t1\t3\t90\t55\t5\t2\t2.0000\n");
    let columns = crate::measure::gpu_time::cull::TSV_HEADER.matches('\t').count();
    assert!(text.lines().all(|l| l.matches('\t').count() == columns));
}
