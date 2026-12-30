//! The making of the list, from logs written here.

use enginehook_cache::pipeline_logs::{Answer, Driver, Writer};
use enginehook_core::pipelines::Form;

use super::*;
use crate::pipeline::make::depth_bias;
use crate::pipeline::prepare::precreate::shipped::format;
use crate::pipeline::prepare::{disk, old_sets};
use crate::pipeline::stage::{stage_key, stage_store};

/// The logs of one PC.
struct Runs {
    dir: tempfile::TempDir,
    writer: Option<Writer>,
}

impl Runs {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        old_sets::note_device(dir.path());
        let driver = Driver { card: "card".into(), version: 7, generation: "0a1b2c3d".into() };
        let writer = Writer::open(&stage_store::folder(dir.path()), Some(&driver)).unwrap().0;
        Self { dir, writer: Some(writer) }
    }

    fn list(&self, record: &Record) {
        crate::pipeline::prepare::precreate::stored::keep(self.writer.as_ref().unwrap(), record.id(), list::encode(record));
    }

    /// `record` was listed, and the preparation of the build `walk` got `answer` for it.
    fn walked(&self, record: &Record, walk: u64, answer: Answer) {
        self.list(record);
        let mut here = list::rekey(record, |key| Some(stage_key::host_key(key))).unwrap();
        depth_bias::settle_record(&mut here, true);
        let id = here.id().key();
        self.writer.as_ref().unwrap().prepared(!id, answer);
        self.writer.as_ref().unwrap().linked(id, !id, walk);
    }

    fn made(&self, record: &Record) {
        self.walked(record, disk::walk_tag(), Answer::Made);
    }

    fn drawn(&self, record: &Record) {
        self.writer.as_ref().unwrap().used(record.id().key(), record.form() as u8);
    }

    fn closed(mut self) -> Self {
        self.writer = None;
        self
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }
}

#[test]
fn a_list_is_what_this_builds_preparation_made_and_a_player_cannot_derive() {
    with_test_device(DEVICE, || {
        let (a, unused) = (root(4), root(5));
        let runs = Runs::new();
        for root in [&a, &unused] {
            runs.list(&Record::Root(root.clone()));
        }
        // A record with a bias of its own is linked as its shape's, and stays as recorded.
        let kept = [compute(1, &a), graphics(30, &a, b"NORMAL", 2), graphics(30, &a, b"NORMAL", 5), mesh(5, &a, false), mesh(40, &a, true)];
        kept.iter().for_each(|record| runs.made(record));
        runs.drawn(&kept[4]);
        runs.drawn(&kept[0]);
        runs.made(&mesh(5, &a, true));
        runs.list(&compute(2, &a));
        runs.walked(&compute(3, &a), 1, Answer::Made);
        runs.walked(&compute(4, &a), disk::walk_tag(), Answer::Refused("E_INVALIDARG".into()));
        let runs = runs.closed();

        let made = make(TITLE, &[runs.path()]).unwrap();
        let read = format::read(&made.file).unwrap();
        assert_eq!(encoded(read.entries.iter().map(|entry| entry.record.clone())), encoded(kept.iter().map(nameless)));
        assert_eq!(read.entries.iter().filter(|entry| entry.drawn).map(|entry| entry.record.form()).collect::<Vec<_>>(), [Form::Limited]);
        assert_eq!(read.roots.iter().map(Record::name).collect::<Vec<_>>(), [a.key], "the root signatures of what is in it");
        assert_eq!(made.left["not made by this build's preparation"], 3);
        assert_eq!(made.left["variants the player's PC derives"], 1);
        assert!(show(&made.file).unwrap().starts_with("pipelines: 5\n"), "{}", show(&made.file).unwrap());
        assert_eq!(make(TITLE, &[runs.path()]).unwrap().file, made.file);
    });
}

#[test]
fn two_lists_are_one_in_either_order_and_say_nothing_of_whose_they_were() {
    with_test_device(DEVICE, || {
        let a = root(4);
        let list = |records: &[Record]| {
            let runs = Runs::new();
            runs.list(&Record::Root(a.clone()));
            records.iter().for_each(|record| runs.made(record));
            runs.closed()
        };
        // Another name: another translator's, or another PC's.
        let Record::Compute(named) = compute(1, &a) else { unreachable!() };
        let named = Record::Compute(Compute { name: 99, ..named });
        let (one, other) = (list(&[compute(1, &a), mesh(5, &a, false)]), list(&[compute(2, &a), named]));
        let file = make(TITLE, &[one.path(), other.path()]).unwrap().file;
        assert_eq!(make(TITLE, &[other.path(), one.path()]).unwrap().file, file);
        let whole = list(&[mesh(5, &a, false), compute(2, &a), compute(1, &a)]);
        assert_eq!(make(TITLE, &[whole.path()]).unwrap().file, file);
        assert_eq!(format::read(&file).unwrap().entries.len(), 3);
    });
}

#[test]
fn lists_that_cannot_be_judged_are_refused() {
    let prepared = |device, walk| {
        with_test_device(device, || {
            let (a, runs) = (root(4), Runs::new());
            runs.list(&Record::Root(a.clone()));
            runs.walked(&compute(1, &a), walk, Answer::Made);
            runs.closed()
        })
    };
    with_test_device(DEVICE, || {
        let refusal = |runs: &Runs| make(TITLE, &[runs.path()]).err();
        assert_eq!(refusal(&prepared(DEVICE, disk::walk_tag())), None);
        assert_eq!(refusal(&prepared(DEVICE, 1)), Some(NOT_PREPARED), "an older build's");
        let (vendor, ags, bits, radv, cut) = DEVICE;
        assert_eq!(refusal(&prepared((vendor, ags, bits, radv, !cut), 1)), Some(OTHER_DEVICE));
    });
}
