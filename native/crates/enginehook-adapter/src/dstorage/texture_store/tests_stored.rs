//! The converted-asset key and the hit / miss decision (no device, no cache).

use enginehook_cache::{Key, Place};
use enginehook_contract::plan::{Dst, StoredCodec};

use super::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn entry(kind: u8) -> Place {
    Place { offset: 4096, stored_len: 100, raw_len: 0x5000, kind }
}

#[test]
fn the_archive_identity_is_the_path_under_the_title_root_its_size_and_time() {
    let a = archive_identity(&wide("data\\ttdb\\x.ttpf"), 10, 7);
    assert_eq!(a, archive_identity(&wide("\\Data/TTDB\\X.ttpf"), 10, 7), "case, separators and the leading one");
    assert_ne!(a, archive_identity(&wide("data\\ttdb\\y.ttpf"), 10, 7), "path");
    assert_ne!(a, archive_identity(&wide("data\\ttdb\\x.ttpf"), 11, 7), "size");
    assert_ne!(a, archive_identity(&wide("data\\ttdb\\x.ttpf"), 10, 8), "write time");
}

#[test]
fn a_sealed_entry_is_a_load_of_its_pack_range_into_the_mips() {
    let key_file = || Ok(43);
    let served = serve(Some(entry(KIND_TEXTURE_MIPS)), key_file, 2, 3).unwrap();
    assert_eq!(
        served,
        Serve::Load(Load { file: 43, offset: 4096, stored_len: 100, raw_len: 0x5000, codec: StoredCodec::GDeflate, dst: Dst::Texture { first: 2, count: 3, top: 0 } })
    );
}

#[test]
fn a_miss_is_answered_as_missing() {
    let never = || -> Result<u32, Refusal> { panic!("no file is opened for a miss") };
    assert_eq!(serve(None, never, 0, 1), Ok(Serve::Miss));
}

#[test]
fn a_foreign_or_empty_entry_and_a_refused_open_stop_by_name() {
    let never = || -> Result<u32, Refusal> { panic!("checked before any open") };
    assert_eq!(serve(Some(entry(9)), never, 0, 1), Err(ENTRY_SHAPE));
    assert_eq!(serve(Some(Place { raw_len: 0, ..entry(KIND_TEXTURE_MIPS) }), never, 0, 1), Err(ENTRY_SHAPE));
    let refused = || Err(enginehook_d3d12::storage::OPEN_FAILED);
    assert_eq!(serve(Some(entry(KIND_TEXTURE_MIPS)), refused, 0, 1), Err(enginehook_d3d12::storage::OPEN_FAILED));
    let _ = Key::from_content([0; 16]);
}

#[test]
fn a_file_keys_on_its_path_under_the_root_wherever_the_title_is_installed() {
    let one = tempfile::tempdir().unwrap();
    let two = tempfile::tempdir().unwrap();
    let mut stamps = Vec::new();
    for dir in [&one, &two] {
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        let path = dir.path().join("data").join("Archive.rpf");
        std::fs::write(&path, [1u8; 10]).unwrap();
        stamps.push(path);
    }
    // Same size; the same write time makes the two installs one identity.
    let t = std::fs::metadata(&stamps[0]).unwrap().modified().unwrap();
    std::fs::File::options().write(true).open(&stamps[1]).unwrap().set_modified(t).unwrap();
    let w = |p: &std::path::Path| -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        p.as_os_str().encode_wide().collect()
    };
    let a = file_identity_under(&w(one.path()), &w(&stamps[0]));
    assert_eq!(a, file_identity_under(&w(two.path()), &w(&stamps[1])), "another install folder");
    let upper: std::path::PathBuf = stamps[0].to_string_lossy().to_uppercase().into();
    assert_eq!(a, file_identity_under(&w(one.path()), &w(&upper)), "another case");
    let (len, written) = file_stamp(&w(&stamps[0]));
    assert_eq!(a, archive_identity(&wide("data\\Archive.rpf"), len, written), "the walk's identity");
    std::fs::write(&stamps[0], [1u8; 11]).unwrap();
    assert_ne!(a, file_identity_under(&w(one.path()), &w(&stamps[0])), "a changed archive is a new identity");
}

#[test]
fn the_cache_identity_is_the_converter_not_the_image() {
    let id = identity();
    assert_eq!(id.image_hash, CONTENT_KEYED);
    assert_eq!(id.producer_version, CONVERTER_VERSION);
}

#[test]
fn an_image_named_store_of_this_version_is_adopted_not_cleared() {
    use enginehook_cache::Adopted;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // A store written when the identity named the title image.
    let old = Identity { image_hash: "b99f".into(), ..identity() };
    let key = Key::from_content([7; 16]);
    {
        let s = AssetStore::open_write(root, "assets", &old).unwrap();
        s.put_wait(key, KIND_TEXTURE_MIPS, 4, vec![1, 2, 3, 4]).unwrap();
        s.finish().unwrap();
    }
    assert_eq!(adopt_earlier(root).unwrap(), Adopted::From(old));
    let s = AssetStore::open_read(root, "assets", &identity()).unwrap();
    let mut out = Vec::new();
    assert!(s.read_stored(key, &mut out).unwrap().is_some(), "the converted unit survives the identity change");
    assert_eq!(out, [1, 2, 3, 4]);
}

#[test]
fn a_store_of_another_converter_version_is_not_adopted() {
    let earlier = Identity { producer_version: "texture-units-1".into(), ..identity() };
    assert!(!adopts(&earlier), "its keys hash another version: never hit, so this version has a store of its own");
    assert!(!adopts(&Identity { producer: "other".into(), ..identity() }));
    assert!(adopts(&Identity { image_hash: "any image".into(), ..identity() }));
}

/// Another converter version's store and stamp stay as they are beside this
/// one's, and a return to that version finds both.
#[test]
fn a_store_of_another_converter_version_stays_beside_with_its_stamp() {
    use crate::dstorage::texture_store::stamp::{STAMP, evict_older, stamp_matches, store_dir, write};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let earlier = Identity { producer_version: "texture-units-1".into(), ..identity() };
    let key = Key::from_content([7; 16]);
    let fill = |identity: &Identity| {
        let s = AssetStore::open_write(root, "assets", identity).unwrap();
        s.put_wait(key, KIND_TEXTURE_MIPS, 4, vec![1, 2, 3, 4]).unwrap();
        s.finish().unwrap();
        s.dir().to_path_buf()
    };
    let old = fill(&earlier);
    std::fs::write(old.join(STAMP), "earlier").unwrap();
    assert!(!stamp_matches(root, "earlier"), "another version's stamp is not this one's");
    adopt_earlier(root).unwrap();
    assert_eq!(fill(&identity()), store_dir(root).unwrap());
    write(root, "now").unwrap();
    assert!(stamp_matches(root, "now"));
    assert_eq!(evict_older(root).unwrap().generations, 0, "the one used just before stays");
    assert_eq!(std::fs::read_to_string(old.join(STAMP)).unwrap(), "earlier");
    assert!(AssetStore::open_read(root, "assets", &earlier).unwrap().contains(key));
}
