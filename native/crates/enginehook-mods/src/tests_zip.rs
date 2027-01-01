use std::path::Path;

use crate::layout::Layer;
use crate::manifest::Target;
use crate::zip::Archive;
use crate::{Mode, Status, scan};

fn target() -> Target {
    Target { title: "gta6".into(), platform: "xbox-series".into(), build: "1.0.2.1".into(), program: "3.0.0".into() }
}

/// One entry of a hand-made zip.
struct Made<'a> {
    name: &'a str,
    data: &'a [u8],
    deflate: bool,
    /// Lies and oddities, to try the limits.
    flags: u16,
    stated_size: Option<u32>,
    unix_mode: u32,
}

fn entry<'a>(name: &'a str, data: &'a [u8], deflate: bool) -> Made<'a> {
    Made { name, data, deflate, flags: 0, stated_size: None, unix_mode: 0 }
}

fn make_zip(path: &Path, entries: &[Made]) {
    let mut out: Vec<u8> = Vec::new();
    let mut dir: Vec<u8> = Vec::new();
    for e in entries {
        let packed = if e.deflate {
            let mut c = libdeflater::Compressor::new(libdeflater::CompressionLvl::default());
            let mut buf = vec![0u8; c.deflate_compress_bound(e.data.len())];
            let n = c.deflate_compress(e.data, &mut buf).unwrap();
            buf.truncate(n);
            buf
        } else {
            e.data.to_vec()
        };
        let method: u16 = if e.deflate { 8 } else { 0 };
        let crc = libdeflater::crc32(e.data);
        let size = e.stated_size.unwrap_or(e.data.len() as u32);
        let at = out.len() as u32;
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        for v in [20u16, e.flags, method, 0, 0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc, packed.len() as u32, size] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(e.name.as_bytes());
        out.extend_from_slice(&packed);
        dir.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        for v in [if e.unix_mode != 0 { 0x0314u16 } else { 20 }, 20, e.flags, method, 0, 0] {
            dir.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc, packed.len() as u32, size] {
            dir.extend_from_slice(&v.to_le_bytes());
        }
        for v in [e.name.len() as u16, 0, 0, 0, 0] {
            dir.extend_from_slice(&v.to_le_bytes());
        }
        dir.extend_from_slice(&(e.unix_mode << 16).to_le_bytes());
        dir.extend_from_slice(&at.to_le_bytes());
        dir.extend_from_slice(e.name.as_bytes());
    }
    let dir_at = out.len() as u32;
    out.extend_from_slice(&dir);
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
    for v in [entries.len() as u16, entries.len() as u16] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
    out.extend_from_slice(&dir_at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, out).unwrap();
}

#[test]
fn a_zip_is_a_mod_and_is_unpacked_once_into_our_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    let big = vec![7u8; 100_000];
    make_zip(
        &mods.join("Car Pack.zip"),
        &[
            entry("mods/", b"", false),
            entry("mods/common/data/handling.meta", b"<handling/>", true),
            entry("mods/stream/car/car.zft", &big, true),
            entry("scripts/spawn.luau", b"code", false),
        ],
    );
    // Reading alone unpacks nothing.
    let seen = scan(&mods, &target(), &Mode { unpack: false, no_mods: false, served: &Layer::ALL });
    assert!(seen.mods[0].unpack_pending && seen.mods[0].status == Status::Active);
    assert!(!mods.join(".enginehook").exists());
    let s = scan(&mods, &target(), &Mode { unpack: true, no_mods: false, served: &Layer::ALL });
    let m = &s.mods[0];
    assert_eq!((m.manifest.id.as_str(), m.status, m.unpack_pending), ("car-pack", Status::Active, false));
    let handling = s.index.data_for("common:/data/handling.meta").unwrap();
    assert!(handling.path.starts_with(mods.join(".enginehook").join("unpacked")));
    assert_eq!(std::fs::read(&handling.path).unwrap(), b"<handling/>");
    assert_eq!(std::fs::read(&s.index.stream["car/car.zft"].path).unwrap(), big);
    // The second start finds it unpacked: nothing is written again.
    let stamp = std::fs::metadata(&handling.path).unwrap().modified().unwrap();
    let again = scan(&mods, &target(), &Mode { unpack: true, no_mods: false, served: &Layer::ALL });
    assert_eq!(std::fs::metadata(&again.index.data_for("common:/data/handling.meta").unwrap().path).unwrap().modified().unwrap(), stamp);
}

#[test]
fn data_only_unpacks_the_enabled_zips_after_order_resolution() {
    let root = tempfile::tempdir().unwrap();
    let mods = root.path().join("mods");
    make_zip(&mods.join("a.zip"), &[entry("data/common/a.xml", b"off", true)]);
    make_zip(&mods.join("b.zip.disabled"), &[entry("data/common/b.xml", b"on", true)]);
    make_zip(&mods.join("c.zip"), &[entry("stream/c.zft", b"model", true)]);
    crate::set_enabled(&mods, "a", false).unwrap();
    crate::set_enabled(&mods, "b", true).unwrap();
    let s = scan(&mods, &target(), &Mode { unpack: true, no_mods: false, served: &[Layer::Data] });
    assert_eq!(s.order, vec![1]);
    assert_eq!(std::fs::read(&s.index.data_for("common:/b.xml").unwrap().path).unwrap(), b"on");
    assert!(!s.mods[0].root.exists() && !s.mods[2].root.exists());
}

#[test]
fn unreadable_manifests_do_not_enable_mods_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path();
    let data = "data/common/a.xml";
    let oversized = vec![b' '; crate::json::MAX_BYTES + 1];
    for (folder, bytes) in [("large", oversized.as_slice()), ("bad-encoding", b"{\"id\":\"\xff\"}".as_slice())] {
        let root = mods.join(folder);
        std::fs::create_dir_all(root.join("data/common")).unwrap();
        std::fs::write(root.join("mod.json"), bytes).unwrap();
        std::fs::write(root.join(data), "file").unwrap();
        make_zip(&mods.join(format!("{folder}-zip.zip")), &[
            entry("mod.json", bytes, false),
            entry(data, b"file", false),
        ]);
    }
    let scan = scan(mods, &target(), &Mode { unpack: true, no_mods: false, served: &Layer::ALL });
    assert_eq!(scan.mods.len(), 4);
    assert!(scan.mods.iter().all(|m| m.status == Status::Unreadable));
    assert!(scan.index.is_empty());
    assert!(!mods.join(crate::OWN_DIR).exists());
}

#[test]
fn a_zip_outside_the_limits_is_refused_in_plain_words() {
    let dir = tempfile::tempdir().unwrap();
    let refused = |name: &str, entries: &[Made]| -> String {
        let path = dir.path().join(name);
        make_zip(&path, entries);
        Archive::open(&path).unwrap_err().0
    };
    assert!(refused("escape.zip", &[entry("../outside.txt", b"x", false)]).contains("would leave its folder"));
    assert!(refused("absolute.zip", &[entry("/etc/x", b"x", false)]).contains("would leave its folder"));
    assert!(refused("drive.zip", &[entry("C:/x", b"x", false)]).contains("would leave its folder"));
    assert!(refused("twice.zip", &[entry("a/X.txt", b"x", false), entry("a/x.txt", b"y", false)]).contains("twice"));
    assert!(refused("password.zip", &[Made { flags: 1, ..entry("a.txt", b"x", false) }]).contains("password"));
    assert!(refused("link.zip", &[Made { unix_mode: 0o120777, ..entry("a", b"/etc/passwd", false) }]).contains("link"));
    assert!(refused("bomb.zip", &[Made { stated_size: Some(900 << 20), ..entry("a.bin", &[0u8; 2048], true) }]).contains("far more than it holds"));
    assert!(refused("huge.zip", &[Made { stated_size: Some(0xF000_0000), ..entry("a.bin", b"x", true) }]).contains("larger than 1 GiB"));
    std::fs::write(dir.path().join("not.zip"), b"hello, this is not a zip file at all").unwrap();
    assert!(Archive::open(&dir.path().join("not.zip")).unwrap_err().0.contains("not a zip"));

    // A damaged entry stops the unpacking, and what it left does not count.
    let path = dir.path().join("damaged.zip");
    make_zip(&path, &[entry("a.txt", b"good bytes", false)]);
    let mut bytes = std::fs::read(&path).unwrap();
    let at = bytes.windows(4).position(|w| w == b"good").unwrap();
    bytes[at] ^= 0xff;
    std::fs::write(&path, bytes).unwrap();
    let dest = dir.path().join("out");
    // The user may have cleared the cached folder without the adjacent marker.
    std::fs::write(dir.path().join("out.complete"), "1").unwrap();
    assert!(Archive::open(&path).unwrap().unpack(&dest).unwrap_err().0.contains("damaged"));
    assert!(!crate::zip::unpacked(&dest), "a folder without its mark is not an unpacked zip");

    // In the folder, the mod is left out with its name and the others load.
    let mods = dir.path().join("mods");
    make_zip(&mods.join("bad.zip"), &[entry("../x", b"x", false)]);
    make_zip(&mods.join("good.zip"), &[entry("data/common/a.xml", b"x", false)]);
    let s = scan(&mods, &target(), &Mode { unpack: true, no_mods: false, served: &Layer::ALL });
    assert_eq!(s.mods[0].status, Status::Unreadable);
    assert!(s.sentences()[0].starts_with("\"bad\" is not used: the zip cannot be unpacked"));
    assert_eq!(s.mods[1].status, Status::Active);
}
