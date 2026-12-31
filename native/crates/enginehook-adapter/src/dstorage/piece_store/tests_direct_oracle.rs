//! VINT, 2026-12-30. Offline comparison against an idle Full store. The
//! flight trace supplies original archive ranges, never destination pointers.
//! The test neither launches the title nor creates a graphics device.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::PathBuf;

use enginehook_cache::{AssetStore, Codec as _, GDeflate};
use enginehook_d3d12::storage::inflate_geometry;
use enginehook_telemetry::reload::{BYTES, HEADER, MAGIC, Op};

use super::{convert, lz4, pieces};
use crate::dstorage::title::{decode_pool::inflate_exact, request::Codec};

const SAMPLE: usize = 10_000;

pub(super) fn input(name: &str) -> PathBuf {
    let value = std::env::var_os(name); // legacy-check: allow(ignored offline test inputs only)
    PathBuf::from(value.unwrap_or_else(|| panic!("missing {name}")))
}

// The two zlib classes in Op::Demand, prior to Full's substitutions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Piece {
    archive: u64,
    offset: u64,
    source: u32,
    raw: u32,
}

impl Piece {
    fn key(self) -> enginehook_cache::Key {
        pieces::key(self.archive, self.offset, self.source, self.raw)
    }
}

fn samples(store: &AssetStore) -> [Vec<Piece>; 2] {
    let trace = std::fs::read(input("VINT_DIRECT_TRACE")).unwrap();
    assert_eq!(trace[..8], MAGIC);
    assert_eq!(u64::from_le_bytes(trace[16..HEADER].try_into().unwrap()), BYTES as u64);
    assert_eq!((trace.len() - HEADER) % BYTES, 0);
    let mut groups = [Vec::new(), Vec::new()];
    for e in trace[HEADER..].chunks_exact(BYTES) {
        if e[0] != Op::Demand as u8 || !(1..=2).contains(&e[1]) || e[3] != Codec::Zlib.code() {
            continue;
        }
        groups[usize::from(e[1] - 1)].push(Piece {
            archive: u64::from_le_bytes(e[16..24].try_into().unwrap()),
            offset: u64::from_le_bytes(e[24..32].try_into().unwrap()),
            source: u32::from_le_bytes(e[32..36].try_into().unwrap()),
            raw: u32::from_le_bytes(e[36..40].try_into().unwrap()),
        });
    }
    for (class, group) in groups.iter_mut().enumerate() {
        group.sort_unstable();
        group.dedup();
        // Device and slab requests can also refer to geometry or facts.
        // Only use a CPU oracle when Full actually has raw or LZ4 bytes.
        if class == 0 {
            group.retain(|p| store.get(p.key()).is_some_and(|e| matches!(e.kind, pieces::KIND_RAW | pieces::KIND_LZ4)));
        }
        // Reproducible random sample without replacement. The first 64 bits
        // of each piece's XXH3-128 content key provide its random rank.
        assert!(group.len() >= SAMPLE, "class {class} only has {} distinct eligible pieces", group.len());
        eprintln!("class {class} sampling {SAMPLE} of {} distinct archive ranges", group.len());
        group.select_nth_unstable_by_key(SAMPLE - 1, |p| {
            let k = p.key();
            (k.file(), k.size(), *p)
        });
        group.truncate(SAMPLE);
        group.sort_unstable();
    }
    groups
}

#[test]
#[ignore = "requires a Full trace, the matching idle Full store, title and DirectStorage DLL folder"]
fn direct_zlib_matches_full_pieces() {
    let root = input("VINT_DIRECT_FULL");
    let dir = enginehook_cache::current_dir(&root, pieces::STORE_KIND, &pieces::identity()).unwrap().unwrap();
    let store = AssetStore::open_inspect(&dir).unwrap();
    let archives: BTreeMap<_, _> = convert::archives(&input("VINT_DIRECT_TITLE"))
        .into_iter()
        .map(|a| (a.identity, a.path))
        .collect();
    let gdeflate = GDeflate::load(&input("VINT_DIRECT_DLLS"), 1, convert::GPU_LEVEL).unwrap();
    let mut inflater = libdeflater::Decompressor::new();
    let (mut source, mut stored, mut actual, mut expected) = (vec![], vec![], vec![], vec![]);
    for (class, group) in samples(&store).into_iter().enumerate() {
        let mut files = BTreeMap::new();
        let (mut bytes, mut raw) = (0u64, 0usize);
        for p in group {
            let file = files.entry(p.archive).or_insert_with(|| File::open(&archives[&p.archive]).unwrap());
            let place = store.read_stored(p.key(), &mut stored).unwrap().expect("missing Full piece");
            assert_eq!(place.raw_len, p.raw, "{p:?}");
            source.resize(p.source as usize, 0);
            convert::read_exact_at(file, p.offset, &mut source).unwrap();
            actual.resize(p.raw as usize, 0);
            actual.fill(0xa5);
            let decode = if class == 0 { inflate_exact } else { inflate_geometry };
            decode(&mut inflater, &source, &mut actual).unwrap_or_else(|why| panic!("{p:?} {}", why.name()));
            expected.clear();
            match (class, place.kind) {
                (0, pieces::KIND_RAW) => {
                    raw += 1;
                    expected.extend_from_slice(&stored);
                }
                (0, pieces::KIND_LZ4) => {
                    expected.resize(p.raw as usize, 0);
                    lz4::decode_exact(&stored, &mut expected).unwrap();
                }
                (1, pieces::KIND_GDEFLATE) => gdeflate.decompress_cpu(&stored, p.raw as usize, &mut expected).unwrap(),
                _ => panic!("unexpected Full kind {} for {p:?}", place.kind),
            }
            assert!(actual == expected, "mismatch for {p:?}");
            bytes += u64::from(p.raw);
        }
        let label = if class == 0 { "processor" } else { "geometry" };
        eprintln!("{label}: {SAMPLE} matches, {bytes} bytes, {} archives, {raw} uncompressed Full entries", files.len());
    }
}
