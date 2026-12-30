//! What the reads put into a GPU chunk, and what it holds when the engine
//! gives it back.
//!
//! A class-B chunk of a GPU store is asked before its reads are known, so the
//! ask books a token only ([`Home::Asked`]). The read of its first piece says
//! what the chunk will hold: the archive, the piece's offset in it and the
//! chunk's size name the content, because the streamer walks a resource's
//! pieces in order over its chunks. That read takes the buffer:
//!
//! - the one the book retained with this content: every byte is there, none of
//!   the chunk's pieces is read;
//! - else a new one, and every piece is loaded into it.
//!
//! At the give-back a chunk whose pieces were all read, and proven on the card,
//! stays in the book under its name; any other goes.

use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Content as Name, Key};

use super::{Home, container, gpu, with_book};

/// The content of a GPU chunk.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Fill {
    /// What it holds once it is whole. `None`: its pieces did not come in order
    /// from its first byte on, so nothing says what it holds.
    name: Option<Name>,
    /// Bytes its reads wrote.
    bytes: u64,
    /// The buffer came with its content.
    held: bool,
    /// The archive of its first read. A chunk is of one resource file, so
    /// every piece of it comes from this archive.
    archive: u64,
}

impl Fill {
    /// The name of a chunk of `size` bytes that holds everything.
    pub(super) fn whole(&self, size: usize) -> Option<Name> {
        self.name.filter(|_| self.held || self.bytes == size as u64)
    }

    /// Counts in the read of `len` bytes at `offset`. One that does not
    /// follow the bytes read so far is counted and its first few are logged:
    /// the streamer reads a chunk from its first byte on, so such a read is
    /// either a second read of the chunk or one meant for another chunk.
    fn read(&mut self, base: usize, offset: u64, len: u64, source: Source) {
        if offset == self.bytes {
            self.bytes += len;
            return;
        }
        enginehook_telemetry::count!(super::GPU_PIECE_UNORDERED, len as usize);
        static TOLD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if self.name.is_some() && TOLD.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 32 {
            tracing::warn!(
                chunk = format_args!("{base:#x}"),
                offset,
                len,
                read_so_far = self.bytes,
                archive = format_args!("{:#x}", source.archive),
                archive_offset = source.offset,
                "streamed chunks: a piece does not follow the bytes its GPU chunk has read"
            );
        }
        self.name = None;
    }
}

/// Where a piece's bytes come from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Source {
    pub archive: u64,
    pub offset: u64,
}

/// The name of a chunk of `size` bytes whose first byte is `source`'s.
pub fn name(source: Source, size: u64) -> Name {
    let mut bytes = [0u8; 24];
    bytes[..8].copy_from_slice(&source.archive.to_le_bytes());
    bytes[8..16].copy_from_slice(&source.offset.to_le_bytes());
    bytes[16..].copy_from_slice(&size.to_le_bytes());
    Name(xxhash_rust::xxh3::xxh3_128(&bytes))
}

/// What a piece read at a token does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Piece {
    /// It is loaded into this buffer at this offset.
    Load(Key, u64),
    /// Nothing: the chunk holds it already.
    Held,
    /// It belongs to a prebuilt acceleration structure, a chunk without
    /// memory: its token and the piece's offset in it.
    Facts(usize, u64),
}

/// The buffers a chunk takes (the device owner's `ResourceBook`).
pub trait Buffers {
    /// The retained buffer of `size` bytes with this content.
    fn retained(&self, name: Name, size: u64) -> Result<Option<Key>, Refusal>;
    fn create(&self, size: u64) -> Result<Key, Refusal>;
    /// Takes back a buffer no chunk got.
    fn release(&self, key: Key) -> Result<(), Refusal>;
}

/// A chunk whose first piece is being read.
struct Empty {
    base: usize,
    generation: u64,
    size: u64,
}

enum Found {
    Piece(Piece),
    Empty(Empty),
}

/// The piece of `len` bytes from `source` to the token range at `address`;
/// `None` when that is no token. The first piece of a chunk takes its buffer
/// from `buffers`, outside the chunk book's lock.
pub fn piece(address: usize, len: u64, source: Source, buffers: &impl Buffers) -> Result<Option<Piece>, Refusal> {
    if !gpu::is_token(address) {
        return Ok(None);
    }
    let empty = match find(address, len, source)? {
        Found::Piece(piece) => return Ok(Some(piece)),
        Found::Empty(empty) => empty,
    };
    let name = (address == empty.base).then(|| name(source, empty.size));
    let retained = match name {
        Some(name) => buffers.retained(name, empty.size)?,
        None => None,
    };
    let held = retained.is_some();
    let key = match retained {
        Some(key) => key,
        None => buffers.create(empty.size)?,
    };
    let taken = with_book(|book| {
        let take = |block: &mut super::Block| {
            let asked = block.generation == empty.generation && block.home == Home::Asked;
            if asked {
                block.home = Home::Vram(key);
                block.fill = Fill { name, bytes: 0, held, archive: source.archive };
            }
            asked
        };
        book.change(empty.base, take).unwrap_or(false)
    });
    if !taken {
        buffers.release(key)?;
    }
    match find(address, len, source)? {
        Found::Piece(piece) => Ok(Some(piece)),
        Found::Empty(_) => Err(gpu::OUTSIDE),
    }
}

/// What `address .. address + len` is now; a piece to load is counted in. A
/// piece from another archive than the chunk's first one was enqueued for a
/// chunk that is gone, whose token another chunk has now ([`gpu::FOREIGN`]).
fn find(address: usize, len: u64, source: Source) -> Result<Found, Refusal> {
    with_book(|book| {
        let (base, block) = container(book, address).ok_or(gpu::OUTSIDE)?;
        let offset = (address - base) as u64;
        if offset.checked_add(len).is_none_or(|end| end > block.size as u64) {
            return Err(gpu::OUTSIDE);
        }
        Ok(match block.home {
            Home::Asked => Found::Empty(Empty { base, generation: block.generation, size: block.size as u64 }),
            Home::Vram(_) if block.fill.archive != source.archive => return Err(gpu::FOREIGN),
            Home::Vram(_) if block.fill.held => Found::Piece(Piece::Held),
            Home::Vram(key) => {
                book.change(base, |block| block.fill.read(base, offset, len, source));
                Found::Piece(Piece::Load(key, offset))
            }
            Home::Facts => Found::Piece(Piece::Facts(base, offset)),
            Home::Nowhere => return Err(gpu::NO_CONTENT),
            Home::Ram => return Err(gpu::OUTSIDE),
        })
    })
}
