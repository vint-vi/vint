use super::*;

/// A resource of `sizes` structures: its objects part, and a GPU part whose
/// structures hold `(end, len, word)`.
fn resource(sizes: &[u64], heads: &[(u64, u64, u32)]) -> (Vec<u8>, Vec<u8>) {
    let mut a = vec![0u8; 0x40];
    a[COUNT_AT..COUNT_AT + 2].copy_from_slice(&(sizes.len() as u16).to_le_bytes());
    a[SIZES_AT..SIZES_AT + 8].copy_from_slice(&(OBJECTS_BASE + 0x40).to_le_bytes());
    a[GPU_AT..GPU_AT + 8].copy_from_slice(&GPU_BASE.to_le_bytes());
    let mut b = Vec::new();
    let mut heads = heads.iter();
    for &word in sizes {
        a.extend_from_slice(&word.to_le_bytes());
        let size = (word & SIZE_MASK) as usize;
        if size == 0 {
            continue;
        }
        let at = b.len();
        b.resize(at + size, 0xEE);
        let &(end, len, first) = heads.next().unwrap();
        b[at + 0x20..at + 0x28].copy_from_slice(&end.to_le_bytes());
        b[at + 0x28..at + 0x30].copy_from_slice(&len.to_le_bytes());
        let header = if end >= len { (end - len) as usize } else { 0x38 };
        if let Some(place) = header.checked_add(4).and_then(|end| b[at..].get_mut(header..end)) {
            place.copy_from_slice(&first.to_le_bytes());
        }
    }
    (a, b)
}

fn read(a: &[u8], b: &[u8]) -> Result<Vec<Record>, Error> {
    records(a, b.len() as u32, |at, out| {
        let at = at as usize;
        out.copy_from_slice(b.get(at..at + out.len()).ok_or(HEADER)?);
        Ok(())
    })
}

#[test]
fn every_structure_gets_what_the_readers_ask_of_it() {
    // The bits above the size are other fields; the second header is at the default place.
    let (a, b) = resource(&[0x100 | 3 << 38, 0, 0x200 | 0x55 << 40], &[(0xC0, 0x40, 0x0100_0007), (0x10, 0x90, 0x000C_0000)]);
    let got = read(&a, &b).unwrap();
    assert_eq!(
        got,
        [Record { offset: 0, header: 0x80, size: 0x40, word: 0x0100_0007 }, Record { offset: 0x100, header: 0x38, size: 0x90, word: 0x000C_0000 }]
    );
    assert_eq!(got.iter().map(|r| Record::from_bytes(&r.to_bytes())).collect::<Vec<_>>(), got);
}

#[test]
fn sizes_that_are_not_the_gpu_part_are_refused() {
    let (a, b) = resource(&[0x100], &[(0xC0, 0x40, 1)]);
    assert_eq!(structures(&a, 0x80), Err(SIZES));
    assert_eq!(structures(&a, 0x1_0100), Err(SIZES), "a whole unit nobody names");
    assert_eq!(structures(&a, 0x1_0000), Ok(vec![(0, 0x100)]), "rounded up to 64 KiB");
    assert_eq!(structures(&a, b.len() as u32), Ok(vec![(0, 0x100)]));
}

#[test]
fn a_root_of_another_shape_is_refused() {
    let (a, b) = resource(&[0x100], &[(0xC0, 0x40, 1)]);
    assert_eq!(structures(&a[..0x20], b.len() as u32), Err(GPU_POINTER));
    assert_eq!(structures(&a[..0x44], b.len() as u32), Err(ROOT));
    let mut moved = a.clone();
    moved[GPU_AT] = 0x10;
    assert_eq!(structures(&moved, b.len() as u32), Err(GPU_POINTER));
    let mut low = a;
    low[SIZES_AT..SIZES_AT + 8].copy_from_slice(&0x40u64.to_le_bytes());
    assert_eq!(structures(&low, b.len() as u32), Err(ROOT));
}

#[test]
fn a_header_outside_its_structure_is_refused() {
    for head in [(0x140, 0x40, 1), (u64::MAX, 1, 1), (1, u64::MAX, 1)] {
        let (a, b) = resource(&[0x100], &[head]);
        assert_eq!(read(&a, &b), Err(HEADER), "{head:x?}");
    }
    let (a, b) = resource(&[0x38], &[(0, 1, 1)]);
    assert_eq!(read(&a, &b), Err(HEADER));
}
