//! A copy of a suspended thread's stack, laid out so that it can be unwound
//! in place of the original: the byte copied from address `a` sits at an
//! address equal to `a` modulo 16. An unwinder may restore saved XMM
//! registers with aligned loads, so a copy at another phase can fault. The
//! loader's and the telemetry's stack walks share it.

/// The alignment the copy keeps, that of an XMM slot.
const ALIGN: usize = 16;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Block([u8; ALIGN]);

/// The buffer: up to `room` stack bytes, then `slack` zeroed ones an unwind
/// step may read past the copied part.
pub struct StackCopy {
    blocks: Vec<Block>,
    room: usize,
    slack: usize,
    /// The original stack pointer.
    rsp: usize,
    len: usize,
}

impl StackCopy {
    /// Allocates everything: nothing later does, so the copy can be made
    /// while the thread is suspended.
    pub fn new(room: usize, slack: usize) -> Self {
        let blocks = (ALIGN + room + slack).div_ceil(ALIGN);
        Self { blocks: vec![Block([0; ALIGN]); blocks], room, slack, rsp: 0, len: 0 }
    }

    /// The most stack bytes one copy holds.
    pub fn room(&self) -> usize {
        self.room
    }

    /// Starts a copy of the stack from `rsp` up: where its first byte goes,
    /// with [`Self::room`] writable bytes behind it.
    pub fn begin(&mut self, rsp: usize) -> *mut u8 {
        self.rsp = rsp;
        self.len = 0;
        // In bounds: the phase is below ALIGN, the buffer's extra block.
        self.blocks.as_mut_ptr().cast::<u8>().wrapping_add(rsp % ALIGN)
    }

    /// The copy holds `len` bytes; what an unwind may read after them is
    /// zeroed.
    pub fn end(&mut self, len: usize) {
        self.len = len.min(self.room);
        let (from, to) = (self.rsp % ALIGN + self.len, self.rsp % ALIGN + self.len + self.slack);
        self.buffer()[from..to].fill(0);
    }

    /// The original stack pointer and the bytes copied from it.
    pub fn original(&self) -> (usize, usize) {
        (self.rsp, self.len)
    }

    /// Where the copy of the byte at the original stack pointer is.
    pub fn low(&self) -> usize {
        self.blocks.as_ptr() as usize + self.rsp % ALIGN
    }

    /// `value` moved into the copy when it points into the copied stack.
    pub fn moved(&self, value: u64) -> u64 {
        match (value as usize).checked_sub(self.rsp) {
            Some(at) if at < self.len => (self.low() + at) as u64,
            _ => value,
        }
    }

    /// Moves every copied word that points into the copied stack.
    pub fn move_words(&mut self) {
        let (from, len) = (self.rsp % ALIGN, self.len);
        for at in (from..from + len / 8 * 8).step_by(8) {
            let mut word = [0; 8];
            word.copy_from_slice(&self.buffer()[at..at + 8]);
            let moved = self.moved(u64::from_ne_bytes(word));
            self.buffer()[at..at + 8].copy_from_slice(&moved.to_ne_bytes());
        }
    }

    fn buffer(&mut self) -> &mut [u8] {
        // SAFETY: the blocks are initialised plain bytes, borrowed as long as
        // `self`.
        unsafe { std::slice::from_raw_parts_mut(self.blocks.as_mut_ptr().cast(), self.blocks.len() * ALIGN) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_keeps_the_phase_of_the_stack_pointer() {
        let mut copy = StackCopy::new(64, 32);
        for rsp in (0x7000..0x7020).step_by(8) {
            assert_eq!(copy.begin(rsp) as usize, copy.low());
            assert_eq!(copy.low() % 16, rsp % 16, "rsp {rsp:#x}");
            copy.end(64);
            assert_eq!(copy.moved(rsp as u64 + 24) as usize, copy.low() + 24);
            assert_eq!(copy.moved(rsp as u64 + 64), rsp as u64 + 64, "past the copy");
            assert_eq!(copy.moved(rsp as u64 - 8), rsp as u64 - 8, "below the copy");
        }
    }

    #[test]
    fn the_end_is_zeroed_and_words_into_the_stack_move() {
        let mut copy = StackCopy::new(32, 16);
        copy.buffer().fill(0xff);
        let rsp = 0x7008usize;
        let words = [0x7010u64, 0x9000];
        let at = copy.begin(rsp);
        // SAFETY: 16 bytes into a copy with room for 32.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr().cast(), at, 16) };
        copy.end(16);
        copy.move_words();
        let low = copy.low() as u64;
        let bytes = &copy.buffer()[8..8 + 32];
        let word = |i: usize| u64::from_ne_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap());
        assert_eq!([word(0), word(1), word(2), word(3)], [low + 8, 0x9000, 0, 0]);
    }
}
