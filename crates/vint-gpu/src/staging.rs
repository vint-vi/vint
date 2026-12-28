//! Upload memory for bytes the CPU sends to buffers in the card's memory.
//! A user cuts a piece of `n` bytes, writes the bytes into it, and queues a
//! copy out of it; the submission that takes the copy marks the piece taken
//! by its number. Pieces are cut from arenas of [`ARENA`] bytes, and an arena
//! is cut from again once nothing waits in it and the highest submission
//! that took a piece of it has finished. A piece of more than
//! [`ARENA_PIECE_MOST`] bytes is an upload buffer of its own, which the
//! caller retires once its copy is on a queue.
//!
//! Each user keeps its own [`Staging`] behind its own lock (the buffer
//! objects' uploads, `crate::shadow`; the fed heap, `crate::heapfeed`): the
//! arenas are written only under it.
//!
//! The lock protects the arenas; the host's call that makes upload memory is
//! made with no lock held, since the submitting thread waits for the users'
//! locks. So [`Staging::cut`] never makes memory: where no arena has room
//! and none is free, or the piece is a buffer of its own, it says what is
//! wanted ([`Want`]). The user lets its lock go, has it made
//! ([`Want::make`]), takes the lock again and cuts the piece from what was
//! made ([`Staging::cut_with`]). An arena made by a thread that another
//! thread's arena overtook meanwhile is a spare. Arenas in system memory
//! that a spike of uploads left behind go back to the host once unused for
//! as long as an empty heap is kept ([`Staging::take_idle`],
//! `crate::heaps::release_idle`); those in the card's memory are capped
//! ([`local`]) and stay.
//!
//! What the users keep for it: a piece's bytes are read and its copy queued
//! in one section of the user's lock, the cut included, so that a later
//! copy holds later bytes whichever threads make them.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::host;

mod local;

/// Bytes of an upload arena.
const ARENA: u64 = 16 << 20;
/// An upload of more than this gets a buffer of its own.
const ARENA_PIECE_MOST: u64 = 4 << 20;

/// The staging cursor is aligned even for an unaligned last title page.
fn cut_size(len: u64) -> u64 {
    len.max(1).next_multiple_of(16)
}

fn unused_tail(used: u64, offset: u64, reserved: u64, staged: u64) -> u64 {
    if staged == 0
        || staged >= reserved
        || reserved > ARENA_PIECE_MOST
        || used.checked_sub(offset) != Some(cut_size(reserved))
    {
        return 0;
    }
    cut_size(reserved) - cut_size(staged)
}

/// System-memory arenas of all users alive now.
static SYSTEM_ARENAS: AtomicUsize = AtomicUsize::new(0);

/// Whether any arena could be given back (asked with no lock).
pub(crate) fn may_have_idle() -> bool {
    SYSTEM_ARENAS.load(Relaxed) > 0
}

/// Upload memory cut for one upload: the CPU writes the piece, and the
/// copy of the submission that takes it reads it.
pub(crate) struct Piece {
    pub(crate) buffer: ID3D12Resource,
    /// Where the piece begins in `buffer`.
    pub(crate) offset: u64,
    /// Where the CPU writes it (`buffer`'s mapping at `offset`).
    pub(crate) data: *mut u8,
    /// The arena it was cut from; none for a buffer of its own.
    pub(crate) arena: Option<usize>,
}

/// One arena of upload memory.
pub(crate) struct Arena {
    buffer: ID3D12Resource,
    /// In the card's memory ([`local`]).
    local: bool,
    data: *mut u8,
    /// Bytes cut since it was last (re)started.
    used: u64,
    /// Pieces cut and not yet taken by a submission.
    waiting: u32,
    /// The highest submission that took a piece of it: it is used again
    /// once that one has finished and nothing waits in it.
    sent_in: u64,
    /// When it last stopped being the current one (`crate::host::now_ms`).
    left: u64,
}

impl Arena {
    /// Whether nothing was cut from it for `timeout` ms and the card is done
    /// with it (`finished`: the last submission finished).
    fn idle(&self, now: u64, timeout: u64, finished: u64) -> bool {
        !self.local
            && self.waiting == 0
            && self.sent_in <= finished
            && now.saturating_sub(self.left) >= timeout
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        if !self.local {
            SYSTEM_ARENAS.fetch_sub(1, Relaxed);
        }
    }
}

/// A user's arenas.
pub(crate) struct Staging {
    /// By number, which pieces name; `None`: given back, the number free
    /// for the next arena made.
    arenas: Vec<Option<Arena>>,
    /// The arena pieces are cut from now.
    current: Option<usize>,
    /// The name its arenas are given on the host.
    name: &'static str,
    /// Told of every upload buffer made: whether an arena, and its bytes.
    made: fn(bool, u64),
}

// SAFETY: the arenas' mappings are written only by the holder of the
// `Staging` (each user keeps it behind its own lock); D3D12 objects are
// free-threaded.
unsafe impl Send for Staging {}

impl Staging {
    /// No arenas yet. `name`: what its arenas are called on the host;
    /// `made`: told of each upload buffer made (whether an arena, bytes).
    pub(crate) const fn new(name: &'static str, made: fn(bool, u64)) -> Staging {
        Staging {
            arenas: Vec::new(),
            current: None,
            name,
            made,
        }
    }

    /// Upload memory for `len` bytes: from an arena, or a buffer of its own
    /// over [`ARENA_PIECE_MOST`]. Makes nothing: where that takes upload
    /// memory not yet made, what is wanted, which the caller makes with its
    /// lock let go and cuts from with [`Staging::cut_with`].
    pub(crate) fn cut(&mut self, len: u64) -> Result<Piece, Want> {
        let (name, made) = (self.name, self.made);
        let want = |own| Want {
            len,
            own,
            name,
            made,
        };
        if len > ARENA_PIECE_MOST {
            return Err(want(true));
        }
        let piece = cut_size(len);
        if !self.current_has(piece) {
            let finished = crate::host::finished();
            let current = self.current;
            let free =
                self.arenas.iter_mut().enumerate().find_map(|(i, a)| {
                    let a = a.as_mut()?;
                    (Some(i) != current && a.waiting == 0 && a.sent_in <= finished)
                        .then_some((i, a))
                });
            let Some((i, arena)) = free else {
                return Err(want(false));
            };
            arena.used = 0;
            self.make_current(i);
        }
        Ok(self.cut_current(piece))
    }

    /// Upload memory for `len` bytes from `made` (a [`Want`]'s, made with
    /// no lock held): a buffer of its own is the piece; an arena is added
    /// to the arenas, becomes the current one if that has no room for the
    /// piece, and the piece is cut from the current one. `Err(made)`, with
    /// nothing changed, where `made` cannot hold the piece (an arena for a
    /// piece over [`ARENA_PIECE_MOST`], a buffer of its own shorter than
    /// `len`): never for the `len` of the [`Want`] it was made for. The
    /// caller drops it with its lock let go.
    pub(crate) fn cut_with(&mut self, len: u64, made: Made) -> Result<Piece, Made> {
        if made.own {
            if made.len < len {
                return Err(made);
            }
            return Ok(Piece {
                buffer: made.buffer,
                offset: 0,
                data: made.data,
                arena: None,
            });
        }
        if len > ARENA_PIECE_MOST {
            return Err(made);
        }
        if !made.local {
            SYSTEM_ARENAS.fetch_add(1, Relaxed);
        }
        let arena = Some(Arena {
            buffer: made.buffer,
            local: made.local,
            data: made.data,
            used: 0,
            waiting: 0,
            sent_in: 0,
            left: crate::host::now_ms(),
        });
        let number = match self.arenas.iter().position(Option::is_none) {
            Some(i) => {
                self.arenas[i] = arena;
                i
            }
            None => {
                self.arenas.push(arena);
                self.arenas.len() - 1
            }
        };
        let piece = cut_size(len);
        if !self.current_has(piece) {
            self.make_current(number);
        }
        Ok(self.cut_current(piece))
    }

    /// [`Staging::cut_with`] of `made` where there is some and it holds the
    /// piece, else [`Staging::cut`]. What of `made` is not used stays in it,
    /// for the caller to drop with its lock let go.
    pub(crate) fn cut_from(&mut self, len: u64, made: &mut Option<Made>) -> Result<Piece, Want> {
        match made.take().map(|m| self.cut_with(len, m)) {
            Some(Ok(piece)) => Ok(piece),
            Some(Err(m)) => {
                *made = Some(m);
                self.cut(len)
            }
            None => self.cut(len),
        }
    }

    /// Whether the current arena has room for `piece` bytes.
    fn current_has(&self, piece: u64) -> bool {
        self.current
            .and_then(|i| self.arenas[i].as_ref())
            .is_some_and(|a| a.used + piece <= ARENA)
    }

    fn make_current(&mut self, number: usize) {
        if let Some(a) = self
            .current
            .replace(number)
            .and_then(|i| self.arenas[i].as_mut())
        {
            a.left = crate::host::now_ms();
        }
    }

    /// Takes out the system-memory arenas not cut from for `timeout` ms that
    /// nothing waits in and the card is done with; never the current one.
    /// The caller drops them with its lock let go: a release on the host.
    pub(crate) fn take_idle(&mut self, now: u64, timeout: u64) -> Vec<Arena> {
        let finished = crate::host::finished();
        let current = self.current;
        self.arenas
            .iter_mut()
            .enumerate()
            .filter(|(i, _)| Some(*i) != current)
            .filter_map(|(_, a)| a.take_if(|a| a.idle(now, timeout, finished)))
            .collect()
    }

    /// A piece of `piece` bytes (on 16) from the current arena, which has
    /// room for it.
    fn cut_current(&mut self, piece: u64) -> Piece {
        let i = self.current.expect("an arena with room is current");
        let a = self.arenas[i].as_mut().expect("the current arena stays");
        let at = a.used;
        a.used += piece;
        a.waiting += 1;
        // SAFETY: inside the arena's mapping (`ARENA` bytes).
        Piece {
            buffer: a.buffer.clone(),
            offset: at,
            data: unsafe { a.data.add(at as usize) },
            arena: Some(i),
        }
    }

    #[cfg(feature = "bench")]
    pub(crate) fn is_local(&self, index: Option<usize>) -> bool {
        index
            .and_then(|i| self.arenas[i].as_ref())
            .is_some_and(|a| a.local)
    }

    /// A piece cut from arena `arena` (a [`Piece`]'s) is taken by
    /// submission `number`: the arena is used again once that one has
    /// finished. Nothing for a buffer of its own.
    pub(crate) fn taken(&mut self, arena: Option<usize>, number: u64) {
        // (An arena a piece waits in is never given back.)
        if let Some(a) = arena.and_then(|i| self.arenas[i].as_mut()) {
            a.waiting = a.waiting.saturating_sub(1);
            a.sent_in = a.sent_in.max(number);
        }
    }

    /// Return the unused suffix of the most recent reservation under the
    /// same lock as its cut. The caller has finished staging and will
    /// reference only the prefix. Keep the original waiting piece and
    /// submission fence. Nothing here permits reuse of the live prefix.
    pub(crate) fn reclaim_tail(&mut self, piece: &Piece, reserved: u64, staged: u64) -> u64 {
        let Some(i) = piece.arena.filter(|&i| self.current == Some(i)) else {
            return 0;
        };
        let Some(a) = self.arenas[i].as_mut() else {
            return 0;
        };
        if a.waiting == 0 || a.buffer != piece.buffer {
            return 0;
        }
        let bytes = unused_tail(a.used, piece.offset, reserved, staged);
        a.used -= bytes;
        bytes
    }

    /// Extends the tail piece of `arena` in-place from `old_len` to `new_len` without
    /// creating a new upload allocation or copy entry, returning the pointer at `offset + old_len`.
    pub(crate) fn try_extend_tail(
        &mut self,
        arena: usize,
        offset: u64,
        old_len: u64,
        new_len: u64,
    ) -> Option<*mut u8> {
        if new_len <= old_len || new_len > ARENA_PIECE_MOST || self.current != Some(arena) {
            return None;
        }
        let a = self.arenas.get_mut(arena)?.as_mut()?;
        let old_piece = cut_size(old_len);
        let new_piece = cut_size(new_len);
        if offset + old_piece != a.used || offset + new_piece > ARENA {
            return None;
        }
        a.used = offset + new_piece;
        // SAFETY: `offset + old_len < offset + new_piece <= ARENA` inside the arena's mapping.
        Some(unsafe { a.data.add((offset + old_len) as usize) })
    }
}

/// Upload memory a [`Staging::cut`] wants made: an arena, or a buffer of
/// its own of `len` bytes.
pub(crate) struct Want {
    len: u64,
    own: bool,
    name: &'static str,
    made: fn(bool, u64),
}

impl Want {
    /// Makes it on the host, with no lock of the user's held (the host's
    /// call may wait). `None` if the host made no upload buffer.
    pub(crate) fn make(self) -> Option<Made> {
        self.make_in(false)
    }

    /// Only reusable arenas of owned buffer uploads are eligible for local
    /// staging. The fed heap and one-off allocations retain their old path.
    pub(crate) fn make_owned(self) -> Option<Made> {
        self.make_in(true)
    }

    fn make_in(self, owned: bool) -> Option<Made> {
        let host = host()?;
        let bytes = if self.own { self.len } else { ARENA };
        let local = if owned && !self.own {
            local::arena(host)
        } else {
            None
        };
        let is_local = local.is_some();
        let (buffer, data) =
            local.or_else(|| host.upload_buffer(crate::hostmem::Pool::Upload, bytes))?;
        if !self.own {
            let name = self.name;
            crate::host::name(&buffer, || name.into());
        }
        (self.made)(!self.own, bytes);
        Some(Made {
            buffer,
            data,
            local: is_local,
            own: self.own,
            len: bytes,
        })
    }
}

/// Upload memory made for a [`Want`], for [`Staging::cut_with`].
pub(crate) struct Made {
    buffer: ID3D12Resource,
    local: bool,
    data: *mut u8,
    own: bool,
    len: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A spike's arenas go once idle; the current one, one a piece waits in
    /// and one the card may still read stay, under their numbers.
    #[test]
    #[ignore = "requires an idle D3D12 adapter, no parallel host tests"]
    fn idle_arenas_go_back_and_numbers_stay() {
        let mut s = Staging::new("idle test", |_, _| {});
        let mut fill = |s: &mut Staging| {
            let mut last = None;
            for _ in 0..4 {
                let mut made = None;
                let piece = loop {
                    match s.cut_from(ARENA_PIECE_MOST, &mut made) {
                        Ok(piece) => break piece,
                        Err(want) => made = Some(want.make().expect("upload memory")),
                    }
                };
                last = piece.arena;
            }
            last.unwrap()
        };
        let numbers: Vec<_> = (0..4).map(|_| fill(&mut s)).collect();
        assert_eq!(numbers, [0, 1, 2, 3]);
        assert!(may_have_idle());
        for _ in 0..4 {
            s.taken(Some(1), 0);
            s.taken(Some(2), u64::MAX);
            s.taken(Some(3), 0);
        }
        let now = crate::host::now_ms();
        assert!(s.take_idle(now, 60_000).is_empty());
        assert_eq!(s.take_idle(now + 60_000, 60_000).len(), 1);
        let kept: Vec<_> = s.arenas.iter().map(Option::is_some).collect();
        assert_eq!(kept, [true, false, true, true]);
        // The current arena, free but current, is full: the next goes in
        // the number given back.
        assert_eq!(fill(&mut s), 1);
        assert_eq!(s.arenas.len(), 4);
    }

    #[test]
    fn reclaim_only_the_last_aligned_upload_suffix() {
        for size in [1, 15, 16, 17, 4095, 65536, 131073, ARENA_PIECE_MOST] {
            let at = ARENA - cut_size(size);
            for staged in [1, 15, 16, 17, 4095, 65536, size] {
                let bytes = unused_tail(ARENA, at, size, staged);
                assert_eq!(ARENA - bytes, at + cut_size(staged.min(size)));
            }
            // A failed partial read retries the full object. Later cuts or
            // a stale offset must never give an earlier prefix away.
            assert_eq!(unused_tail(ARENA, at, size, size), 0);
            assert_eq!(unused_tail(ARENA, at, size, 0), 0);
            assert_eq!(unused_tail(ARENA, at - 16, size, 1), 0);
            assert_eq!(unused_tail(0, at, size, 1), 0);
        }
    }
}
