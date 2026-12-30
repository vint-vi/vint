use super::Error;
use super::cipher::{KEY_UNKNOWN, KeyMaterial, cbc_decrypt};
use super::toc::{self, ATTR_FILE, ATTR_RANGES, ATTR_RESOURCE, CODEC_ZLIB, Header, MAGIC, Piece, Resource, Toc};
use super::walk::{self, Census, Class, Located, STORED_SIZE, STRADDLES};

/// The deterministic generator the golden was made with (xorshift64).
struct Gen(u64);
impl Gen {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

const BLOB_MAGIC: u32 = 0x1234_5678;

/// Synthetic tables and one key (`id` 7, algorithm 0x10): the cipher's shape,
/// not the title's data.
fn material() -> KeyMaterial {
    let mut g = Gen(0x9E37_79B9_7F4A_7C15);
    let input: Vec<u8> = (0..4096).map(|_| g.next() as u8).collect();
    let rounds: Vec<u32> = (0..4096).map(|_| g.next() as u32).collect();
    let mut blob = BLOB_MAGIC.to_le_bytes().to_vec();
    for _ in 0..60 {
        blob.extend_from_slice(&(g.next() as u32).to_le_bytes());
    }
    blob.extend((0..4096).map(|_| g.next() as u8));
    let mut algorithms = vec![0u32; 0x13];
    algorithms[16] = 0x10;
    KeyMaterial {
        input,
        rounds,
        algorithms,
        keys: vec![((7u64 << 32) | (2 << 24), blob)],
        blob_magic: BLOB_MAGIC,
        stage1_selector: 4,
        stage1_key_id: 7,
        stage1_algorithm_index: 16,
        stage1_iv: [0xA5; 16],
    }
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

#[test]
fn cbc_matches_the_reference_port_and_chains_across_ranges() {
    // Golden from the read-only reference port that decrypts every shipped
    // TOC (workspace scratch), on the same synthetic tables.
    let m = material();
    m.check().unwrap();
    let k = m.schedule(7, 0x10).unwrap();
    let mut buf: Vec<u8> = (0u8..32).collect();
    cbc_decrypt(&m, &k, &[0xA5; 16], &mut buf, &[(0, 16), (16, 16)]).unwrap();
    assert_eq!(buf[..16], hex("9e120f494d05dedecb0bb9f216b3c49b")[..]);
    assert_eq!(buf[16..], hex("9445d73f9ce66c411e0b16e905f964d0")[..]);
}

#[test]
fn an_unknown_key_or_a_bad_range_is_refused() {
    let m = material();
    assert_eq!(m.schedule(8, 0x10).err(), Some(KEY_UNKNOWN));
    // Algorithm outside 16..=21 looks up flag 0: not in the store.
    assert_eq!(m.schedule(7, 1).err(), Some(KEY_UNKNOWN));
    let k = m.schedule(7, 0x10).unwrap();
    let mut buf = vec![0u8; 20];
    assert_eq!(cbc_decrypt(&m, &k, &[0; 16], &mut buf, &[(0, 20)]), Err(super::cipher::RANGE));
    assert_eq!(cbc_decrypt(&m, &k, &[0; 16], &mut buf, &[(16, 16)]), Err(super::cipher::RANGE));
}

#[test]
fn range_entries_decode_per_format() {
    // Format 3: 64 KiB pieces, words are 0x10000 - size.
    let e = (3u64 << 60) | ((0x10000 - 0x1234u64) << 16) | (0x10000 - 0x8000);
    assert_eq!(toc::piece(e, 3).unwrap(), Piece { source: 0x1234, pad: 0xC, destination: 0x8000, codec: 3 });
    // Format 2: source + pad at bits 28.., pad at 58, destination low 24 bits × 16.
    let e = (3u64 << 62) | (5u64 << 58) | ((0x2000u64) << 28 >> 4 << 4) | 0x300;
    let p = toc::piece(e, 2).unwrap();
    assert_eq!((p.pad, p.source, p.destination, p.codec), (5, 0x2000 - 5, 0x3000, CODEC_ZLIB));
    // Format 4: destination low 28 bits, codec byte 7.
    let e = (3u64 << 56) | (2u64 << 52) | ((0x40u64) << 24) | 0x123;
    let p = toc::piece(e, 4).unwrap();
    assert_eq!((p.pad, p.source, p.destination, p.codec), (2, 0x40 - 2, 0x123, 3));
    assert_eq!(toc::piece(0, 5), Err(toc::RANGE_FORMAT));
}

fn pc(source: u32, pad: u32, destination: u32) -> Piece {
    Piece { source, pad, destination, codec: CODEC_ZLIB }
}

#[test]
fn resource_pieces_skip_the_header_slot_and_split_by_class() {
    let r = Resource { objects: 0x3000, gpu: 0x1000, stored: 16 + 0x100 + 0x200 + 0x80, offset: 0, file_type: 3 };
    let mut got = Vec::new();
    walk::place(&[pc(0xFC, 4, 0x1000), pc(0x200, 0, 0x2000), pc(0x80, 0, 0x1000)], 0x1000, r.stored, Some(&r), &mut |l| got.push(l)).unwrap();
    assert_eq!(got.iter().map(|l| (l.offset, l.class)).collect::<Vec<_>>(), vec![(0x1010, Class::Objects), (0x1110, Class::Objects), (0x1310, Class::Gpu)]);
    assert!(got.iter().all(|l| l.resource == Some(r)), "every piece carries its entry");
    // A piece across the A/B boundary, and pieces short of the stored size.
    assert_eq!(walk::place(&[pc(0x100, 0, 0x4000)], 0, 0x110, Some(&r), &mut |_| {}), Err(STRADDLES));
    assert_eq!(walk::place(&[pc(0x100, 0, 0x1000)], 0, 0x120, Some(&r), &mut |_| {}), Err(STORED_SIZE));
    // A file entry: no header slot, class File.
    let mut got = Vec::new();
    walk::place(&[pc(0x10, 0, 0x40)], 0x500, 0x10, None, &mut |l| got.push(l)).unwrap();
    assert_eq!(got, vec![Located { offset: 0x500, piece: pc(0x10, 0, 0x40), class: Class::File, logical: 0, resource: None }]);
}

/// A plain (unencrypted) TOC: no directory, no records, `attrs` fixed
/// attributes of width-1 indexes, one row per entry each.
fn plain_toc(attrs: &[(u64, u16, Vec<Vec<u8>>)], entries: u32) -> Vec<u8> {
    let mut t = vec![0u8; 64];
    t[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    t[0x20..0x22].copy_from_slice(&(attrs.len() as u16).to_le_bytes());
    t[0x24..0x28].copy_from_slice(&entries.to_le_bytes());
    t[0x2C] = 1;
    t[0x2D] = 1;
    // records at 64 (no directory), 0 bytes; descriptors at 64.
    let mut offsets = Vec::new();
    let mut data_len = 0u32;
    for (_, stride, rows) in attrs {
        offsets.push(data_len);
        data_len += u32::from(*stride) * rows.len() as u32;
    }
    for (i, (hash, stride, rows)) in attrs.iter().enumerate() {
        t.extend_from_slice(&hash.to_le_bytes());
        t.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        t.extend_from_slice(&offsets[i].to_le_bytes());
        t.extend_from_slice(&stride.to_le_bytes());
        t.extend_from_slice(&[0; 6]);
    }
    for e in 0..entries as usize {
        for (_, _, rows) in attrs {
            t.push(if e < rows.len() { e as u8 } else { 0xFF });
        }
    }
    while t.len() % 8 != 0 {
        t.push(0);
    }
    for (_, _, rows) in attrs {
        for r in rows {
            t.extend_from_slice(r);
        }
    }
    let len = t.len() as u32;
    t[4..8].copy_from_slice(&len.to_le_bytes());
    t[8..12].copy_from_slice(&len.to_le_bytes());
    t
}

#[test]
fn rows_resolve_through_the_index_and_missing_rows_are_none() {
    let file = |off: u64, stored: u64, logical: u64| {
        let mut r = Vec::new();
        r.extend_from_slice(&(off / 16).to_le_bytes());
        r.extend_from_slice(&(stored / 16).to_le_bytes());
        r.extend_from_slice(&logical.to_le_bytes());
        r
    };
    let t = plain_toc(&[(ATTR_FILE, 24, vec![file(0x100, 0x40, 0x40), file(0x200, 0x30, 0x90)])], 3);
    assert_eq!(Header::parse(&t).unwrap().entries, 3);
    let toc = Toc::open(t, &material()).unwrap();
    let row = toc.row(ATTR_FILE, 1).unwrap().unwrap();
    let f = toc::FileEntry::of(&toc, row).unwrap();
    assert_eq!((f.offset, f.stored, f.logical), (0x200, 0x30, 0x90));
    assert_eq!(toc.row(ATTR_FILE, 2).unwrap(), None);
    assert_eq!(toc.row(ATTR_RESOURCE, 0).unwrap(), None);
    assert_eq!(toc::ranges(&toc, 0).unwrap(), None);
}

#[test]
fn the_walk_places_every_piece_of_a_resource() {
    // One resource at 0x1000: A = 0x1000, B = 0x1000, two format-3 pieces.
    let mut res = Vec::new();
    res.extend_from_slice(&0x1000u32.to_le_bytes());
    res.extend_from_slice(&0x1000u32.to_le_bytes());
    res.extend_from_slice(&(((16 + 0x40 + 0x40) / 16) as u32).to_le_bytes());
    res.extend_from_slice(&(0x1000u32 / 16).to_le_bytes());
    // File type 0x49 (byte 16), flag 0 (byte 17).
    res.extend_from_slice(&[0x49, 0, 0, 0]);
    let e3 = |src: u64, dst: u64| (3u64 << 60) | ((0x10000 - src) << 16) | (0x10000 - dst);
    // Range row: rel 8 (entries right after the 8-byte row), count 2, format 3.
    let mut rng = Vec::new();
    rng.extend_from_slice(&8u32.to_le_bytes());
    rng.extend_from_slice(&2u16.to_le_bytes());
    rng.extend_from_slice(&[8, 3]);
    rng.extend_from_slice(&e3(0x40, 0x1000).to_le_bytes());
    rng.extend_from_slice(&e3(0x40, 0x1000).to_le_bytes());
    let mut t = plain_toc(&[(ATTR_RESOURCE, 20, vec![res]), (ATTR_RANGES, 24, vec![rng])], 1);
    t.resize(0x2000, 0);
    let len = t.len();
    let mut read = |at: u64, buf: &mut [u8]| -> Result<(), Error> {
        let at = at as usize;
        buf.copy_from_slice(t.get(at..at + buf.len()).ok_or(walk::READ)?);
        Ok(())
    };
    // The TOC is the header's size, not the file's.
    assert!(len > 64);
    let mut census = Census::default();
    let mut got = Vec::new();
    walk::walk(&mut read, &material(), len as u64, 0, 0, &mut census, &mut |l| got.push((l.offset, l.class, l.resource.map(|r| r.file_type)))).unwrap();
    // A header whose TOC would end past the file asks for no memory: refused by name.
    let toc = u64::from(u32::from_le_bytes([t[4], t[5], t[6], t[7]]));
    assert_eq!(walk::walk(&mut read, &material(), toc - 1, 0, 0, &mut Census::default(), &mut |_| {}), Err(walk::TOC_PAST_FILE));
    assert_eq!(got, vec![(0x1010, Class::Objects, Some(0x49)), (0x1050, Class::Gpu, Some(0x49))]);
    assert_eq!((census.archives, census.resources, census.pieces), (1, 1, 2));
}

#[test]
fn headers_of_other_shapes_are_refused_by_name() {
    let mut t = plain_toc(&[], 0);
    t[0x2D] = 0;
    assert_eq!(Header::parse(&t), Err(toc::LAYOUT_ARM));
    t[0x2D] = 1;
    t[0x2C] = 3;
    assert_eq!(Header::parse(&t), Err(toc::INDEX_WIDTH));
    t[0] = 0;
    assert_eq!(Header::parse(&t), Err(toc::NOT_RPF9));
    let mut t = plain_toc(&[], 0);
    t[0x2E] = 2; // stage 1 on, CBC-range arm off
    assert!(matches!(Toc::open(t, &material()), Err(toc::CIPHER_ARM)));
}
