//! What the reads put into a GPU chunk, and its name at the give-back.

use std::cell::Cell;

use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Content as Name, Key};

use super::fill::{Buffers, Piece, Source, name, piece};
use super::*;

fn key(index: u32) -> Key {
    Key { index, generation: 1 }
}

/// Makes one buffer; nothing is retained and none comes back.
pub(super) struct Made(pub u32);

impl Buffers for Made {
    fn retained(&self, _: Name, _: u64) -> Result<Option<Key>, Refusal> {
        Ok(None)
    }
    fn create(&self, _: u64) -> Result<Key, Refusal> {
        Ok(key(self.0))
    }
    fn release(&self, _: Key) -> Result<(), Refusal> {
        panic!("the chunk took the buffer")
    }
}

/// No buffer may be asked.
pub(super) struct NoBuffer;

impl Buffers for NoBuffer {
    fn retained(&self, _: Name, _: u64) -> Result<Option<Key>, Refusal> {
        panic!("no buffer is looked for")
    }
    fn create(&self, _: u64) -> Result<Key, Refusal> {
        panic!("no buffer is made")
    }
    fn release(&self, _: Key) -> Result<(), Refusal> {
        panic!("no buffer is given back")
    }
}

/// Holds one buffer of one content.
struct Kept(Name, u32);

impl Buffers for Kept {
    fn retained(&self, name: Name, _: u64) -> Result<Option<Key>, Refusal> {
        Ok((name == self.0).then(|| key(self.1)))
    }
    fn create(&self, _: u64) -> Result<Key, Refusal> {
        panic!("the retained buffer serves")
    }
    fn release(&self, _: Key) -> Result<(), Refusal> {
        panic!("the chunk took the buffer")
    }
}

fn give_back(base: usize, size: usize) -> Option<Return> {
    let (released, give) = with_book(|book| book_release(book, base, size, Class::Staging, Kind::Chunk)).unwrap();
    assert_eq!(released, Released::Block);
    give
}

const SIZE: usize = 0x1_8000;
const FIRST: Source = Source { archive: 7, offset: 0x1000 };
const SECOND: Source = Source { archive: 7, offset: 0x5000 };

#[test]
fn a_chunk_takes_its_buffer_at_its_first_piece() {
    let _alone = super::tests::book_alone();
    let base = alloc_gpu(SIZE).unwrap();
    assert_eq!(gpu_range(base, 4), Err(gpu::NO_CONTENT), "no create reads a chunk nothing was read into");
    assert_eq!(piece(base, 0x1_0000, FIRST, &Made(3)), Ok(Some(Piece::Load(key(3), 0))));
    assert_eq!(piece(base + 0x1_0000, 0x8000, SECOND, &NoBuffer), Ok(Some(Piece::Load(key(3), 0x1_0000))));
    assert_eq!(gpu_range(base + 0x40, 4), Ok(Some((key(3), 0x40))));
    assert_eq!(give_back(base, SIZE), Some(Return::Gpu(key(3), Some(name(FIRST, SIZE as u64)))), "whole: it has a name");
}

#[test]
fn a_chunk_read_in_part_has_no_name() {
    let _alone = super::tests::book_alone();
    let base = alloc_gpu(SIZE).unwrap();
    piece(base, 0x1_0000, FIRST, &Made(4)).unwrap();
    assert_eq!(give_back(base, SIZE), Some(Return::Gpu(key(4), None)));
    // Its first read was not of its first byte: what it starts with is not known.
    let base = alloc_gpu(SIZE).unwrap();
    piece(base + 0x1_0000, 0x8000, SECOND, &Made(5)).unwrap();
    piece(base, 0x1_0000, FIRST, &NoBuffer).unwrap();
    assert_eq!(give_back(base, SIZE), Some(Return::Gpu(key(5), None)));
    // As many bytes as it is large, but not one after the other.
    let base = alloc_gpu(SIZE).unwrap();
    piece(base, 0x8000, FIRST, &Made(6)).unwrap();
    piece(base + 0x1_0000, 0x8000, SECOND, &NoBuffer).unwrap();
    piece(base + 0x1_0000, 0x8000, SECOND, &NoBuffer).unwrap();
    assert_eq!(give_back(base, SIZE), Some(Return::Gpu(key(6), None)));
    let base = alloc_gpu(SIZE).unwrap();
    assert_eq!(give_back(base, SIZE), Some(Return::Unread), "nothing was made for it");
}

#[test]
fn a_piece_of_another_archive_is_not_loaded_into_the_chunk() {
    let _alone = super::tests::book_alone();
    // The chunk the title gave back, and the one that has its token now.
    let base = alloc_gpu(SIZE).unwrap();
    piece(base, 0x1_0000, FIRST, &Made(7)).unwrap();
    let stale = Source { archive: 8, offset: 0x9000 };
    assert_eq!(piece(base + 0x1_0000, 0x8000, stale, &NoBuffer), Err(gpu::FOREIGN));
    assert_eq!(piece(base, 0x1_0000, stale, &NoBuffer), Err(gpu::FOREIGN), "nor over bytes already read");
    // Its own pieces go on.
    assert_eq!(piece(base + 0x1_0000, 0x8000, SECOND, &NoBuffer), Ok(Some(Piece::Load(key(7), 0x1_0000))));
    give_back(base, SIZE);
}

#[test]
fn a_retained_buffer_serves_every_piece() {
    let _alone = super::tests::book_alone();
    let base = alloc_gpu(SIZE).unwrap();
    let kept = name(FIRST, SIZE as u64);
    assert_eq!(piece(base, 0x1_0000, FIRST, &Kept(kept, 6)), Ok(Some(Piece::Held)));
    assert_eq!(piece(base + 0x1_0000, 0x8000, SECOND, &NoBuffer), Ok(Some(Piece::Held)));
    assert_eq!(gpu_range(base + 0x1_0000, 0x8000), Ok(Some((key(6), 0x1_0000))));
    assert_eq!(give_back(base, SIZE), Some(Return::Gpu(key(6), Some(kept))), "it keeps its name");
}

#[test]
fn the_name_is_where_the_bytes_come_from() {
    let one = name(FIRST, 0x1000);
    assert_eq!(one, name(FIRST, 0x1000));
    assert_ne!(one, name(SECOND, 0x1000));
    assert_ne!(one, name(Source { archive: 8, ..FIRST }, 0x1000));
    assert_ne!(one, name(FIRST, 0x2000), "another part of the same resource");
}

/// Another thread's piece takes the chunk while this one makes its buffer:
/// one buffer stays, the other goes back.
#[test]
fn one_buffer_stays_of_two_made_at_once() {
    struct Late(usize, Cell<Option<Key>>);
    impl Buffers for Late {
        fn retained(&self, _: Name, _: u64) -> Result<Option<Key>, Refusal> {
            Ok(None)
        }
        fn create(&self, _: u64) -> Result<Key, Refusal> {
            piece(self.0, 0x1_0000, FIRST, &Made(8)).map(|_| key(9))
        }
        fn release(&self, key: Key) -> Result<(), Refusal> {
            self.1.set(Some(key));
            Ok(())
        }
    }
    let _alone = super::tests::book_alone();
    let base = alloc_gpu(SIZE).unwrap();
    let late = Late(base, Cell::new(None));
    assert_eq!(piece(base + 0x1_0000, 0x8000, SECOND, &late), Ok(Some(Piece::Load(key(8), 0x1_0000))));
    assert_eq!(late.1.get(), Some(key(9)));
    assert_eq!(give_back(base, SIZE), Some(Return::Gpu(key(8), Some(name(FIRST, SIZE as u64)))));
}

#[test]
fn a_piece_outside_a_chunk_is_refused() {
    let _alone = super::tests::book_alone();
    assert_eq!(piece(0x1000, 16, FIRST, &NoBuffer), Ok(None), "no token");
    let base = alloc_gpu(SIZE).unwrap();
    assert_eq!(piece(base + SIZE - 8, 16, FIRST, &NoBuffer), Err(gpu::OUTSIDE));
    give_back(base, SIZE);
    assert_eq!(piece(base, 16, FIRST, &NoBuffer), Err(gpu::OUTSIDE), "given back");
}
