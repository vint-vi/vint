//! The store walk against play: a synthetic RDS5 + ETPF store of shipped
//! pairs, walked offline, and the same pages read the way play reads them
//! (the engine's submits split into requests, play's request decode and
//! read identity, the slot plan, `load::upgrade_units`): facts and
//! keys must be equal, and a listed unit the walk keys otherwise is refused
//! by name and never stored.

use std::path::{Path, PathBuf};

use crate::dstorage::title::com::File;
use crate::dstorage::texture_store::convert_list::{self, Listed};
use crate::dstorage::title::request::{self, ConsoleRequest};
use crate::dstorage::texture_store::stored::{ReadId, file_identity_under};
use crate::dstorage::texture_store::prewarm::{self, WALK_MISMATCH};
use crate::dstorage::texture_store::units::{SubmitAt, unit_key};
use crate::dstorage::textures::stream::tests::{BC1_1024, BC7_TALL, CUBE_BC7_128, XG_ARRAY};
use crate::dstorage::textures::stream::{self, LayoutRecord, StreamPlan};
use crate::dstorage::textures::block::tests::slot_record;
use crate::dstorage::textures::load::upgrade_units;
use crate::dstorage::textures::slot::slot_plan;
use crate::dstorage::texture_store::ttpf::{self, Page, layout_record};
use super::*;

const PAIRS: [(u64, u64); 4] = [BC1_1024, BC7_TALL, XG_ARRAY, CUBE_BC7_128];

fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().collect()
}

/// A plain node: physical offset / 256, logical page.
fn node(phys: u64, vpage: u64) -> u64 {
    (phys >> 8) | (vpage << 30)
}

/// Writes `data/ttdb/test.ttpf` under `root` holding `pairs`, each at its
/// own base page after the ETPF page; plain nodes.
fn write_store(root: &Path, pairs: &[(u64, u64)]) -> PathBuf {
    let mut etpf = Vec::new();
    etpf.extend_from_slice(&0x4650_5445u32.to_le_bytes());
    etpf.extend_from_slice(&[0, 2, 0, 0]);
    etpf.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
    etpf.extend_from_slice(&[0; 4]);
    let mut next = 1u64;
    for &(a1, a2) in pairs {
        let r = LayoutRecord::from_bytes(&layout_record(a1, a2).unwrap());
        let pages = (0..4).map(|s| u64::from(r.planes) * (u64::from(r.start[s]) + u64::from(r.count[s]))).max().unwrap();
        etpf.extend_from_slice(&a1.to_le_bytes());
        etpf.extend_from_slice(&((a2 & !0x1F_FFFF) | next).to_le_bytes());
        next += pages + 1;
    }
    assert!(etpf.len() <= 0x1000);
    let nodes = [node(0x100, 0), node(0x1100, 1), node(0, next)];
    let mut file = Vec::new();
    file.extend_from_slice(&0x3553_4452u32.to_le_bytes());
    file.extend_from_slice(&(nodes.len() as u32).to_le_bytes());
    file.resize(0x10, 0);
    for n in nodes {
        file.extend_from_slice(&n.to_le_bytes());
    }
    file.resize(0x100, 0);
    file.extend_from_slice(&etpf);
    file.resize(0x1100, 0);
    let dir = root.join("data").join("ttdb");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.ttpf");
    std::fs::write(&path, &file).unwrap();
    path
}

/// The states the walk reads for `page` (its own rule, restated).
fn states(page: &Page) -> Vec<u32> {
    let r = LayoutRecord::from_bytes(&layout_record(page.a1, page.a2).unwrap());
    if r.chains() { (1..=r.streams()).collect() } else { vec![r.streams()] }
}

/// What play keys for the upgrade `tag -> state` of `page`: the engine's
/// submits split into requests, each decoded by play's request decode into
/// its staging and identified by `ReadId::of`, the slot plan of the
/// descriptor, and `upgrade_units`.
fn in_game(walked: &Walked, page: &Page, tag: u32, state: u32) -> (Option<convert_list::Facts>, Vec<(crate::dstorage::texture_store::units::UnitId, Option<enginehook_cache::Key>)>) {
    let record = LayoutRecord::from_bytes(&layout_record(page.a1, page.a2).unwrap());
    let texture = stream::texture(&record).unwrap();
    let StreamPlan::Read { read, .. } = stream::plan(&record, &texture, tag, state).unwrap() else { panic!("a read") };
    let mut staging = vec![0u8; read.end(&record) as usize];
    let base = staging.as_mut_ptr();
    let file = File::closed(walked.archive, &walked.path);
    let (mut submits, mut ids) = (Vec::new(), Vec::new());
    for s in read.submits(&record) {
        let logical = ttpf::stream_offset(page.base(), &record, s.stream) + s.file_extra;
        submits.push(SubmitAt { logical, dest: s.dest, size: s.size });
        for chunk in walked.store.split(logical, s.size).unwrap() {
            let at = (s.dest + (chunk.logical - logical)) as usize;
            let console = ConsoleRequest {
                options: chunk.options,
                // SAFETY: `at` is an offset inside the buffer `base` points at.
                destination: unsafe { base.add(at) },
                page_offset: 0,
                destination_size: chunk.destination_size,
                file: std::ptr::null_mut(),
                offset: chunk.physical,
                source_size: chunk.source_size,
                intermediate_size: 0,
                tag: 0,
                name: std::ptr::null(),
            };
            ids.push(ReadId::of(&request::decode(&console).unwrap(), &file, base as usize));
        }
    }
    let plan = slot_plan(&slot_record(&record.desc), &record.desc).unwrap();
    let units = upgrade_units(&texture, read, &plan, &record, &ids, &submits).unwrap();
    (units.facts, units.units)
}

fn walk(root: &Path, path: &Path) -> (Walked, Vec<Vec<Listed>>) {
    let walked = Walked::open(root, path).unwrap();
    let records = (0..walked.store.pages.len())
        .map(|i| {
            let (records, unkeyed) = walked.records(i).unwrap();
            assert_eq!(unkeyed, 0);
            records
        })
        .collect();
    (walked, records)
}

#[test]
fn the_walk_finds_the_stores_and_keys_their_archive_under_the_title_root() {
    let root = tempfile::tempdir().unwrap();
    let path = write_store(root.path(), &PAIRS);
    std::fs::write(root.path().join("data").join("other.rpf"), [0u8; 4]).unwrap();
    assert_eq!(stores(root.path()), vec![path.clone()]);
    let walked = Walked::open(root.path(), &path).unwrap();
    assert_eq!(walked.store.pages.len(), PAIRS.len());
    assert_eq!(walked.archive, file_identity_under(&wide(root.path()), &wide(&path)), "play's identity of the same file");
}

#[test]
fn the_walk_and_play_give_equal_facts_and_keys() {
    let root = tempfile::tempdir().unwrap();
    let path = write_store(root.path(), &PAIRS);
    let (walked, records) = walk(root.path(), &path);
    for (page, listed) in walked.store.pages.iter().zip(&records) {
        let states = states(page);
        assert_eq!(listed.len(), states.len());
        for (l, &state) in listed.iter().zip(&states) {
            let (facts, units) = in_game(&walked, page, 0, state);
            assert_eq!(facts, Some(l.facts), "{page:x?}: the slot plan's facts");
            let keyed: Vec<_> = l.units.iter().map(|u| (u.id, Some(u.key))).collect();
            assert_eq!(units, keyed, "{page:x?} state {state}");
            assert!(l.units.iter().all(|u| u.key == unit_key(&l.desc, &l.facts, &u.id)));
            assert!(l.reads.iter().all(|r| r.id.archive == walked.archive && r.path == walked.path));
        }
        // A deeper upgrade keys the same units its mips have in the walk.
        if !states.is_empty() && states[0] > 1 && states.len() == 1 {
            let (_, deep) = in_game(&walked, page, 1, states[0]);
            assert!(!deep.is_empty());
            for (id, key) in deep {
                assert!(listed[0].units.iter().any(|u| u.id == id && Some(u.key) == key), "{page:x?}: {id:?}");
            }
        }
    }
}

#[test]
fn a_listed_unit_the_walk_keys_otherwise_is_refused_by_name_and_kept() {
    let root = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let path = write_store(root.path(), &PAIRS[..1]);
    let (_, records) = walk(root.path(), &path);
    let good = records[0][0].clone();
    // The same place under other facts: its own key, not the walk's.
    let mut bad = good.clone();
    bad.facts.format ^= 1;
    for u in &mut bad.units {
        u.key = unit_key(&bad.desc, &bad.facts, &u.id);
    }
    let identity = convert_list::identity("img");
    let dir = {
        let cache = enginehook_cache::AssetStore::open_write(cache_root.path(), "assets", &crate::dstorage::texture_store::stored::identity()).unwrap();
        // A unit of another store: an empty store spares no walk.
        cache.put_wait(enginehook_cache::Key::from_content([7; 16]), 0, 4, vec![1, 2, 3, 4]).unwrap();
        cache.finish().unwrap();
        cache.dir().to_path_buf()
    };
    convert_list::rewrite(&dir.join(convert_list::FILE), &identity, &[good.clone(), bad]).unwrap();
    let pool = enginehook_d3d12::workers::Pool::start(2, 2, "test-prewarm").unwrap();
    let never = std::sync::atomic::AtomicBool::new(false);
    let quiet = |_: &str, _: usize, _: usize, _: u64, _: u64| {};
    // A store an earlier stamp lists unchanged is not walked.
    let unchanged: Vec<u64> = crate::dstorage::texture_store::stamp::stores(root.path()).iter().map(|s| s.identity).collect();
    let skipped = prewarm::prewarm(None, &pool, cache_root.path(), "img", root.path(), root.path(), &unchanged, &never, &quiet).unwrap();
    assert_eq!((skipped.stores, skipped.unchanged, skipped.pages), (0, 1, 0));
    let report = prewarm::prewarm(None, &pool, cache_root.path(), "img", root.path(), root.path(), &[], &never, &quiet).unwrap();
    pool.shutdown();
    assert_eq!((report.stores, report.pages), (1, 1));
    assert!(report.walk.refused.is_empty(), "{:?}", report.walk.refused);
    assert_eq!(report.walk.converted, good.units.len(), "a dry run counts what it would convert");
    assert_eq!(report.list.refused.get(WALK_MISMATCH.name()), Some(&1));
    assert_eq!(report.list.converted, good.units.len());
    assert_eq!(report.kept, 2, "a dry run keeps the list");
    assert_eq!(convert_list::read(&dir.join(convert_list::FILE), &identity).unwrap().len(), 2, "and writes nothing");
}
