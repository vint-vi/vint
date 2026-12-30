use super::*;

const HEAD: &[u8] = b"HEAD";

fn file(payloads: &[&[u8]]) -> Vec<u8> {
    let mut out = HEAD.to_vec();
    payloads.iter().for_each(|p| out.extend_from_slice(&frame(p)));
    out
}

fn found(bytes: &[u8]) -> (Vec<&[u8]>, Scan) {
    let mut all = Vec::new();
    let scan = scan(bytes, HEAD.len(), |at, payload| {
        assert_eq!(&bytes[at..at + payload.len()], payload);
        all.push(payload);
    });
    (all, scan)
}

fn on_disk(path: &Path) -> Vec<Vec<u8>> {
    let bytes = std::fs::read(path).unwrap();
    found(&bytes).0.into_iter().map(<[u8]>::to_vec).collect()
}

#[test]
fn a_damaged_record_costs_itself_alone() {
    let whole = file(&[b"first", b"second", b"third"]);
    assert_eq!(found(&whole), (vec![&b"first"[..], b"second", b"third"], Scan { end: whole.len(), damaged: 0 }));
    let second = HEAD.len() + FRAME + 5;
    // Its payload, its checksum, its length (longer, shorter, past the file).
    for (at, to) in [(second + FRAME, 0xEE), (second + 4, 0xEE), (second, 200), (second, 0), (second + 3, 0xFF)] {
        let mut bytes = whole.clone();
        bytes[at] = to;
        let (all, scan) = found(&bytes);
        assert_eq!(all, [&b"first"[..], b"third"], "byte {at}");
        assert_eq!(scan, Scan { end: whole.len(), damaged: FRAME + 6 });
    }
}

#[test]
fn a_zeroed_stretch_is_stepped_over() {
    let long = vec![7u8; 9000];
    let mut bytes = file(&[b"first", &long, b"third"]);
    bytes[HEAD.len() + FRAME + 5..][..8192].fill(0);
    let (all, _) = found(&bytes);
    assert_eq!(all, [&b"first"[..], b"third"]);
}

#[test]
fn a_torn_tail_goes_only_once_the_file_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("list");
    let mut torn = file(&[b"first", b"second"]);
    torn.truncate(torn.len() - 3);
    std::fs::write(&path, &torn).unwrap();
    let end = found(&torn).1.end as u64;
    assert_eq!(open(&path, HEAD, Some(end)).unwrap().append(&frame(b"new")).unwrap(), end);
    assert_eq!(std::fs::read(&path).unwrap(), file(&[b"first", b"new"]));
    assert_eq!(std::fs::read(beside(&path, ".before-cut")).unwrap(), torn);

    // It cannot be kept (a folder has its name): nothing is cut, and the new
    // record is read all the same.
    std::fs::remove_file(beside(&path, ".before-cut")).unwrap();
    std::fs::create_dir_all(beside(&path, ".before-cut")).unwrap();
    std::fs::write(&path, &torn).unwrap();
    open(&path, HEAD, Some(end)).unwrap().append(&frame(b"new")).unwrap();
    assert!(std::fs::read(&path).unwrap().starts_with(&torn));
    assert_eq!(on_disk(&path), [&b"first"[..], b"new"]);
}

#[test]
fn a_refused_header_is_put_aside_over_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("list");
    for (n, kept) in [".old", ".old2", ".old3"].into_iter().enumerate() {
        let bytes = [b"newer", &[n as u8][..]].concat();
        std::fs::write(&path, &bytes).unwrap();
        open(&path, HEAD, None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), HEAD);
        assert_eq!(std::fs::read(beside(&path, kept)).unwrap(), bytes);
    }
    assert_eq!(std::fs::read(beside(&path, ".old")).unwrap(), b"newer\0", "the first one is still there");
}

/// A disk with room for `room` more bytes, which can refuse the cut too.
struct Disk {
    bytes: Vec<u8>,
    room: usize,
    cuts: bool,
}

impl Write for Disk {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.room == 0 {
            return Err(ErrorKind::StorageFull.into());
        }
        let n = buf.len().min(self.room);
        self.room -= n;
        self.bytes.extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Tail for Disk {
    fn cut(&mut self, len: u64) -> io::Result<()> {
        if !self.cuts {
            return Err(ErrorKind::Other.into());
        }
        self.bytes.truncate(len as usize);
        Ok(())
    }
}

#[test]
fn a_write_the_disk_cut_short_leaves_no_half_record() {
    let start = file(&[b"first"]);
    let end = start.len() as u64;
    let mut log = Log::new(Disk { bytes: start.clone(), room: 7, cuts: true }, end);
    assert_eq!(log.append(&frame(b"second")).unwrap_err().kind(), ErrorKind::StorageFull);
    assert_eq!(log.file.bytes, start);
    log.file.room = 100;
    assert_eq!(log.append(&frame(b"third")).unwrap(), end);
    assert_eq!(log.file.bytes, file(&[b"first", b"third"]));

    // The half record cannot be taken back: nothing goes behind it.
    let mut log = Log::new(Disk { bytes: start.clone(), room: 7, cuts: false }, end);
    log.append(&frame(b"second")).unwrap_err();
    log.file.room = 100;
    log.append(&frame(b"third")).unwrap_err();
    assert_eq!(log.file.bytes.len(), start.len() + 7);
}
