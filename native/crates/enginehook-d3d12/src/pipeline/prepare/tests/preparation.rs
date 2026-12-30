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
    assert_eq!(files.look(TAG, KEY, DOF), Some(Unprepared::OtherInputs), "an effect switched off");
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

    // A root by itself is not a pipeline. As soon as a recipe arrives,
    // require the matching link again, even when an empty mark remains.
    let (writer, _) = pipeline_logs::Writer::open(stages, Some(&driver())).unwrap();
    writer.root(1, vec![1]);
    drop(writer);
    check(Inspection::Empty);
    let (writer, _) = pipeline_logs::Writer::open(stages, Some(&driver())).unwrap();
    writer.recipe(2, vec![2]);
    writer.linked(2, 3, super::super::disk::walk_tag() ^ 1);
    drop(writer);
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
    assert_eq!(files.look(TAG, KEY, DOF), Some(Unprepared::OtherInputs));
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
