use std::path::PathBuf;

use enginehook_cache::{AssetStore, Place};
use enginehook_formats::rpf9::toc::Piece;
use enginehook_formats::rpf9::walk::{Census, Class as PieceClass, Located};

use crate::dstorage::piece_store::lz4;
use crate::streamed_chunks::gpu::FileTypes;
use crate::dstorage::piece_store::convert::{self, Archive, Target, fits, stamp_matches, stamp_text, target};
use crate::dstorage::title::request::{Codec, Read};
use crate::dstorage::piece_store::rpf9_keys;
use super::*;

fn read(codec: Codec, destination_size: u32) -> Read {
    Read { codec, offset: 0x1234, source_size: 0x100, destination: 0x5000 as *mut u8, destination_size }
}

#[test]
fn the_key_names_archive_offset_and_both_sizes() {
    let k = key(1, 0x10, 0x20, 0x40);
    assert_eq!(k, key(1, 0x10, 0x20, 0x40));
    for other in [key(2, 0x10, 0x20, 0x40), key(1, 0x11, 0x20, 0x40), key(1, 0x10, 0x21, 0x40), key(1, 0x10, 0x20, 0x41)] {
        assert_ne!(k, other);
    }
}

#[test]
fn pieces_are_lz4_unless_they_barely_compress() {
    assert_eq!(codec_for(1000, 430), KIND_LZ4);
    assert_eq!(codec_for(1000, 900), KIND_LZ4);
    assert_eq!(codec_for(1000, 901), KIND_RAW);
    assert_eq!(codec_for(1000, 1004), KIND_RAW);
    assert_eq!(codec_for(0x10_0000, 0x6_0000), KIND_LZ4);
    // Incompressible bytes: the LZ4 block is larger than the piece.
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let noise: Vec<u8> = (0..4096)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 32) as u8
        })
        .collect();
    let block = lz4::encode(&noise).unwrap();
    assert_eq!(codec_for(noise.len() as u64, block.len() as u64), KIND_RAW);
}

#[test]
fn the_producer_is_decided_at_the_hook() {
    use Producer::*;
    use crate::streamed_chunks::Target::{Gpu as Token, NotOurs, Ram};
    assert_eq!(producer(None, NotOurs, true), Ok(Title));
    assert_eq!(producer(Some(Site::Device), NotOurs, true), Ok(Device));
    assert_eq!(producer(Some(Site::Pages), Ram(Class::Objects, Kind::Chunk), true), Ok(Chunk));
    // A class-B chunk in RAM is a CPU store's: its pieces are stored too.
    assert_eq!(producer(Some(Site::Pages), Ram(Class::Staging, Kind::Chunk), true), Ok(Chunk));
    assert_eq!(producer(Some(Site::Pages), Ram(Class::Objects, Kind::SlabBlock), true), Ok(Slab));
    assert_eq!(producer(Some(Site::Pages), Ram(Class::Staging, Kind::SlabBlock), true), Ok(Slab));
    assert_eq!(producer(Some(Site::Pages), NotOurs, true), Err(DESTINATION_UNBOOKED));
    // A token of the page list is the GPU's whatever the read's coding; no
    // other site knows tokens.
    assert_eq!(producer(Some(Site::Pages), Token, true), Ok(Gpu));
    assert_eq!(producer(Some(Site::Pages), Token, false), Ok(Gpu));
    // A read that is not zlib stays the title's, booked destination or not.
    for target in [NotOurs, Ram(Class::Objects, Kind::Chunk), Ram(Class::Staging, Kind::SlabBlock)] {
        for site in [None, Some(Site::Device), Some(Site::Pages)] {
            assert_eq!(producer(site, target, false), Ok(Title));
        }
    }
}

#[test]
fn a_non_zlib_or_unmarked_read_is_the_titles() {
    let file = std::ptr::dangling::<File>();
    let r = read(Codec::Plain, 0x100);
    assert_eq!(serve(r, file), Ok(Served::Read(r, file)));
    let z = read(Codec::Zlib, 0x400);
    assert_eq!(serve(z, file), Ok(Served::Read(z, file)));
}

#[test]
fn a_device_piece_needs_the_installed_store() {
    let file = std::ptr::dangling::<File>();
    let z = read(Codec::Zlib, 0x400);
    // No store in this test process: a required piece stops by name.
    if PIECES.get().is_none() {
        assert_eq!(at_site(Site::Device, || serve(z, file)).map(|_| ()), Err(NOT_INSTALLED));
    }
    assert_eq!(at_site(Site::Pages, || serve(z, file)).map(|_| ()), Err(DESTINATION_UNBOOKED));
}

fn entry(kind: u8, stored_len: u32, raw_len: u32) -> Place {
    Place { offset: 0x9000, stored_len, raw_len, kind }
}

#[test]
fn an_entry_becomes_a_read_of_the_store() {
    let z = read(Codec::Zlib, 0x8000);
    let raw = stored_read(z, entry(KIND_RAW, 0x8000, 0x8000)).unwrap();
    assert_eq!((raw.codec, raw.offset, raw.source_size, raw.destination, raw.destination_size), (Codec::Plain, 0x9000, 0x8000, z.destination, 0x8000));
    let small = read(Codec::Zlib, 0x800);
    let l = stored_read(small, entry(KIND_LZ4, 0x300, 0x800)).unwrap();
    assert_eq!((l.codec, l.source_size), (Codec::Lz4, 0x300));
    assert_eq!(stored_read(z, entry(KIND_RAW, 0x8000, 0x7000)), Err(ENTRY_SHAPE));
    assert_eq!(stored_read(z, entry(KIND_RAW, 0x4000, 0x8000)), Err(ENTRY_SHAPE));
    assert_eq!(stored_read(z, entry(9, 0x8000, 0x8000)), Err(ENTRY_SHAPE));
    assert_eq!(stored_read(z, entry(KIND_LZ4, 0, 0x8000)), Err(ENTRY_SHAPE));
}

#[test]
fn a_gpu_entry_keeps_the_titles_read_only_in_a_device_buffer_or_the_slab() {
    let z = read(Codec::Zlib, 0x8000);
    let marker = entry(KIND_TITLE, 0, 0x8000);
    assert_eq!(on_entry(Producer::Device, z, marker), Ok(None));
    assert_eq!(on_entry(Producer::Chunk, z, marker), Err(CLASS_MISMATCH));
    // A class-B GDeflate entry is a marker at the CPU sites too.
    let gpu = entry(KIND_GDEFLATE, 0x3000, 0x8000);
    assert_eq!(on_entry(Producer::Device, z, gpu), Ok(None));
    assert_eq!(on_entry(Producer::Chunk, z, gpu), Err(CLASS_MISMATCH));
    // A small chunk: the slab block does not say its class, the entry does.
    assert_eq!(on_entry(Producer::Slab, z, gpu), Ok(None));
    assert_eq!(on_entry(Producer::Slab, z, entry(KIND_LZ4, 0x3000, 0x8000)).unwrap().unwrap().codec, Codec::Lz4);
    assert_eq!(stored_read(z, marker), Err(ENTRY_SHAPE));
    assert_eq!(on_entry(Producer::Chunk, z, entry(KIND_RAW, 0x8000, 0x8000)).unwrap().unwrap().codec, Codec::Plain);
}

#[test]
fn lz4_round_trips_and_refuses_a_wrong_size() {
    let raw: Vec<u8> = (0..20_000u32).map(|i| (i % 97) as u8 ^ (i / 1000) as u8).collect();
    let block = lz4::encode(&raw).unwrap();
    assert!(block.len() < raw.len());
    let mut out = vec![0u8; raw.len()];
    lz4::decode_exact(&block, &mut out).unwrap();
    assert_eq!(out, raw);
    let mut short = vec![0u8; raw.len() - 1];
    assert_eq!(lz4::decode_exact(&block, &mut short), Err(lz4::DECODE_FAILED));
    let mut long = vec![0u8; raw.len() + 1];
    assert_eq!(lz4::decode_exact(&block, &mut long), Err(lz4::DECODE_FAILED));
    assert_eq!(lz4::decode_exact(&block[..block.len() / 2], &mut out), Err(lz4::DECODE_FAILED));
}

#[test]
fn a_store_entry_round_trips_and_play_decodes_it() {
    let dir = tempfile::tempdir().unwrap();
    let raw: Vec<u8> = (0..6000u32).map(|i| (i * 7 % 13) as u8).collect();
    let block = lz4::encode(&raw).unwrap();
    let k = key(7, 0x100, 0x55, raw.len() as u32);
    {
        let w = AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
        w.put_wait(k, KIND_LZ4, raw.len() as u32, block.clone()).unwrap();
        w.finish().unwrap();
    }
    let r = AssetStore::open_read(dir.path(), STORE_KIND, &identity()).unwrap();
    let e = r.get(k).unwrap();
    assert_eq!((e.kind, e.raw_len, e.stored_len), (KIND_LZ4, raw.len() as u32, block.len() as u32));
    let mut stored = Vec::new();
    r.read_stored(k, &mut stored).unwrap();
    let read = stored_read(Read { codec: Codec::Zlib, offset: 0x100, source_size: 0x55, destination: std::ptr::null_mut(), destination_size: raw.len() as u32 }, e).unwrap();
    assert_eq!(read.codec, Codec::Lz4);
    let mut out = vec![0u8; raw.len()];
    lz4::decode_exact(&stored, &mut out).unwrap();
    assert_eq!(out, raw);
    assert!(r.get(key(7, 0x100, 0x55, raw.len() as u32 + 1)).is_none());
}

#[test]
fn each_piece_has_one_target_by_class_codec_and_file_type() {
    let l = |codec, class, file_type: Option<u8>| Located { offset: 0, piece: Piece { source: 1, pad: 0, destination: 1, codec }, class, logical: 0, resource: file_type.map(entry_of) };
    let cpu = types(&[0x49, 0x02]);
    // CPU-bound zlib pieces: class A and file pieces, whatever the type.
    assert_eq!(target(&l(3, PieceClass::Objects, Some(0x10)), &cpu), Target::Cpu);
    assert_eq!(target(&l(3, PieceClass::Objects, Some(0x49)), &cpu), Target::Cpu);
    assert_eq!(target(&l(3, PieceClass::File, None), &cpu), Target::Cpu);
    assert_eq!(target(&l(0, PieceClass::Objects, Some(0x10)), &cpu), Target::None);
    // Class B of a listed type stays in RAM: zlib stored for the CPU,
    // stored pieces are the title's plain read.
    assert_eq!(target(&l(3, PieceClass::Gpu, Some(0x49)), &cpu), Target::Cpu);
    assert_eq!(target(&l(3, PieceClass::Gpu, Some(0x02)), &cpu), Target::Cpu);
    assert_eq!(target(&l(0, PieceClass::Gpu, Some(0x02)), &cpu), Target::None);
    // Class B of any other type is stored for the GPU: zlib, or stored with
    // equal sizes; the type list is the site table's, nothing else.
    assert_eq!(target(&l(3, PieceClass::Gpu, Some(0x10)), &cpu), Target::Gpu);
    assert_eq!(target(&l(3, PieceClass::Gpu, Some(0x49)), &types(&[])), Target::Gpu);
    assert_eq!(target(&l(0, PieceClass::Gpu, Some(0x10)), &cpu), Target::Gpu);
    let mut odd = l(0, PieceClass::Gpu, Some(0x10));
    odd.piece.source = 2;
    assert_eq!(target(&odd, &cpu), Target::GpuUnported);
    // Prebuilt acceleration structures: no entry, unless the engine's slab
    // holds the chunk; their objects are as any other.
    let facts = FileTypes { facts: vec![0x0F], ..types(&[0x49]) };
    assert_eq!(target(&l(3, PieceClass::Gpu, Some(0x0F)), &facts), Target::Facts);
    assert_eq!(target(&l(0, PieceClass::Gpu, Some(0x0F)), &facts), Target::Facts);
    assert_eq!(target(&l(3, PieceClass::Objects, Some(0x0F)), &facts), Target::Cpu);
    let mut small = l(3, PieceClass::Gpu, Some(0x0F));
    small.resource.as_mut().unwrap().gpu = 0x800;
    assert_eq!(target(&small, &facts), Target::Cpu);
    assert!(!fits(Target::Facts, KIND_LZ4) && !fits(Target::Facts, KIND_RAW));
    // An entry of the other side does not fit and is converted again.
    assert!(fits(Target::Cpu, KIND_LZ4) && fits(Target::Cpu, KIND_RAW) && fits(Target::Gpu, KIND_GDEFLATE));
    assert!(!fits(Target::Cpu, KIND_GDEFLATE) && !fits(Target::Cpu, KIND_TITLE));
    assert!(!fits(Target::Gpu, KIND_LZ4) && !fits(Target::Gpu, KIND_RAW));
}

#[test]
fn the_compiled_table_names_the_stores_by_file_type() {
    // Module types of the listed vtables (constructor bytes, row comment): the
    // prebuilt acceleration structures zbdr 0x0F, zbft 0x11 and BvhDwd 0x10 as
    // facts only. MapData (0x49) in RAM. StreamVertex (0x12) and PtFx (0x48) too:
    // readers not ruled out. Drawables, fragments and their dictionaries (0x02,
    // 0x03, 0x04) went to the GPU.
    let have = crate::streamed_chunks::store_file_types().unwrap();
    assert_eq!((have.cpu, have.facts), (vec![0x49, 0x12, 0x48], vec![0x0F, 0x11, 0x10]));
}

#[test]
fn a_cpu_store_class_b_piece_supersedes_its_gdeflate_entry_and_is_served() {
    use std::sync::atomic::AtomicBool;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.rpf");
    let mut todo = zlib_pieces(&path, 3);
    for l in &mut todo {
        l.class = PieceClass::Gpu;
        l.resource = Some(entry_of(0x49));
    }
    let archive = Archive { path: path.clone(), relative: "b.rpf".to_owned(), identity: 5 };
    let file = std::fs::File::open(&path).unwrap();
    let k = |l: &Located| key(5, l.offset, l.piece.source, l.piece.destination);
    {
        // An earlier rule stored the first piece for the GPU.
        let store = AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
        store.put_wait(k(&todo[0]), KIND_GDEFLATE, todo[0].piece.destination, vec![1; 16]).unwrap();
        store.finish().unwrap();
    }
    let store = AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
    let cancel = AtomicBool::new(false);
    let mut report = convert::Report::default();
    convert::convert_pieces(&store, &file, &archive, dir.path(), &types(&[0x49]), false, (0, 1), &todo, 1, &cancel, &mut report, &|_, _, _, _, _| {}).unwrap();
    store.finish().unwrap();
    drop(store);
    let store = AssetStore::open_read(dir.path(), STORE_KIND, &identity()).unwrap();
    assert_eq!(store.len(), 3);
    for l in &todo {
        let e = store.get(k(l)).unwrap();
        assert!(matches!(e.kind, KIND_RAW | KIND_LZ4), "kind {}", e.kind);
        // At the page site a RAM class-B chunk is served from the entry.
        let r = Read { codec: Codec::Zlib, offset: l.offset, source_size: l.piece.source, destination: 0x5000 as *mut u8, destination_size: l.piece.destination };
        assert!(from_store(&store, 5, Producer::Chunk, r).unwrap().is_some());
    }
    assert_eq!(report.raw + report.lz4, 3);
    // A class-B piece of a CPU store with no entry stops by name: zlib is
    // no producer for it.
    let l = &todo[0];
    let r = Read { codec: Codec::Zlib, offset: l.offset + 1, source_size: l.piece.source, destination: 0x5000 as *mut u8, destination_size: l.piece.destination };
    assert_eq!(from_store(&store, 5, Producer::Chunk, r), Err(PIECE_MISSING));
    assert_eq!(from_store(&store, 5, Producer::Slab, r), Err(PIECE_MISSING));
}

#[test]
fn the_stamp_names_version_rules_image_and_every_archive() {
    let dir = tempfile::tempdir().unwrap();
    let a = |rel: &str, identity| Archive { path: PathBuf::from(rel), relative: rel.to_owned(), identity };
    let cpu = types(&[0x49, 0x10]);
    let stamp = stamp_text("abc", &cpu, &[a("levels.rpf", 1), a("pack\\x\\x.rpf", 2)]);
    assert!(stamp.starts_with(&format!("version {CONVERTER_VERSION}\ncpu-stores 10,49 facts-stores \nimage abc\n")));
    assert!(!stamp_matches(dir.path(), &stamp));
    std::fs::create_dir_all(dir.path().join(STORE_KIND)).unwrap();
    std::fs::write(dir.path().join(STORE_KIND).join(convert::STAMP), &stamp).unwrap();
    assert!(stamp_matches(dir.path(), &stamp));
    assert!(!stamp_matches(dir.path(), &stamp_text("abd", &cpu, &[a("levels.rpf", 1), a("pack\\x\\x.rpf", 2)])));
    assert!(!stamp_matches(dir.path(), &stamp_text("abc", &cpu, &[a("levels.rpf", 3), a("pack\\x\\x.rpf", 2)])));
    assert!(!stamp_matches(dir.path(), &stamp_text("abc", &types(&[0x10]), &[a("levels.rpf", 1), a("pack\\x\\x.rpf", 2)])));
    // Play refuses an unfinished conversion by name.
    assert_eq!(install(dir.path(), "another").err(), Some(INCOMPLETE));
}

#[test]
fn an_earlier_stamp_spares_its_archives_only_under_the_same_rules() {
    let a = |rel: &str, identity| Archive { path: PathBuf::from(rel), relative: rel.to_owned(), identity };
    let stamp = stamp_text("old image", &types(&[0x10, 0x49]), &[a("levels.rpf", 1), a("x.rpf", 2)]);
    // Another image: the archives' pieces are the archives' bytes, still spared.
    assert_eq!(convert::converted_before(&stamp, &types(&[0x49, 0x10])), [1, 2]);
    // Another CPU store list: every archive is walked again (targets may move).
    assert!(convert::converted_before(&stamp, &types(&[0x10])).is_empty());
    // A stamp of before the rules line: walked again once.
    let legacy = format!("version {CONVERTER_VERSION}\nimage abc\narchive 0000000000000001 levels.rpf\n");
    assert!(convert::converted_before(&legacy, &types(&[0x10])).is_empty());
}

/// A one-section PE32+ image (base 0x140000000) holding `data` at RVA 0x1000.
fn pe(data: &[u8]) -> Vec<u8> {
    let mut f = vec![0u8; 0x400];
    f[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    f[0x40..0x44].copy_from_slice(b"PE\0\0");
    f[0x46..0x48].copy_from_slice(&1u16.to_le_bytes());
    f[0x54..0x56].copy_from_slice(&0xF0u16.to_le_bytes());
    f[0x58..0x5A].copy_from_slice(&0x20Bu16.to_le_bytes());
    f[0x70..0x78].copy_from_slice(&0x1_4000_0000u64.to_le_bytes());
    let s = 0x58 + 0xF0;
    let len = data.len() as u32;
    f[s + 8..s + 12].copy_from_slice(&len.to_le_bytes());
    f[s + 12..s + 16].copy_from_slice(&0x1000u32.to_le_bytes());
    f[s + 16..s + 20].copy_from_slice(&len.to_le_bytes());
    f[s + 20..s + 24].copy_from_slice(&0x400u32.to_le_bytes());
    f.extend_from_slice(data);
    f
}

fn facts(windows: &[(&str, u64, &[u8])]) -> String {
    let mut t = String::from("format = 1\n[image]\nblake3 = \"aa\"\n[scalars]\nblob_magic = 7\nstage1_selector = 4\nstage1_key_id = 1\nstage1_algorithm_index = 16\n");
    for (name, rva, bytes) in windows {
        t.push_str(&format!("[[window]]\nname = \"{name}\"\nrva = {rva}\nlen = {}\nblake3 = \"{}\"\n", bytes.len(), blake3::hash(bytes).to_hex()));
    }
    t
}

#[test]
fn key_material_comes_from_checked_image_windows() {
    // Layout at RVA 0x1000: iv 16, input 4096, rounds 16384, algorithms 76,
    // store 24 (one entry), blobs.
    let mut data = Vec::new();
    data.extend([0x11u8; 16]);
    data.extend(vec![0x22u8; 4096]);
    data.extend(vec![0x33u8; 16384]);
    data.extend(vec![0u8; 76]);
    let store_at = data.len();
    let blob_at = store_at + 24;
    let blob = [7u32.to_le_bytes().to_vec(), vec![0u8; enginehook_formats::rpf9::cipher::KEY_BLOB - 4]].concat();
    data.extend(0x99u64.to_le_bytes());
    data.extend((0x1_4000_1000u64 + blob_at as u64).to_le_bytes());
    data.extend((blob.len() as u64).to_le_bytes());
    data.extend(&blob);
    let file = pe(&data);
    let w = |off: usize, len: usize| &data[off..off + len];
    let base = 0x1000u64;
    let windows = [
        ("stage1_iv", base, w(0, 16)),
        ("input_tables", base + 16, w(16, 4096)),
        ("round_tables", base + 4112, w(4112, 16384)),
        ("algorithms", base + 20496, w(20496, 76)),
        ("key_store", base + store_at as u64, w(store_at, 24)),
        ("key_blobs", base + blob_at as u64, w(blob_at, blob.len())),
    ];
    let table = facts(&windows);
    let m = rpf9_keys::material_from(&table, &file, "AA").unwrap();
    assert_eq!((m.stage1_iv, m.input[0], m.rounds[0], m.keys.len(), m.keys[0].0, m.keys[0].1.len()), ([0x11; 16], 0x22, 0x3333_3333, 1, 0x99, blob.len()));
    assert_eq!(rpf9_keys::material_from(&table, &file, "bb").err(), Some(rpf9_keys::IMAGE));
    let mut bad = file.clone();
    bad[0x400 + 20] ^= 1;
    assert_eq!(rpf9_keys::material_from(&table, &bad, "aa").err(), Some(rpf9_keys::BYTES));
}

/// The title folder, when this workspace has it (shipped-data check).
fn title_dir() -> Option<PathBuf> {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    here.ancestors().map(|a| a.join("game/title")).find(|p| p.join("game_scarlett_master.exe").exists())
}

#[test]
fn the_shipped_textures_archive_walks_as_the_census_counted() {
    let Some(dir) = title_dir() else { return };
    let image = std::fs::read(dir.join("game_scarlett_master.exe")).unwrap();
    let hash = blake3::hash(&image).to_hex().to_string();
    let keys = rpf9_keys::material(&image, &hash).unwrap();
    let file = std::fs::File::open(dir.join("textures.rpf")).unwrap();
    let mut read = |at: u64, buf: &mut [u8]| {
        use std::os::windows::fs::FileExt;
        file.seek_read(buf, at).ok().filter(|&n| n == buf.len()).map(|_| ()).ok_or(enginehook_formats::rpf9::walk::READ)
    };
    let mut census = Census::default();
    let mut pieces = Vec::new();
    enginehook_formats::rpf9::walk::walk(&mut read, &keys, file.metadata().unwrap().len(), 0, 0, &mut census, &mut |l| pieces.push(l)).unwrap();
    // Census: 21 archives, 2,736 resource zlib
    // pieces (1,366 class A, 1,370 class B), none straddling, and 2 file
    // entries with a range table.
    assert_eq!(census.archives, 21);
    let zlib: Vec<_> = pieces.iter().filter(|l| l.piece.codec == 3).collect();
    assert_eq!(zlib.iter().filter(|l| l.class != PieceClass::File).count(), 2736);
    assert_eq!(zlib.iter().filter(|l| l.class == PieceClass::Gpu).count(), 1370);
    assert_eq!(zlib.iter().filter(|l| l.class == PieceClass::Objects).count(), 1366);
    // Every 97th zlib piece inflates to exactly its destination at its offset.
    let mut inflater = libdeflater::Decompressor::new();
    for l in zlib.iter().step_by(97) {
        let mut src = vec![0u8; l.piece.source as usize];
        read(l.offset, &mut src).unwrap();
        let mut out = vec![0u8; l.piece.destination as usize];
        crate::dstorage::title::decode_pool::inflate_exact(&mut inflater, &src, &mut out).unwrap();
    }
}

#[test]
fn a_gpu_piece_is_one_gdeflate_load_into_its_chunk() {
    use crate::dstorage::piece_store::gpu::{GPU_ENTRY, gpu_load};
    use enginehook_contract::plan::{Dst, StoredCodec};
    let z = read(Codec::Zlib, 0x8000);
    let load = gpu_load(&z, entry(KIND_GDEFLATE, 0x3000, 0x8000), 7, 0x2_0000).unwrap();
    assert_eq!((load.file, load.offset, load.stored_len, load.raw_len), (7, 0x9000, 0x3000, 0x8000));
    assert_eq!((load.codec, load.dst), (StoredCodec::GDeflate, Dst::Buffer { offset: 0x2_0000 }));
    // A CPU kind, a marker, a wrong size or an empty payload stops by name.
    for kind in [KIND_RAW, KIND_LZ4, KIND_TITLE] {
        assert_eq!(gpu_load(&z, entry(kind, 0x3000, 0x8000), 7, 0), Err(GPU_ENTRY));
    }
    assert_eq!(gpu_load(&z, entry(KIND_GDEFLATE, 0x3000, 0x7000), 7, 0), Err(ENTRY_SHAPE));
    assert_eq!(gpu_load(&z, entry(KIND_GDEFLATE, 0, 0x8000), 7, 0), Err(ENTRY_SHAPE));
}

/// The lists with these CPU stores and no others.
fn types(cpu: &[u8]) -> FileTypes {
    FileTypes { offset: 0, cpu: cpu.to_vec(), facts: Vec::new() }
}

/// A resource entry of this file type with a GPU part of a whole chunk.
fn entry_of(file_type: u8) -> enginehook_formats::rpf9::toc::Resource {
    enginehook_formats::rpf9::toc::Resource { objects: 0, gpu: 0x1000, stored: 0, offset: 0, file_type }
}

/// An archive-like file of `n` zlib pieces and the located pieces over it.
fn zlib_pieces(path: &std::path::Path, n: usize) -> Vec<Located> {
    use libdeflater::{CompressionLvl, Compressor};
    let mut c = Compressor::new(CompressionLvl::default());
    let mut file = Vec::new();
    let mut out = Vec::new();
    for i in 0..n {
        let raw: Vec<u8> = (0..4096u32).map(|b| (b as usize / 7 + i) as u8).collect();
        let mut z = vec![0u8; c.zlib_compress_bound(raw.len())];
        let len = c.zlib_compress(&raw, &mut z).unwrap();
        out.push(Located {
            offset: file.len() as u64,
            piece: Piece { source: len as u32, pad: 0, destination: raw.len() as u32, codec: 3 },
            class: PieceClass::Objects,
            logical: 0,
            resource: Some(entry_of(0x10)),
        });
        file.extend_from_slice(&z[..len]);
    }
    std::fs::write(path, file).unwrap();
    out
}

#[test]
fn a_cancelled_conversion_keeps_its_pieces_and_the_next_one_completes() {
    for compact in [false, true] {
        resume_cancelled_conversion(compact);
    }
}

fn resume_cancelled_conversion(compact: bool) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rpf");
    let todo = zlib_pieces(&path, 200);
    let archive = Archive { path: path.clone(), relative: "a.rpf".to_owned(), identity: 9 };
    let file = std::fs::File::open(&path).unwrap();
    let cancel = AtomicBool::new(false);
    let mut report = convert::Report::default();
    {
        let store = AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
        let progress = |_: &str, _: usize, _: usize, done: u64, _: u64| {
            if done >= 64 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let r = convert::convert_pieces(&store, &file, &archive, dir.path(), &types(&[]), compact, (0, 1), &todo, 1, &cancel, &mut report, &progress);
        assert_eq!(r.err(), Some(convert::CANCELLED));
        // Dropped without `finish`: no stamp, a checkpoint only.
    }
    assert!(!dir.path().join(STORE_KIND).join(convert::STAMP).exists());
    cancel.store(false, Ordering::Relaxed);
    let store = AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
    let stored = |l: &Located| store.contains(key(9, l.offset, l.piece.source, l.piece.destination));
    let have = todo.iter().filter(|l| stored(l)).count();
    assert!((64..200).contains(&have), "kept {have}");
    let rest: Vec<Located> = todo.iter().filter(|l| !stored(l)).cloned().collect();
    let mut report = convert::Report::default();
    convert::convert_pieces(&store, &file, &archive, dir.path(), &types(&[]), compact, (0, 1), &rest, 2, &cancel, &mut report, &|_, _, _, _, _| {}).unwrap();
    store.finish().unwrap();
    assert!(todo.iter().all(stored));
    let written = rest.len() as u64;
    assert_eq!((report.raw + report.lz4, report.source), if compact { (0, written) } else { (written, 0) });
}

/// A finished store of the archives 1 and 2, a piece and the records of each,
/// with its stamp; the stamp.
fn finished_store(root: &std::path::Path) -> String {
    let a = |rel: &str, identity| Archive { path: PathBuf::from(rel), relative: rel.to_owned(), identity };
    let text = stamp_text("img", &types(&[]), &[a("a.rpf", 1), a("b.rpf", 2)]);
    let store = AssetStore::open_write(root, STORE_KIND, &identity()).unwrap();
    for archive in [1, 2] {
        store.put_wait(key(archive, 0, 100, 100), KIND_RAW, 100, vec![archive as u8; 100]).unwrap();
        let none = crate::packed_bvh::table::encode(&mut Vec::new()).unwrap();
        store.put_wait(facts_key(archive), KIND_FACTS, none.len() as u32, none).unwrap();
    }
    store.finish().unwrap();
    drop(store);
    std::fs::write(root.join(STORE_KIND).join(convert::STAMP), &text).unwrap();
    text
}

fn flip(path: &std::path::Path, at: usize) {
    let mut bytes = std::fs::read(path).unwrap();
    bytes[at] ^= 0xFF;
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_matching_stamp_counts_only_beside_its_whole_store() {
    let dir = tempfile::tempdir().unwrap();
    let kind = dir.path().join(STORE_KIND);
    let stamp = finished_store(dir.path());
    let open = || AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
    assert!(convert::finished(dir.path(), &stamp) && !convert::finished(dir.path(), "another"));
    assert_eq!(convert::spared(dir.path(), &open(), &types(&[])), [1, 2]);
    // A conversion stopped after a checkpoint, its archive gone again: the
    // stamp matches, the store is not finished and keeps what it holds.
    let store = open();
    store.put_wait(key(3, 0, 100, 100), KIND_RAW, 100, vec![3; 100]).unwrap();
    drop(store);
    assert!(stamp_matches(dir.path(), &stamp) && !convert::finished(dir.path(), &stamp));
    // The same once the checkpoint took the final manifest's place.
    for name in ["store.manifest", "store.manifest.copy"] {
        std::fs::remove_file(kind.join(name)).unwrap();
    }
    assert!(stamp_matches(dir.path(), &stamp) && !convert::finished(dir.path(), &stamp));
    let store = open();
    assert_eq!(convert::spared(dir.path(), &store, &types(&[])), [1, 2]);
    store.finish().unwrap();
    drop(store);
    assert!(convert::finished(dir.path(), &stamp));
    // The payloads are gone: every archive is converted again.
    std::fs::remove_file(kind.join("store.data")).unwrap();
    assert!(stamp_matches(dir.path(), &stamp) && !convert::finished(dir.path(), &stamp));
    assert!(convert::spared(dir.path(), &open(), &types(&[])).is_empty());
}

#[test]
fn plays_open_of_a_damaged_store_has_the_next_start_convert_it() {
    use enginehook_cache::{CACHE_ENTRY_CORRUPT, CACHE_STORE_CORRUPT};
    let records = |root: &std::path::Path| {
        for name in ["store.manifest", "store.manifest.copy"] {
            flip(&root.join(STORE_KIND).join(name), 100);
        }
    };
    // The payload written last is the records of archive 2.
    let payload = |root: &std::path::Path| {
        let data = root.join(STORE_KIND).join("store.data");
        flip(&data, std::fs::metadata(&data).unwrap().len() as usize - 1);
    };
    let hurts: [(&dyn Fn(&std::path::Path), _); 2] = [(&records, CACHE_STORE_CORRUPT), (&payload, CACHE_ENTRY_CORRUPT)];
    for (hurt, refusal) in hurts {
        let dir = tempfile::tempdir().unwrap();
        let stamp = finished_store(dir.path());
        assert!(convert::open_store(dir.path(), &stamp).is_ok());
        hurt(dir.path());
        assert!(convert::finished(dir.path(), &stamp), "the header says nothing of it");
        assert_eq!(convert::open_store(dir.path(), &stamp).err(), Some(refusal));
        assert!(!convert::finished(dir.path(), &stamp));
        let store = AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
        assert!(convert::spared(dir.path(), &store, &types(&[])).is_empty(), "every archive is converted again");
    }
    // Any other refusal says nothing against the store.
    let dir = tempfile::tempdir().unwrap();
    let stamp = finished_store(dir.path());
    let held = convert::open_store(dir.path(), &stamp).unwrap();
    assert!(convert::open_store(dir.path(), &stamp).is_err(), "its lock is taken");
    drop(held);
    assert!(convert::finished(dir.path(), &stamp));
}

/// The manifests of the store under `root` as a program before the mark
/// (2.1 and earlier) writes them.
fn by_an_older_program(root: &std::path::Path) {
    for name in ["store.manifest", "store.manifest.copy", "store.checkpoint"] {
        let path = root.join(STORE_KIND).join(name);
        let Ok(mut image) = std::fs::read(&path) else { continue };
        image[12] &= !8;
        let head = xxhash_rust::xxh3::xxh3_64(&image[..56]);
        image[56..64].copy_from_slice(&head.to_le_bytes());
        std::fs::write(path, image).unwrap();
    }
}

#[test]
fn a_stamp_does_not_count_after_an_older_program_wrote_to_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let stamp = finished_store(dir.path());
    let open = || AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
    // 2.1 converts by its own rule and is stopped: a piece has its kind now,
    // and our stamp is still there.
    let store = open();
    store.put_replace_wait(key(1, 0, 100, 100), KIND_LZ4, 100, vec![9; 50]).unwrap();
    drop(store);
    by_an_older_program(dir.path());
    assert!(stamp_matches(dir.path(), &stamp) && !convert::finished(dir.path(), &stamp));
    let store = open();
    assert_eq!(store.get(key(1, 0, 100, 100)).unwrap().kind, KIND_LZ4);
    assert!(!convert::fits(Target::Gpu, KIND_LZ4));
    assert!(convert::spared(dir.path(), &store, &types(&[])).is_empty(), "every archive is walked, each entry's kind checked");
    // A build that spared them ended such a store with the wrong kinds in it:
    // whole, and still not finished.
    store.finish().unwrap();
    drop(store);
    by_an_older_program(dir.path());
    assert!(AssetStore::finished(dir.path(), STORE_KIND, &identity()) && !convert::finished(dir.path(), &stamp));
    assert!(convert::spared(dir.path(), &open(), &types(&[])).is_empty());
}

#[test]
fn a_stop_at_an_entry_that_does_not_fit_has_the_next_start_check_the_store() {
    let read = Read { offset: 0, source_size: 100, ..read(Codec::Zlib, 100) };
    for (refusal, forgets) in [(crate::dstorage::piece_store::gpu::GPU_ENTRY, true), (PIECE_MISSING, true), (crate::dstorage::piece_store::gpu::GPU_NO_STORAGE, false)] {
        let dir = tempfile::tempdir().unwrap();
        let stamp = finished_store(dir.path());
        let store = AssetStore::open_read(dir.path(), STORE_KIND, &identity()).unwrap();
        forget_unfit(&store, 1, &read, refusal);
        drop(store);
        assert_eq!(convert::finished(dir.path(), &stamp), !forgets);
        let store = AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
        assert_eq!(convert::spared(dir.path(), &store, &types(&[])).is_empty(), forgets);
    }
}

// VINT, 2026-12-30. No GPU or title needed. Read back the same source
// stream through the decoder used by the title's CPU queue.
#[test]
fn selective_requires_an_exact_validated_cpu_key_and_leaves_gpu_strict() {
    use std::sync::atomic::AtomicBool;
    use crate::dstorage::piece_store::gpu::{gpu_load, GPU_ENTRY};
    use crate::dstorage::title::decode_pool::Decoder;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.rpf");
    let mut todo = zlib_pieces(&path, 3);
    todo[1].class = PieceClass::File;
    todo[1].resource = None;
    todo[2].class = PieceClass::Gpu;
    todo[2].resource = Some(entry_of(0x49));
    let archive = Archive { path: path.clone(), relative: "source.rpf".to_owned(), identity: 9 };
    let file = std::fs::File::open(&path).unwrap();
    let store = AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
    let mut report = convert::Report::default();
    convert::convert_pieces(&store, &file, &archive, dir.path(), &types(&[0x49]), true, (0, 1), &todo, 1,
        &AtomicBool::new(false), &mut report, &|_, _, _, _, _| {}).unwrap();
    assert_eq!((report.source, report.source_bytes, report.raw + report.lz4), (3, 3 * 4096, 0));
    store.finish().unwrap();
    drop(store);
    let store = AssetStore::open_read_exact(dir.path(), STORE_KIND, &identity()).unwrap();
    let source = std::fs::read(&path).unwrap();
    let mut decoder = Decoder::default();
    for (i, l) in todo.iter().enumerate() {
        let mut out = vec![0u8; 4096];
        let z = Read { codec: Codec::Zlib, offset: l.offset, source_size: l.piece.source, destination: out.as_mut_ptr(), destination_size: 4096 };
        for p in [Producer::Chunk, Producer::Device, Producer::Slab] {
            assert_eq!(cpu_read(&store, true, 9, p, z), Ok(CpuRead::Source));
            assert_eq!(cpu_read(&store, false, 9, p, z), Err(CLASS_MISMATCH));
        }
        let cpu = |a, z| cpu_read(&store, true, a, Producer::Chunk, z);
        assert_eq!(cpu(10, z), Err(PIECE_MISSING));
        assert_eq!(cpu(9, Read { offset: z.offset + 1, ..z }), Err(PIECE_MISSING));
        assert_eq!(cpu(9, Read { source_size: z.source_size + 1, ..z }), Err(PIECE_MISSING));
        assert_eq!(cpu(9, Read { destination_size: 4095, ..z }), Err(PIECE_MISSING));
        assert_eq!(cpu(9, Read { codec: Codec::Plain, ..z }), Err(ENTRY_SHAPE));
        assert_eq!(cpu_read(&store, true, 9, Producer::Gpu, z), Err(CLASS_MISMATCH));
        let marker = store.get(key(9, z.offset, z.source_size, z.destination_size)).unwrap();
        assert_eq!(gpu_load(&z, marker, 1, 0), Err(GPU_ENTRY));
        let start = z.offset as usize;
        decoder.decode(&source[start..start + z.source_size as usize], z).unwrap();
        assert!(out.iter().enumerate().all(|(j, &b)| b == (j / 7 + i) as u8));
    }
}

#[test]
fn preparation_uses_fastest_gdeflate_for_gpu_and_texture_outputs() {
    use enginehook_cache::Level;
    assert_eq!(convert::GPU_LEVEL, Level::Fastest);
    assert_eq!(crate::dstorage::texture_store::prewarm::PREWARM_LEVEL, Level::Fastest);
}

#[test]
fn selective_rejects_a_malformed_marker_even_for_an_exact_key() {
    let dir = tempfile::tempdir().unwrap();
    let z = read(Codec::Zlib, 4096);
    let k = key(9, z.offset, z.source_size, z.destination_size);
    for (raw_len, bytes) in [(4095, vec![1]), (4096, vec![1, 1])] {
        let store = AssetStore::open_write(dir.path(), STORE_KIND, &identity()).unwrap();
        store.put_replace_wait(k, KIND_CPU_SOURCE, raw_len, bytes).unwrap();
        store.finish().unwrap();
        drop(store);
        let store = AssetStore::open_read_exact(dir.path(), STORE_KIND, &identity()).unwrap();
        assert_eq!(cpu_read(&store, true, 9, Producer::Device, z), Err(ENTRY_SHAPE));
    }
}
