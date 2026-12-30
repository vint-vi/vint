//! The converted-asset list: the record format, its torn tail, its identity
//! and the plan facts (no device, no cache).

use enginehook_cache::Key;
use enginehook_contract::plan::{ClearValue, Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};
use enginehook_contract::texture::Swizzle;

use super::*;

fn plan() -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 256, height: 128, depth_or_array: 6, mips: 9, samples: 1 },
        format: 71,
        flags: TextureFlags { deny_shader_resource: false, ..TextureFlags::default() },
        purpose: Purpose::GpuOnly,
        decode: Decode::Detile { swizzle: Swizzle::SW_4KB_S },
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    }
}

fn unit(first: u32, count: u32, key: [u8; 16]) -> Unit {
    let id = UnitId { first, count, top: 2, archive: 0xA0, logical: 0x30_0000 + u64::from(first), size: 0x400, codecs: 1 << 0x21 };
    Unit { id, key: Key::from_content(key) }
}

fn listed(seed: u8) -> Listed {
    let id = ReadId { archive: 0xA0 + u64::from(seed), offset: 0x1000, source_size: 300, destination_size: 4096, codec: 0x21, staging_offset: 64 };
    Listed {
        desc: [seed; 14],
        facts: Facts::of(&plan()).unwrap(),
        top: 2,
        image: 4160,
        units: vec![unit(2, 7, [seed; 16]), unit(11, 7, [seed ^ 0xFF; 16])],
        reads: vec![ListedRead { id, path: "C:\\game\\x.rpf".encode_utf16().collect() }, ListedRead { id: ReadId { codec: 0, ..id }, path: Vec::new() }],
    }
}

fn file(identity: &str, records: &[Listed]) -> Vec<u8> {
    let mut bytes = header(identity);
    for r in records {
        encode_listed(&mut bytes, r);
    }
    bytes
}

#[test]
fn records_round_trip_with_every_fact() {
    let records = [listed(1), listed(2)];
    let bytes = file("img v1", &records);
    let list = parse(&bytes, "img v1");
    assert_eq!(list, Parsed { records: records.to_vec(), unread: Vec::new(), end: Some(bytes.len()) });
}

#[test]
fn a_torn_tail_ends_the_list_and_another_identity_is_empty() {
    let bytes = file("img v1", &[listed(1), listed(2)]);
    let one = file("img v1", &[listed(1)]).len();
    let list = parse(&bytes[..bytes.len() - 3], "img v1");
    assert_eq!(list.records, vec![listed(1)], "a cut record is dropped");
    assert_eq!(list.end, Some(one), "play truncates there");
    let mut flipped = bytes.clone();
    *flipped.last_mut().unwrap() ^= 1;
    assert_eq!(parse(&flipped, "img v1").records.len(), 1, "a checksum mismatch ends the list");
    assert_eq!(parse(&bytes, "img v2"), Parsed::default(), "another converter or image");
}

#[test]
fn the_identity_names_the_image_and_the_converter() {
    assert_eq!(identity("abc"), format!("abc {}", crate::dstorage::texture_store::stored::CONVERTER_VERSION));
}

#[test]
fn key_bytes_give_the_key_back() {
    let k = Key::from_content([3, 1, 4, 1, 5, 9, 2, 6, 5, 3, 5, 8, 9, 7, 9, 3]);
    assert_eq!(Key::from_content(key_bytes(k)), k);
}

#[test]
fn facts_keep_what_the_conversion_reads_and_only_tiled_gpu_textures() {
    let mut p = plan();
    p.flags.unordered_access = true;
    p.cast = 72;
    p.clear = Some(ClearValue::Color { format: 71, rgba: [0; 4] });
    let back = Facts::of(&p).unwrap().plan();
    assert_eq!((back.shape, back.format, back.decode, back.purpose), (p.shape, p.format, p.decode, p.purpose));
    assert!(back.flags.unordered_access && !back.flags.render_target);
    let mut linear = plan();
    linear.decode = Decode::None;
    assert_eq!(Facts::of(&linear), None);
    let mut upload = plan();
    upload.purpose = Purpose::Upload { persistent_map: false };
    assert_eq!(Facts::of(&upload), None);
}

#[test]
fn rewrite_replaces_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    rewrite(&path, "img v1", &[listed(1), listed(2)]).unwrap();
    assert_eq!(read(&path, "img v1").unwrap().len(), 2);
    rewrite(&path, "img v1", &[listed(2)]).unwrap();
    assert_eq!(read(&path, "img v1").unwrap(), vec![listed(2)]);
    assert!(read(&dir.path().join("none"), "img v1").unwrap().is_empty(), "no list is an empty list");
}

#[test]
fn a_note_without_the_list_is_refused_by_name() {
    // The test process never opens the play list: no silent drop.
    if APPENDER.get().is_none() {
        let mut units = vec![unit(0, 1, [1; 16])];
        let none: [(ReadId, &[u16]); 0] = [];
        let facts = Facts::of(&plan()).unwrap();
        assert_eq!(note(&[0; 14], &facts, 0, 0, &mut units, none.into_iter()), Err(crate::dstorage::texture_store::stored::NOT_INSTALLED));
    }
}

/// Notes `l` and appends it as play's background job does.
fn missed<F: Tail>(appender: &Appender<F>, l: &Listed) {
    encode_listed(&mut appender.pending.lock().unwrap(), l);
    appender.append_in_background();
}

#[test]
fn a_bad_or_newer_record_in_the_middle_costs_itself_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    let mut bytes = file("img v1", &[listed(1), listed(2)]);
    bytes[file("img v1", &[listed(1)]).len() + 20] ^= 1;
    let newer = records::frame(b"what a newer version writes");
    bytes.extend_from_slice(&newer);
    encode_listed(&mut bytes, &listed(3));
    std::fs::write(&path, &bytes).unwrap();

    missed(&Appender::open(&path, "img v1"), &listed(4));
    encode_listed(&mut bytes, &listed(4));
    assert_eq!(std::fs::read(&path).unwrap(), bytes, "play only adds");
    assert_eq!(read(&path, "img v1").unwrap(), [listed(1), listed(3), listed(4)]);
    // The conversion's rewrite keeps the newer version's record.
    rewrite(&path, "img v1", &[listed(3)]).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), [file("img v1", &[listed(3)]), newer].concat());
}

#[test]
fn a_list_that_cannot_be_read_stays_and_play_goes_on() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    let bytes = file("img v1", &[listed(1)]);
    std::fs::write(&path, &bytes).unwrap();
    let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    let appender = Appender::open(&path, "img v1");
    drop(lock);
    missed(&appender, &listed(2));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

/// A file's bytes on a disk with room for `.1` more.
#[derive(Clone)]
struct Disk(std::sync::Arc<Mutex<(Vec<u8>, usize)>>);

impl std::io::Write for Disk {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let (bytes, room) = &mut *self.0.lock().unwrap();
        let n = buf.len().min(*room);
        if n == 0 {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        *room -= n;
        bytes.extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Tail for Disk {
    fn cut(&mut self, len: u64) -> std::io::Result<()> {
        self.0.lock().unwrap().0.truncate(len as usize);
        Ok(())
    }
}

#[test]
fn a_full_disk_costs_the_notes_and_never_the_game() {
    let start = file("img v1", &[listed(1)]);
    let disk = Disk(std::sync::Arc::new(Mutex::new((start.clone(), 40))));
    let appender = Appender::over(Some(Log::new(disk.clone(), start.len() as u64)), HashSet::new());
    missed(&appender, &listed(2));
    assert_eq!(disk.0.lock().unwrap().0, start, "no half record");
    disk.0.lock().unwrap().1 = 10_000;
    missed(&appender, &listed(3));
    assert_eq!(disk.0.lock().unwrap().0, file("img v1", &[listed(1), listed(3)]));
}
