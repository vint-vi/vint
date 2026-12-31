//! VINT, 2026-12-31. The installed Full store is the byte oracle. Use
//! software WARP only for footprint queries, never a hardware device.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use enginehook_cache::{AssetStore, Codec as _, GDeflate};
use enginehook_d3d12::texture::stored::{ChainSource, footprint_len};

use super::direct::decode_into;
use crate::dstorage::piece_store::convert::read_range;
use crate::dstorage::texture_store::convert_list::{Listed, Unit, key_bytes};
use crate::dstorage::texture_store::{prewarm, stamp, stored, walk};
use crate::dstorage::title::decode_pool::Decoder;

const SAMPLE: usize = 10_000;

fn input(name: &str) -> PathBuf {
    let value = std::env::var_os(name); // legacy-check: allow(ignored offline test inputs only)
    PathBuf::from(value.unwrap_or_else(|| panic!("missing {name}")))
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Coverage {
    codecs: u64,
    faces: u32,
    small: bool,
}

impl Coverage {
    /// Include an example of each codec in the actual stores, each cube
    /// face and a grouped tail reaching a single BC block or smaller.
    fn add(&mut self, record: &Listed, unit: &Unit) -> bool {
        let id = unit.id;
        let mips = u32::from(record.facts.mips);
        let face = if record.desc[6] == 2 { 1 << (id.first / mips) } else { 0 };
        let last = id.first % mips + id.count - 1;
        let small = id.count > 1 && record.facts.width.max(record.facts.height) >> last <= 4;
        let new = id.codecs & !self.codecs != 0 || face & !self.faces != 0 || (small && !self.small);
        self.codecs |= id.codecs;
        self.faces |= face;
        self.small |= small;
        new
    }
}

#[test]
#[ignore = "requires title, matching idle Full store, DirectStorage DLL folder and software WARP"]
fn direct_textures_match_full_units() {
    let title = input("VINT_DIRECT_TITLE");
    let dir = enginehook_cache::current_dir(&input("VINT_DIRECT_FULL"), stamp::STORE_KIND, &stored::identity())
        .unwrap().expect("no matching Full texture store");
    let store = AssetStore::open_inspect(&dir).unwrap();
    let paths = walk::stores(&title);
    let (mut wanted, mut covered) = (Coverage::default(), Coverage::default());
    let (mut sample, mut required) = (BTreeMap::new(), BTreeMap::new());
    // Two passes keep only the lowest 10k distinct XXH3 keys and the rare
    // cases. Keys are independent of page order. No payloads are read yet.
    for (file, path) in paths.iter().enumerate() {
        let archive = walk::Walked::open(&title, path).unwrap();
        for page in 0..archive.store.pages.len() {
            let (records, _) = archive.records(page).unwrap();
            for (index, record) in records.iter().enumerate() {
                for unit in &record.units {
                    let k = key_bytes(unit.key);
                    let at = (file, page, index);
                    if wanted.add(record, unit) {
                        required.insert(k, at);
                    }
                    if sample.len() < SAMPLE || sample.last_key_value().is_some_and(|(&last, _)| k < last) {
                        sample.insert(k, at);
                        if sample.len() > SAMPLE {
                            let _ = sample.pop_last();
                        }
                    }
                }
            }
        }
    }
    assert_eq!(sample.len(), SAMPLE);
    assert_eq!(wanted.faces, 0x3f);
    assert!(wanted.small && wanted.codecs != 0);
    sample.extend(required);
    let targets: BTreeSet<_> = sample.values().copied().collect();
    let device = enginehook_contract::test_card::warp().device();
    let gdeflate = GDeflate::load(&input("VINT_DIRECT_DLLS"), 1, prewarm::PREWARM_LEVEL).unwrap();
    let mut decoder = Decoder::default();
    let (mut packed, mut image, mut actual, mut expected) = (vec![], vec![], vec![], vec![]);
    let (mut count, mut bytes) = (0usize, 0u64);
    let mut by_codec = BTreeMap::<u8, usize>::new();
    for (file, path) in paths.iter().enumerate() {
        let archive = walk::Walked::open(&title, path).unwrap();
        for &at in targets.range((file, 0, 0)..(file + 1, 0, 0)) {
            let (_, page, index) = at;
            let (records, _) = archive.records(page).unwrap();
            let record = &records[index];
            let ids: Vec<_> = record.reads.iter().map(|read| read.id).collect();
            let len = record.image as usize;
            image.resize(prewarm::staging_len(&ids, len).unwrap(), 0);
            image.fill(0xa5);
            for id in ids {
                assert_eq!(id.archive, archive.archive);
                packed.resize(id.source_size as usize, 0);
                read_range(&archive.store.file, id.offset, &mut packed).unwrap();
                decode_into(&mut decoder, &id, &packed, &mut image).unwrap();
            }
            let plan = record.facts.plan();
            let chain = ChainSource::new(&plan, &image[..len], record.top).unwrap();
            for unit in &record.units {
                if sample.get(&key_bytes(unit.key)) != Some(&at) {
                    continue;
                }
                let id = unit.id;
                let entry = store.read_stored(unit.key, &mut packed).unwrap().expect("unit missing from Full");
                assert_eq!(entry.kind, stored::KIND_TEXTURE_MIPS);
                let size = footprint_len(&device, &plan, id.first, id.count).unwrap();
                assert_eq!(size, entry.raw_len, "footprint of {id:?}");
                actual.resize(size as usize, 0);
                actual.fill(0x5a);
                chain.convert_into(&device, id.first, id.count, &mut actual).unwrap();
                expected.clear();
                gdeflate.decompress_cpu(&packed, size as usize, &mut expected).unwrap();
                assert!(actual == expected, "texture mismatch {id:?} at {at:?}");
                covered.add(record, unit);
                for bit in 0..64 {
                    if id.codecs & (1u64 << bit) != 0 {
                        *by_codec.entry(bit).or_default() += 1;
                    }
                }
                count += 1;
                bytes += u64::from(size);
            }
        }
    }
    assert_eq!(count, sample.len());
    assert_eq!(covered, wanted);
    eprintln!("{count} texture units match ({bytes} bytes). {covered:?}, units per codec {by_codec:?}");
}
