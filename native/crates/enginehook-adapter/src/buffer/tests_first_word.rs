//! The first word of a buffer in a GPU chunk, on the software adapter: copied
//! at the construct, answered from its cell, the cell given back.

use enginehook_core::resources::QueueUse;

use super::cpu_copy;
use super::decode::Entry;
use super::native::release;
use super::record::off;
use super::tests_cpu_copy::{chunk_of, pattern};
use super::tests_native::{Fixture, do_create, drop_engine_reference, field, record, release_record, request};
use crate::streamed_chunks;

const SIZE: usize = 0x4_0000;

#[test]
fn the_first_word_is_there_without_the_buffers_copy() {
    let _alone = streamed_chunks::tests::book_alone();
    let f = Fixture::new();
    let words = f.owner.first_words();
    let bytes = pattern(SIZE);
    let (chunk, key) = chunk_of(&f.owner, &bytes);
    // Two buffers of the chunk (the software adapter places views at
    // multiples of 64 KiB), one after the other in the same cell, then a third
    // beside the second.
    let make = |at: usize| {
        let mut rec = record(16, 0x40, 9, 0, 0);
        do_create(&f.owner, &mut rec, Some(&request(&[], (chunk + at) as u64)), Entry::ResourceContent).expect("a view");
        // SAFETY: a whole record in plain memory.
        unsafe { words.take(&f.owner, rec.as_mut_ptr().cast()) }.unwrap();
        let content = field(&rec, off::BACKING) as usize;
        assert_eq!(words.content(content), chunk + at, "the record's own pointer is kept");
        let expected = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        // SAFETY: the content pointer of a live record.
        assert_eq!(unsafe { words.read(&f.owner, content) }, Ok(Some(expected)));
        (rec, content)
    };
    let gone = |rec: &[u64]| {
        let words = release_record(field(rec, off::RESOURCE), 0);
        // SAFETY: a four-word release record.
        unsafe { release(&f.owner, words.as_ptr()) }.unwrap();
        drop_engine_reference(rec);
    };
    let (first, cell) = make(0x1_0000);
    // The whole buffer can still be read.
    // SAFETY: a whole record; the copy lives until the release.
    let whole = unsafe { std::slice::from_raw_parts(cpu_copy::address(&f.owner, first.as_ptr().cast()).unwrap() as *const u8, 0x400) };
    assert!(whole == &bytes[0x1_0000..0x1_0400]);
    gone(&first);
    let (second, again) = make(0x2_0000);
    assert_eq!(again, cell, "a released buffer's cell is taken again");
    let (third, other) = make(0x3_0000);
    assert_ne!(other, cell);
    gone(&second);
    gone(&third);
    f.owner.book().release(key, QueueUse::NONE).unwrap();
    streamed_chunks::tests::forget_gpu_chunk(chunk, SIZE);
}

#[test]
fn content_in_ram_is_read_where_it_is_and_a_bare_token_has_no_word() {
    let _alone = streamed_chunks::tests::book_alone();
    let f = Fixture::new();
    let words = f.owner.first_words();
    let block = [0x2000_1234u32; 16];
    let mut rec = record(16, 4, 9, 0, 0);
    do_create(&f.owner, &mut rec, Some(&request(&[], block.as_ptr() as u64)), Entry::ResourceContent).expect("an upload");
    // SAFETY: a whole record in plain memory.
    unsafe { words.take(&f.owner, rec.as_mut_ptr().cast()) }.unwrap();
    assert_eq!(field(&rec, off::BACKING), block.as_ptr() as u64, "nothing to copy");
    // SAFETY: sixteen words.
    assert_eq!(unsafe { words.read(&f.owner, block.as_ptr() as usize) }, Ok(Some(0x2000_1234)));
    let token = streamed_chunks::alloc_gpu(0x1000).unwrap();
    // SAFETY: a token is not read.
    assert_eq!(unsafe { words.read(&f.owner, token) }, Ok(None));
    streamed_chunks::tests::forget_gpu_chunk(token, 0x1000);
    let words = release_record(field(&rec, off::RESOURCE), 0);
    // SAFETY: a four-word release record.
    unsafe { release(&f.owner, words.as_ptr()) }.unwrap();
    drop_engine_reference(&rec);
}
