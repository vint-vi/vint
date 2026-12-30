// VINT, 2026-12-30. Keep learned pipeline warmup optional on a compatible installation.
//! The decision as a table over real files, without a device.

use enginehook_cache::write_sealed;

use super::super::marks;
use super::*;

const KEY: &str = "aaaaaaaaaaaaaaaa0000000000000000";
const TAG: u64 = 7;
const DOF: Effects = Effects { depth_of_field: true, ..Effects::NONE };

struct Files {
    dir: tempfile::TempDir,
    /// Stages are missing that nobody has looked for.
    lacking: bool,
    /// The prepared log names records of this build.
    linked: bool,
}

impl Files {
    /// What a finished preparation leaves.
    fn prepared() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let files = Self { dir, lacking: false, linked: true };
        files.mark(TAG, KEY, Effects::NONE).finish().unwrap();
        files
    }

    fn mark(&self, tag: u64, key: &str, left_out: Effects) -> Mark {
        Mark::of(self.dir.path(), "card", tag, key, &inputs(left_out))
    }

    fn look(&self, tag: u64, key: &str, left_out: Effects) -> Option<Unprepared> {
        look(&self.mark(tag, key, left_out), Some(self.lacking), |_| {
            if self.linked { Inspection::Ready } else { Inspection::Missing(Unprepared::Unlinked) }
        }).unwrap()
    }

    fn now(&self) -> Option<Unprepared> {
        self.look(TAG, KEY, Effects::NONE)
    }
}

#[test]
fn a_finished_preparation_is_not_done_again() {
    let files = Files::prepared();
    assert_eq!(files.now(), None);
    assert_eq!(files.now(), None, "asking changes nothing");
}

#[test]
fn each_missing_thing_is_named() {
    let mut files = Files::prepared();
    assert_eq!(files.look(TAG + 1, KEY, Effects::NONE), Some(Unprepared::OtherDriver));
    assert_eq!(files.look(TAG, "bbbbbbbbbbbbbbbb", Effects::NONE), Some(Unprepared::NotWalked), "another shader set");
    assert_eq!(files.look(TAG, KEY, DOF), None, "an effect change can be handled during Play");
    assert_eq!(look(&files.mark(TAG, KEY, Effects::NONE), None, |_| Inspection::Ready).unwrap(), Some(Unprepared::NoShaders));
    files.lacking = true;
    assert_eq!(files.now(), Some(Unprepared::StagesMissing));
    files.lacking = false;
    assert_eq!(files.now(), None, "looked for: not again");
}

#[test]
fn a_walk_that_did_not_end_leaves_nothing_prepared() {
    let files = Files::prepared();
    // Stages were missing, are made now, and the walk over the list begins.
    let mark = files.mark(TAG, KEY, Effects::NONE);
    mark.begin().unwrap();
    assert_eq!(files.now(), Some(Unprepared::NotWalked), "skipped, stopped or cut off");
    mark.finish().unwrap();
    assert_eq!(files.now(), None, "ended");
}

#[test]
fn what_the_driver_had_no_room_for_is_asked_again() {
    let files = Files::prepared();
    let file = files.mark(TAG, KEY, Effects::NONE).path().with_extension(unmade::UNMADE);
    write_sealed(&file, 1, &[1; 17]).unwrap();
    assert_eq!(files.now(), Some(Unprepared::Unmade));
    write_sealed(&file, 1, &[0; 17]).unwrap();
    assert_eq!(files.now(), None, "asked again without a gain");
}

#[test]
fn a_fresh_generation_leaves_nothing_prepared() {
    let files = Files::prepared();
    marks::remove_all(files.dir.path()).unwrap();
    assert_eq!(files.now(), Some(Unprepared::NotWalked));
}

#[test]
fn an_earlier_versions_preparation_is_asked_to_say_what_it_made() {
    let mut files = Files::prepared();
    files.linked = false;
    assert_eq!(files.now(), Some(Unprepared::Unlinked), "its mark stands, its log names no record");
    // Whatever else is missing is named first: that walk says it too.
    files.lacking = true;
    assert_eq!(files.now(), Some(Unprepared::StagesMissing));
    files.lacking = false;
    files.mark(TAG, KEY, Effects::NONE).begin().unwrap();
    assert_eq!(files.now(), Some(Unprepared::NotWalked));
    files.mark(TAG, KEY, Effects::NONE).finish().unwrap();
    files.linked = true;
    assert_eq!(files.now(), None, "the walk ended and wrote it down");
}

fn driver() -> pipeline_logs::Driver {
    pipeline_logs::Driver { card: "card".to_owned(), version: TAG, generation: "none".to_owned() }
}

fn import(stages: &Path) {
    let (writer, _) = pipeline_logs::Writer::open(stages, Some(&driver())).unwrap();
    writer.mark(super::super::precreate::stored::IMPORTED);
    writer.mark("uses-by-recipe");
}

/// Use real logs and both readers. A .4 mark has no way to attest to a
/// zero-entry walk. Resume must supply it before either reader accepts it.
#[test]
fn an_empty_first_walk_can_repair_an_unlinked_mark_once() {
    let files = Files::prepared();
    let stages = files.dir.path();
    let mark = files.mark(TAG, KEY, Effects::NONE);
    let check = |expected: Inspection| {
        let linked = |state| covered(stages, &driver(), state);
        let state = mark.state_with(enginehook_cache::inspect_sealed).unwrap();
        assert_eq!(verify_walk(state, Some(false), || unmade::pending_on_disk(mark.path()), linked), expected);
        assert_eq!(look(&mark, Some(false), linked).unwrap(), expected.missing());
    };
    import(stages);
    check(Inspection::Missing(Unprepared::Unlinked));
    mark.begin().unwrap();
    check(Inspection::Missing(Unprepared::NotWalked));
    mark.finish_empty().unwrap();
    assert!(mark.finished());
    check(Inspection::Empty);
    check(Inspection::Empty);

    // Play can add a root, a recipe and a title mapping without producing
    // any driver link for this build. Warmup is optional on the next Play.
    let (writer, _) = pipeline_logs::Writer::open(stages, Some(&driver())).unwrap();
    writer.root(1, vec![1]);
    drop(writer);
    check(Inspection::Empty);
    let (writer, _) = pipeline_logs::Writer::open(stages, Some(&driver())).unwrap();
    writer.recipe(2, vec![2]);
    writer.listed(11, 2);
    drop(writer);
    check(Inspection::Optional);
    let (writer, _) = pipeline_logs::Writer::open(stages, Some(&driver())).unwrap();
    writer.linked(2, 3, super::super::disk::walk_tag() ^ 1);
    drop(writer);
    check(Inspection::Optional);
    // A full, non-empty walk must still vouch for at least one build link.
    mark.finish().unwrap();
    check(Inspection::Missing(Unprepared::Unlinked));
    let (writer, _) = pipeline_logs::Writer::open(stages, Some(&driver())).unwrap();
    writer.linked(2, 3, super::super::disk::walk_tag());
    drop(writer);
    check(Inspection::Ready);
    std::fs::remove_file(driver().path(stages)).unwrap();
    check(Inspection::Missing(Unprepared::Unlinked));
}

#[test]
fn an_empty_mark_requires_an_intact_import_and_does_not_replace_other_checks() {
    let files = Files::prepared();
    let stages = files.dir.path();
    let mark = files.mark(TAG, KEY, Effects::NONE);
    mark.finish_empty().unwrap();
    let linked = |state| covered(stages, &driver(), state);
    assert_eq!(look(&mark, Some(false), linked).unwrap(), Some(Unprepared::Unlinked));
    import(stages);
    assert_eq!(look(&mark, None, linked).unwrap(), Some(Unprepared::NoShaders));
    assert_eq!(look(&mark, Some(true), linked).unwrap(), Some(Unprepared::StagesMissing));
    assert_eq!(files.look(TAG + 1, KEY, Effects::NONE), Some(Unprepared::OtherDriver));
    assert_eq!(look(&files.mark(TAG, KEY, DOF), Some(false), linked).unwrap(), None);
    let recipes = stages.join(pipeline_logs::RECIPES_FILE);
    let mut bytes = std::fs::read(&recipes).unwrap();
    bytes.push(7);
    std::fs::write(&recipes, &bytes).unwrap();
    assert_eq!(look(&mark, Some(false), linked).unwrap(), Some(Unprepared::Unlinked));
    std::fs::write(&recipes, &bytes[..bytes.len() - 1]).unwrap();
    write_sealed(&mark.path().with_extension(unmade::UNMADE), 1, &[1; 17]).unwrap();
    assert_eq!(look(&mark, Some(false), linked).unwrap(), Some(Unprepared::Unmade));
    mark.begin().unwrap();
    assert_eq!(files.now(), Some(Unprepared::NotWalked));
}

#[test]
fn a_screen_effect_change_keeps_play_available_without_claiming_prepared_variants() {
    let files = Files::prepared();
    let stages = files.dir.path();
    import(stages);
    let (writer, _) = pipeline_logs::Writer::open(stages, Some(&driver())).unwrap();
    writer.recipe(2, vec![2]);
    writer.linked(2, 3, super::super::disk::walk_tag());
    writer.recipe(4, vec![4]);
    drop(writer);
    let linked = |state| covered(stages, &driver(), state);
    let inspect = |m: &Mark| verify_walk(m.state_with(enginehook_cache::inspect_sealed).unwrap(), Some(false), || false, linked);
    assert_eq!(inspect(&files.mark(TAG, KEY, Effects::NONE)), Inspection::Ready);
    for bits in 1..=Effects::ALL.bits() {
        let m = files.mark(TAG, KEY, Effects::from_bits(bits));
        assert!(!m.finished(), "a walk of other effects cannot certify variants");
        assert_eq!(inspect(&m), Inspection::Optional);
        assert_eq!(look(&m, Some(false), linked).unwrap(), None);
        assert_eq!(look(&m, None, linked).unwrap(), Some(Unprepared::NoShaders));
        assert_eq!(look(&m, Some(true), linked).unwrap(), Some(Unprepared::StagesMissing));
        assert_eq!(verify_walk(m.state().unwrap(), Some(false), || true, linked), Inspection::Missing(Unprepared::Unmade));
    }
    assert_eq!(inspect(&files.mark(TAG + 1, KEY, DOF)), Inspection::Missing(Unprepared::OtherDriver));
    let m = files.mark(TAG, KEY, DOF);
    std::fs::remove_file(driver().path(stages)).unwrap();
    assert_eq!(inspect(&m), Inspection::Missing(Unprepared::Unlinked));
}

#[test]
fn another_derivation_unknown_mask_or_malformed_mark_requires_preparation() {
    let files = Files::prepared();
    let m = files.mark(TAG, KEY, DOF);
    let canonical = inputs(Effects::NONE);
    let other = Mark::of(files.dir.path(), "card", TAG, KEY, "derive = changed\nleft_out = 0\n");
    assert_eq!(other.state().unwrap(), State::OtherInputs);
    for bad in ["16", "255", "00", "-1", "1\nunknown = 1"] {
        let text = canonical.replace("left_out = 0", &format!("left_out = {bad}"));
        Mark::of(files.dir.path(), "card", TAG, KEY, &text).finish().unwrap();
        assert_eq!(m.state().unwrap(), State::OtherInputs);
        assert_eq!(files.look(TAG, KEY, DOF), Some(Unprepared::OtherInputs));
    }
}

#[test]
fn optional_history_after_an_empty_walk_requires_complete_logs() {
    let files = Files::prepared();
    let root = files.dir.path();
    files.mark(TAG, KEY, Effects::NONE).finish_empty().unwrap();
    import(root);
    let (writer, _) = pipeline_logs::Writer::open(root, Some(&driver())).unwrap();
    writer.recipe(4, vec![1, 2, 3]);
    writer.prepared(6, Answer::MadeInPlay);
    drop(writer);
    let m = files.mark(TAG, KEY, DOF);
    let inspect = || verify_walk(m.state_with(enginehook_cache::inspect_sealed).unwrap(), Some(false), || false, |s| covered(root, &driver(), s));
    assert_eq!(inspect(), Inspection::Optional);
    for path in [driver().path(root), root.join(pipeline_logs::RECIPES_FILE)] {
        let data = std::fs::read(&path).unwrap();
        std::fs::write(&path, &data[..data.len() - 1]).unwrap();
        assert_eq!(inspect(), Inspection::Missing(Unprepared::Unlinked));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(inspect(), Inspection::Missing(Unprepared::Unlinked));
        std::fs::write(&path, data).unwrap();
        assert_eq!(inspect(), Inspection::Optional);
    }
}
