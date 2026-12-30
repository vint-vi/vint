//! Which variants wait for a draw, across runs and without a device.

use super::*;
use crate::pipeline::prepare::precreate::stored;
use crate::pipeline::prepare::precreate::list::{Compute, Mesh, Root};
use enginehook_cache::pipeline_logs::{Opened, RECIPES_FILE, Writer};
use windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAG_NONE;

const TAG: u64 = 7;

fn record(n: u8) -> Record {
    Record::Compute(Compute { name: 100 + u128::from(n), root: 9, cs: [n; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE })
}

fn id(record: &Record) -> Listed {
    match record.id() {
        Id::Pso(id) => id,
        Id::Root(_) => unreachable!("a pipeline"),
    }
}

/// The base of the mesh variants below.
fn base() -> Mesh {
    Mesh { name: 105, root: 9, ms: [5; 32], ps: None, state: Default::default(), source: Some(source(false, false)) }
}

fn source(masked: bool, limit: bool) -> MeshSource {
    MeshSource { mesh: [4; 32], pixel: None, form: [false, masked], mask_early: false, limit }
}

/// A variant's record: its own name and final stage.
fn variant(masked: bool, limit: bool) -> Record {
    Record::Mesh(Box::new(Mesh { name: 106, ms: [6; 32], source: Some(source(masked, limit)), ..base() }))
}

/// A root, the records 1 to 3 and the mesh variants, as a boot reads them from the
/// logs in `dir`.
fn list_of(dir: &Path) -> (List, Opened) {
    let (list, opened) = list_of_records(dir, &[]);
    assert_eq!(list.records.len(), 6);
    (list, opened)
}

/// [`list_of`] with the records `more` behind them.
fn list_of_records(dir: &Path, more: &[Record]) -> (List, Opened) {
    let root = Record::Root(Root { key: 9, node_mask: 0, blob: vec![5; 40] });
    let records = std::iter::once(root).chain((1..=3).map(record)).chain([variant(true, false), variant(false, true)]);
    let (writer, _) = Writer::open(dir, None).unwrap();
    records.chain(more.iter().cloned()).for_each(|record| stored::keep(&writer, record.id(), list::encode(&record)));
    drop(writer);
    let opened = Writer::open(dir, None).unwrap().1;
    let mut list = List::default();
    for (key, at, bytes) in opened.recipes.bodies() {
        list.take(at, bytes);
        list.keys.push(key);
    }
    list.ids = list.records.iter().map(Record::id).collect();
    (list, opened)
}

/// A boot after a finished walk or without one; `lacks`: a stage the store lost.
/// The walk made what it does not leave out: all but a limited variant no draw
/// had asked for.
fn boot(dir: &Path, finished: bool, lacks: Option<StageKey>) -> Book {
    let limited = id(&variant(false, true));
    boot_after(dir, finished, lacks, |used, id| id != limited || used.contains(&id))
}

/// [`boot`] after a walk that made the records `made` answers for, given what was
/// used.
fn boot_after(dir: &Path, finished: bool, lacks: Option<StageKey>, made: impl Fn(&HashSet<Listed, Fast>, Listed) -> bool) -> Book {
    let (list, opened) = list_of(dir);
    let refused = Refused::open(&dir.join("card.x"), TAG);
    let used = used_before(&recipes_used(&opened.used), &list);
    let walked = used.clone();
    Book::open(finished.then_some(&refused), &list, used, |key| Some(*key) != lacks, |id| made(&walked, id))
}

/// A session whose draws asked for `ids`.
fn drew(dir: &Path, ids: &[(Listed, Form)]) {
    let (writer, _) = Writer::open(dir, None).unwrap();
    ids.iter().for_each(|(id, form)| writer.used(*id, *form as u8));
}

fn make(id: Listed, now: bool, prepared: bool) -> Plan {
    Plan::Make { id, now, prepared }
}

#[test]
fn a_variant_waits_for_a_draw_only_when_a_finished_walk_made_it() {
    let dir = tempfile::tempdir().unwrap();
    let one = id(&record(1));
    assert_eq!(boot(dir.path(), false, None).plan(one), Plan::Build, "no walk finished");
    let book = boot(dir.path(), true, None);
    assert_eq!(book.plan(one), make(one, false, true));
    assert_eq!(book.plan(77), Plan::Build, "not listed");
    // What the driver refused, or whose stage is gone, no walk made.
    Refused::open(&dir.path().join("card.x"), TAG).add(&[one]);
    assert_eq!(boot(dir.path(), true, None).plan(one), Plan::Build);
    let two = id(&record(2));
    assert_eq!(boot(dir.path(), true, Some([2; 32])).plan(two), Plan::Build);
    assert_eq!(boot(dir.path(), true, Some([3; 32])).plan(two), make(two, false, true));
}

#[test]
fn a_record_the_walk_did_not_make_is_not_prepared_though_the_walk_finished() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two, masked) = (id(&record(1)), id(&record(2)), id(&variant(true, false)));
    // Listed before the walk: 1. Listed in play after it: 2 and the masked variant.
    let book = boot_after(dir.path(), true, None, |_, id| id == one);
    assert_eq!(book.plan(one), make(one, false, true));
    assert_eq!((book.plan(two), book.plan(masked)), (Plan::Build, Plan::Build), "built beside their base, as in a first session");
    assert!(book.entry(one).unwrap().prepared && !book.entry(two).unwrap().prepared);
    let mut due: Vec<Listed> = book.due().collect();
    due.sort_unstable();
    let mut want = vec![two, id(&record(3)), masked];
    want.sort_unstable();
    assert_eq!(due, want, "what is left to make; the limited variant waits for a draw");
    // Without a finished walk nothing is prepared and nothing is left for later: the walk is due.
    let none = boot_after(dir.path(), false, None, |_, _| true);
    assert!(none.due().next().is_none() && !none.entry(one).unwrap().prepared);
    // A limited variant a draw asked for after the walk: made when asked, and due.
    let limited = id(&variant(false, true));
    drew(dir.path(), &[(limited, Form::Limited)]);
    let next = boot_after(dir.path(), true, None, |_, id| id == one);
    assert_eq!(next.plan(limited), make(limited, true, false), "the driver compiles it: no walk made it");
    assert!(next.due().any(|id| id == limited));
}

#[test]
fn a_variant_a_draw_used_is_made_beside_its_base_from_then_on() {
    let dir = tempfile::tempdir().unwrap();
    let one = id(&record(1));
    // The title's own pipelines are in the same log: they are no variant.
    drew(dir.path(), &[(one, Form::Masked), (77, Form::Base)]);
    let next = boot(dir.path(), true, None);
    assert_eq!(next.plan(one), make(one, true, true));
    drew(dir.path(), &[(78, Form::Limited)]);
    assert_eq!(boot(dir.path(), false, None).used, [one].into_iter().collect(), "78 is not listed");
}

#[test]
fn a_limited_variant_no_draw_used_is_left_out_of_the_walk() {
    let dir = tempfile::tempdir().unwrap();
    let (masked, limited) = (id(&variant(true, false)), id(&variant(false, true)));
    let book = boot(dir.path(), false, None);
    assert!(book.unasked(limited) && !book.unasked(masked) && !book.unasked(id(&record(1))));
    // Made when a draw asks, by the driver: the walk left it out.
    assert_eq!(book.plan(limited), make(limited, false, false));
    assert_eq!(book.plan(masked), Plan::Build, "a masked draw has nothing else to draw with");
    let after = boot(dir.path(), true, None);
    assert_eq!((after.plan(limited), after.plan(masked)), (make(limited, false, false), make(masked, false, true)));
    drew(dir.path(), &[(limited, Form::Limited)]);
    let next = boot(dir.path(), true, None);
    assert!(!next.unasked(limited), "the walk makes it from now on");
    assert_eq!(next.plan(limited), make(limited, true, true));
    // With its stage gone it is the base's to build, and the walk reports it.
    let lost = boot(dir.path(), true, Some([6; 32]));
    assert!(!lost.unasked(limited) && lost.plan(limited) == Plan::Build);
}

#[test]
fn a_mesh_base_finds_its_variants_without_their_stages() {
    let dir = tempfile::tempdir().unwrap();
    let book = boot(dir.path(), true, None);
    let find = |base: &Mesh, source| book.meshes.get(&shape(&Mesh { source: Some(source), ..base.clone() })).copied();
    assert_eq!(find(&base(), source(true, false)), Some(id(&variant(true, false))));
    assert_eq!(find(&base(), source(false, true)), Some(id(&variant(false, true))));
    assert_eq!(find(&base(), source(true, true)), None, "not listed");
    assert_eq!(find(&Mesh { root: 8, ..base() }, source(true, false)), None, "another base's");
    // An older build's late program is not taken for the early one.
    assert_eq!(find(&base(), MeshSource { mask_early: true, ..source(true, false) }), None);
}

#[test]
fn a_records_place_reads_back_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let book = boot(dir.path(), true, None);
    let bytes = std::fs::read(dir.path().join(RECIPES_FILE)).unwrap();
    let read = |place: Place| list::decode(&bytes[place.at as usize..][..place.len as usize]).unwrap().id();
    for n in 1..=3 {
        assert_eq!(read(book.entry(id(&record(n))).unwrap().place), record(n).id());
    }
    assert_eq!(read(*book.roots.get(&9).unwrap()), Id::Root(9));
    assert!(book.entry(9).is_none());
}

/// A store over the logs in `dir`, as a boot opens it after a finished walk.
fn store(dir: &Path) -> (Store, List) {
    let (mut list, opened) = list_of_records(dir, &[]);
    list.ids.clear();
    let list = list::host(list);
    let refused = Refused::open(&dir.join("card.x"), TAG);
    let book = Book::open(Some(&refused), &list, used_before(&recipes_used(&opened.used), &list), |_| true, |_| true);
    let store = Store {
        device: crate::texture::gpu_detile::tests::warp_device(),
        list: std::fs::File::open(dir.join(RECIPES_FILE)).unwrap(),
        roots: Mutex::default(),
        forms: list.roots.clone(),
        book,
    };
    (store, list)
}

/// A variant is found by the record the list was read as and made from the one
/// read back by its place: they must be one pipeline. A list of an earlier
/// build has variants with a depth bias of their own, which this card sets in
/// the list: made with it, the list would tell a bias to a pipeline that takes
/// none.
#[test]
fn a_record_read_back_is_the_one_the_list_was_read_as() {
    use crate::pipeline::make::depth_bias::with_card;
    use windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS;
    let dir = tempfile::tempdir().unwrap();
    let biased = |limit: bool| {
        let Record::Mesh(mut mesh) = variant(!limit, limit) else { unreachable!() };
        mesh.name = 107 + u128::from(limit);
        mesh.state.rasterizer.DepthBias = 1;
        mesh.state.rasterizer.SlopeScaledDepthBias = 1.5;
        Record::Mesh(mesh)
    };
    drop(list_of_records(dir.path(), &[biased(false), biased(true)]));
    for card in [true, false] {
        with_card(card, || {
            let (store, list) = store(dir.path());
            for (record, id) in list.records.iter().zip(&list.ids) {
                let Id::Pso(own) = *id else { continue };
                let back = store.record(store.book.entry(own).expect("listed").place).expect("read back");
                assert_eq!(back.id(), *id, "{record:?}");
                if let Record::Mesh(mesh) = &back {
                    let told = mesh.state.flags == D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS;
                    assert!(!(told && mesh.state.rasterizer.DepthBias != 0));
                    assert!(card || !told);
                }
            }
            let told = list.records.iter().filter(|r| matches!(r, Record::Mesh(m) if m.state.flags == D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS)).count();
            assert_eq!(told, if card { 2 } else { 0 });
        });
    }
}
