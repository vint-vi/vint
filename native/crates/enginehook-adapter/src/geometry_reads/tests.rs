//! The stubs against what the replaced instructions did, and the site rows.

use std::cell::Cell;

use enginehook_core::resources::QueueUse;
use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, ROWS, decode, shape};
use super::*;
use crate::buffer::decode::Entry;
use crate::buffer::tests_cpu_copy::{chunk_of, pattern};
use crate::buffer::tests_native::{Fixture, do_create, drop_engine_reference, field, record, release_record, request};
use crate::streamed_chunks;

thread_local! {
    static OWNER: Cell<Option<&'static DeviceOwner>> = const { Cell::new(None) };
}

/// The owner of this thread's test, in place of the process's one.
pub(super) fn owner() -> Option<&'static DeviceOwner> {
    OWNER.get()
}

/// The registers a stub may touch, in [`Frame`]'s order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
struct Registers {
    rax: u64,
    rcx: u64,
    rdx: u64,
    rbx: u64,
    rsi: u64,
    r8: u64,
    r9: u64,
    r10: u64,
    r11: u64,
    r14: u64,
    xmm: [[u64; 2]; 6],
}

const SLOT: u64 = 0x5107_0030;

/// Calls `stub` with `r`, the title's stack slot at `+0x30` being [`SLOT`].
fn through(stub: extern "system" fn(), r: Registers) -> Registers {
    let mut r = r;
    // SAFETY: a stub of this module: the stack aligned to 16 at its call,
    // seven slots above it; it touches only the registers saved here.
    unsafe {
        core::arch::asm!(
            "push rbx",
            "push rsi",
            "push r14",
            "push rbp",
            "mov rbp, rsp",
            "and rsp, -16",
            "sub rsp, 0x60",
            "mov [rsp+0x30], rax",
            "mov [rsp+0x40], rdi",
            "mov [rsp+0x48], r12",
            "movdqu xmm0, [rdi+0x50]",
            "movdqu xmm1, [rdi+0x60]",
            "movdqu xmm2, [rdi+0x70]",
            "movdqu xmm3, [rdi+0x80]",
            "movdqu xmm4, [rdi+0x90]",
            "movdqu xmm5, [rdi+0xA0]",
            "mov rax, [rdi]",
            "mov rcx, [rdi+0x08]",
            "mov rdx, [rdi+0x10]",
            "mov rbx, [rdi+0x18]",
            "mov rsi, [rdi+0x20]",
            "mov r8, [rdi+0x28]",
            "mov r9, [rdi+0x30]",
            "mov r10, [rdi+0x38]",
            "mov r11, [rdi+0x40]",
            "mov r14, [rdi+0x48]",
            "call qword ptr [rsp+0x48]",
            "mov rdi, [rsp+0x40]",
            "mov [rdi], rax",
            "mov [rdi+0x08], rcx",
            "mov [rdi+0x10], rdx",
            "mov [rdi+0x18], rbx",
            "mov [rdi+0x20], rsi",
            "mov [rdi+0x28], r8",
            "mov [rdi+0x30], r9",
            "mov [rdi+0x38], r10",
            "mov [rdi+0x40], r11",
            "mov [rdi+0x48], r14",
            "movdqu [rdi+0x50], xmm0",
            "movdqu [rdi+0x60], xmm1",
            "movdqu [rdi+0x70], xmm2",
            "movdqu [rdi+0x80], xmm3",
            "movdqu [rdi+0x90], xmm4",
            "movdqu [rdi+0xA0], xmm5",
            "mov rsp, rbp",
            "pop rbp",
            "pop r14",
            "pop rsi",
            "pop rbx",
            inout("rdi") &raw mut r => _,
            in("r12") stub as usize,
            inout("rax") SLOT => _,
            out("rcx") _, out("rdx") _, out("r8") _, out("r9") _, out("r10") _, out("r11") _,
            out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _,
        );
    }
    r
}

fn registers() -> Registers {
    let x = 0xA1A2_A3A4_0000_0000;
    Registers {
        rax: x | 1,
        rcx: x | 2,
        rdx: x | 3,
        rbx: x | 4,
        rsi: x | 5,
        r8: x | 6,
        r9: x | 7,
        r10: x | 8,
        r11: x | 9,
        r14: x | 10,
        xmm: std::array::from_fn(|i| [x | i as u64, !(x | i as u64)]),
    }
}

/// Every stub on the buffer `rec`, whose content is read at `content` and
/// starts with `word`: the replaced instructions' registers, and no other.
fn every_stub(rec: &[u64], content: u64, word: u32) {
    let r = registers();
    let at = rec.as_ptr() as u64;
    let page = u64::from(word >> 17 & 0x1FFF);
    assert_eq!(through(vertices_entry, Registers { rdx: at, ..r }), Registers { rdx: at, rax: content, rcx: r.rsi, ..r });
    assert_eq!(through(indices_entry, Registers { rcx: at, ..r }), Registers { rcx: at, rbx: content, rax: 1, ..r });
    assert_eq!(through(meshlets_entry, Registers { rdx: at, ..r }), Registers { rdx: SLOT, r8: content, ..r });
    let over = Registers { rax: at, ..r };
    let counted = Registers { rcx: r.rcx & !0xFFFF_FFFF | 0x3000_0021, ..over };
    assert_eq!(through(meshlets_shl_entry, counted), Registers { rax: content, rcx: 0x210, ..r });
    // SAFETY: the test's content, longer than this.
    let third = unsafe { (content as *const u16).add(3).read_unaligned() };
    assert_eq!(through(index_entry, Registers { rcx: 3, ..over }), Registers { rax: content, rcx: third.into(), ..r });
    let word_of = |stub| through(stub, over);
    assert_eq!(word_of(first_word_entry), Registers { rax: word.into(), ..r });
    assert_eq!(word_of(first_flags_entry), Registers { rax: (word >> 24).into(), ..r });
    let paged = word_of(first_page_rbx_entry);
    assert_eq!(paged, Registers { rax: paged.rax, rbx: page, ..r });
    let paged = word_of(first_page_r14_entry);
    assert_eq!(paged, Registers { rax: paged.rax, r14: page, ..r });
}

#[test]
fn the_stubs_answer_in_ram_and_in_video_memory() {
    let _alone = streamed_chunks::tests::book_alone();
    let f = Fixture::new();
    // SAFETY: cleared below, before the fixture goes; only this thread asks.
    OWNER.set(Some(unsafe { &*(&raw const f.owner) }));

    // In RAM the content is read where it is.
    let block = [0x2ABC_1234u32; 16];
    let mut near = record(16, 4, 9, 0, 0);
    do_create(&f.owner, &mut near, Some(&request(&[], block.as_ptr() as u64)), Entry::ResourceContent).expect("an upload");
    every_stub(&near, block.as_ptr() as u64, block[0]);

    // In a chunk: the first word from its cell, the rest from the copy.
    const SIZE: usize = 0x2_0000;
    let bytes = pattern(SIZE);
    let (chunk, key) = chunk_of(&f.owner, &bytes);
    let mut far = record(16, 0x40, 9, 0, 0);
    do_create(&f.owner, &mut far, Some(&request(&[], chunk as u64 + 0x1_0000)), Entry::ResourceContent).expect("a view");
    // SAFETY: a whole record in plain memory.
    unsafe { f.owner.first_words().take(&f.owner, far.as_mut_ptr().cast()) }.unwrap();
    // SAFETY: as above.
    let copy = unsafe { cpu_copy::address(&f.owner, far.as_ptr().cast()) }.unwrap();
    // SAFETY: the copy lives until the buffer's release below.
    assert!(unsafe { std::slice::from_raw_parts(copy as *const u8, 0x400) } == &bytes[0x1_0000..0x1_0400]);
    every_stub(&far, copy as u64, u32::from_le_bytes(bytes[0x1_0000..0x1_0004].try_into().unwrap()));

    OWNER.set(None);
    for rec in [&near, &far] {
        let words = release_record(field(rec, off::RESOURCE), 0);
        // SAFETY: a four-word release record.
        unsafe { crate::buffer::native::release(&f.owner, words.as_ptr()) }.unwrap();
        drop_engine_reference(rec);
    }
    f.owner.book().release(key, QueueUse::NONE).unwrap();
    streamed_chunks::tests::forget_gpu_chunk(chunk, SIZE);
}

#[test]
fn the_rows_decode_and_every_reader_has_one() {
    let table = SiteTable::parse(ROWS).unwrap();
    let rows: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    shape(&rows).unwrap();
    assert_eq!(rows[0].form, Form::Construct);
    for left_out in 0..rows.len() {
        let mut some = rows.clone();
        some.remove(left_out);
        assert!(shape(&some).is_err(), "{:#x} without its row", rows[left_out].rva);
    }
    // Another shape's name, or another target, is no row of this seam.
    let mut wrong = table.sites[1].clone();
    wrong.fields.insert("form".into(), table.sites.last().unwrap().fields["form"].clone());
    assert!(decode(&wrong).is_err());
    let mut call = table.sites[0].clone();
    call.fields.insert("target_rva".into(), table.sites[1].fields["form"].clone());
    assert!(decode(&call).is_err());
}
