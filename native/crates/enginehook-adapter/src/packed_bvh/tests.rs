use super::install::{Form, ROWS, decode, shape};
use super::table::Resource;
use super::*;
use enginehook_formats::packed_bvh::Record;
use enginehook_seam::sitetable::SiteTable;

fn record(offset: u32, header: u32, size: u32, word: u32) -> Record {
    Record { offset, header, size, word }
}

/// Archive 7: a resource of two structures at 0x1000, one of one at 0x9000.
fn entry() -> Vec<u8> {
    let first = Resource { start: 0x1000, len: 0x500, records: vec![record(0, 0x100, 0x1234, REHYDRATE), record(0x2000, 0x140, 0x100, FLAG_18)] };
    let second = Resource { start: 0x9000, len: 0x40, records: vec![record(0, 0x38, 0x200, REHYDRATE | FLAG_19)] };
    // Any order, and the same bytes named by two entries of the archive.
    table::encode(&mut vec![second.clone(), first, second]).unwrap()
}

fn table() -> Table {
    let mut t = Table::default();
    t.add(3, &table::encode(&mut Vec::new()).unwrap()).unwrap();
    t.add(7, &entry()).unwrap();
    t
}

#[test]
fn a_resource_is_found_by_any_byte_of_its_gpu_part() {
    let t = table();
    assert_eq!(t.len(), (2, 3));
    assert_eq!(t.find(7, 0x1000), Some((0, true)));
    assert_eq!(t.find(7, 0x14FF), Some((0, false)));
    assert_eq!(t.find(7, 0x9000), Some((1, true)));
    for miss in [0, 0xFFF, 0x1500, 0x9040, u64::MAX] {
        assert_eq!(t.find(7, miss), None, "{miss:#x}");
    }
    assert_eq!((t.find(3, 0x1000), t.find(8, 0x1000)), (None, None));
    assert_eq!(t.record(0, 0x2000), Some(record(0x2000, 0x140, 0x100, FLAG_18)));
    assert_eq!(t.record(1, 0).unwrap().size, 0x200);
    assert_eq!((t.record(1, 0x2000), t.record(2, 0)), (None, None), "another resource's structure is not this one's");
}

#[test]
fn a_damaged_entry_is_refused_and_adds_nothing() {
    let whole = entry();
    let mut t = Table::default();
    let mut longer = whole.clone();
    longer.push(0);
    // The first row's length reaches over the second's start.
    let mut overlap = whole.clone();
    overlap[16..20].copy_from_slice(&0x9000u32.to_le_bytes());
    // More records in a row than the entry has.
    let mut count = whole.clone();
    count[20..24].copy_from_slice(&9u32.to_le_bytes());
    for bad in [&whole[..4], &whole[..whole.len() - 1], &longer[..], &overlap[..], &count[..]] {
        assert_eq!(t.add(7, bad), Err(table::TABLE));
        assert_eq!(t.len(), (0, 0));
    }
    t.add(7, &whole).unwrap();
    assert_eq!(t.add(7, &whole), Err(table::TABLE), "an archive twice");
}

#[test]
fn a_chunk_is_bound_by_its_first_piece_and_free_after_its_give_back() {
    let t = table();
    let base = gpu::token(gpu::SLOTS as u32 - 1);
    assert_eq!(from_table(&t, base), Err(CHUNK_UNBOUND));
    // Pieces come in any order; each names the same resource.
    piece_of(&t, 7, 0x1200, base, 0x1000).unwrap();
    piece_of(&t, 7, 0x1000, base, 0).unwrap();
    assert_eq!(from_table(&t, base), Ok(Packed { header: 0x100, size: 0x1234, word: REHYDRATE }));
    assert_eq!(from_table(&t, base + 0x2000).unwrap().word, FLAG_18);
    assert_eq!(from_table(&t, base + 0x10), Err(STRUCTURE_UNKNOWN));
    assert_eq!(piece_of(&t, 7, 0x9000, base, 0), Err(PIECE_PLACE), "two resources in one chunk");
    assert_eq!(from_table(&t, base).map(|p| p.size), Ok(0x1234), "the refused one did not take the chunk");
    assert_eq!(piece_of(&t, 7, 0x9000, base, 0x40), Err(PIECE_PLACE), "a first piece not at the chunk's start");
    assert_eq!(piece_of(&t, 7, 0x5000, base, 0), Err(RESOURCE_UNKNOWN));
    unbind(base);
    assert_eq!(from_table(&t, base), Err(CHUNK_UNBOUND));
}

/// A structure in memory: `end` at `+0x20`, `size` at `+0x28`, `word` at its header.
#[repr(align(16))]
struct InMemory([u8; 0x200]);

impl InMemory {
    fn new(end: u64, size: u64, header: usize, word: u32) -> Self {
        let mut b = [0xA5; 0x200];
        b[0x20..0x28].copy_from_slice(&end.to_le_bytes());
        b[0x28..0x30].copy_from_slice(&size.to_le_bytes());
        b[header..header + 4].copy_from_slice(&word.to_le_bytes());
        Self(b)
    }

    fn address(&self) -> usize {
        self.0.as_ptr() as usize
    }
}

#[test]
fn a_small_structure_is_read_in_memory_as_the_title_read_it() {
    for (word, clear_19, bit_18, asks) in [(REHYDRATE, 1, 0, 1), (REHYDRATE | FLAG_18, 1, 1, 1), (FLAG_19 | REHYDRATE, 0, 0, 0), (FLAG_18, 1, 1, 0), (0, 1, 0, 0)] {
        let s = InMemory::new(0x1100, 0x1000, 0x100, word);
        let (mut out, mut size) = (0xFFu8, 7u64);
        // SAFETY: a structure in memory and words of this test.
        unsafe {
            assert_eq!((usable(s.address(), &mut out), out), (clear_19, bit_18), "{word:#x}");
            assert_eq!(asks_rehydrate(s.address()), asks, "{word:#x}");
            let at = header(&mut size, s.address());
            if clear_19 == 1 {
                assert_eq!((at, size), (s.address() + 0x100, 0x1000));
            } else {
                assert_eq!((at, size), (0, 7), "none, and the size is left as it was");
            }
        }
    }
    let mut size = 7;
    // SAFETY: a null structure is the title's "none".
    assert_eq!((unsafe { header(&mut size, 0) }, size), (0, 7));
    // The end below the size: the header is at 0x38. The size is rounded up to 256.
    let s = InMemory::new(0x10, 0x101, 0x38, 0);
    // SAFETY: as above.
    assert_eq!((unsafe { header(&mut size, s.address()) }, size), (s.address() + 0x38, 0x200));
}

/// What the four instructions left, beside registers they did not touch.
fn through_the_stub(structure: usize) -> (u64, bool, [u64; 7]) {
    let (mut rdi, mut zero) = (u64::MAX, 0u8);
    let mut kept = [0u64; 7];
    // SAFETY: the stub's contract: `rbx` is the structure, the stack aligned
    // to 16 at the call; it writes `rdi` and the flags.
    unsafe {
        core::arch::asm!(
            "push rbx",
            "push rbp",
            "mov rbp, rsp",
            "and rsp, -16",
            "mov rbx, rsi",
            "mov rax, 11", "mov rcx, 12", "mov rdx, 13", "mov r8, 14", "mov r9, 15", "mov r10, 0x38", "mov r11, 16",
            "call r12",
            "setz r13b",
            "mov [r14], rax", "mov [r14+8], rcx", "mov [r14+16], rdx", "mov [r14+24], r8",
            "mov [r14+32], r9", "mov [r14+40], r10", "mov [r14+48], r11",
            "mov rsp, rbp",
            "pop rbp",
            "pop rbx",
            in("rsi") structure,
            in("r12") rehydrate_entry as *const (),
            in("r14") kept.as_mut_ptr(),
            inout("rdi") rdi,
            out("r13b") zero,
            out("rax") _, out("rcx") _, out("rdx") _, out("r8") _, out("r9") _, out("r10") _, out("r11") _,
            out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _,
        );
    }
    (rdi, zero != 0, kept)
}

#[test]
fn the_rehydrate_stub_leaves_the_header_the_flag_and_every_other_register() {
    let kept = [11, 12, 13, 14, 15, 0x38, 16];
    let asks = InMemory::new(0x1100, 0x1000, 0x100, REHYDRATE);
    assert_eq!(through_the_stub(asks.address()), (0x100, false, kept));
    let not = InMemory::new(0x10, 0x100, 0x38, !REHYDRATE);
    assert_eq!(through_the_stub(not.address()), (0x38, true, kept));
}

#[test]
fn the_rows_decode_and_name_every_reader() {
    let table = SiteTable::parse(ROWS).unwrap();
    let rows: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    shape(&rows).unwrap();
    assert_eq!(rows.iter().map(|r| r.rva).collect::<Vec<_>>(), [0x37CE0, 0x29301D, 0x29326B, 0x2932F9, 0x249_0AE1, 0xEA_6D21]);
    assert!(shape(&rows[1..]).is_err(), "a reader without its row");
    // Another target or other bytes are no row of this seam.
    let mut wrong = table.sites[0].clone();
    wrong.fields.insert("target_rva".into(), table.sites[1].fields["target_rva"].clone());
    assert!(decode(&wrong).is_err());
    let mut form = table.sites[4].clone();
    form.fields.insert("form".into(), table.sites[0].fields["form"].clone());
    assert!(decode(&form).is_err());
    assert_eq!(decode(&table.sites[4]).unwrap().form, Form::Rehydrate);
}
