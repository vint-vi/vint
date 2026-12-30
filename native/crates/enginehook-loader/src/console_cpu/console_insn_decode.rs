//! Decodes the few console CPU instructions a PC processor may lack.
//! Encodings: AMD64 Architecture Programmer's Manual, volumes 3 and 4.

/// One instruction, or the console's cache-line clearing loop taken as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleOnly {
    Clwb,
    Clzero,
    ClzeroLoop { end_reg: u8 },
    Rdpru,
    Monitorx,
    Mwaitx,
    Rdpid(u8),
    Extrq { dst: u8, src: Option<u8>, len: u8, idx: u8 },
    Insertq { dst: u8, src: u8, reg: bool, len: u8, idx: u8 },
    Ud2,
}

/// The low `len` bits set; both field operands are six bits wide and a length of zero means 64.
fn field_mask(len: u8) -> u64 {
    match len % 64 {
        0 => u64::MAX,
        bits => (1 << bits) - 1,
    }
}

/// EXTRQ: the `len`-bit field of `v` that starts at bit `idx`, zero-extended.
pub fn extrq(v: u64, len: u8, idx: u8) -> u64 {
    (v >> (idx % 64)) & field_mask(len)
}

/// INSERTQ: `dst` with its `len`-bit field at bit `idx` replaced by the low bits of `src`.
pub fn insertq(dst: u64, src: u64, len: u8, idx: u8) -> u64 {
    let (mask, at) = (field_mask(len), idx % 64);
    dst & !(mask << at) | (src & mask) << at
}

/// The prefixes that take part in choosing an instruction. A REX prefix counts
/// only right before the opcode; one followed by another prefix is ignored.
#[derive(Default)]
struct Prefixes {
    size: bool,
    address: bool,
    rep: bool,
    /// The last of F2 and F3, the one that chooses the opcode; 0 for neither.
    repeat: u8,
    lock: bool,
    rex: u8,
}

impl Prefixes {
    /// The prefixes of `code` and where its opcode starts.
    fn read(code: &[u8]) -> Option<(Self, usize)> {
        let mut p = Self::default();
        for (at, &byte) in code.iter().enumerate() {
            let mut rex = 0;
            match byte {
                0x66 => p.size = true,
                0x67 => p.address = true,
                0xf0 => p.lock = true,
                0xf2 => p.repeat = byte,
                0xf3 => (p.rep, p.repeat) = (true, byte),
                0x26 | 0x2e | 0x36 | 0x3e | 0x64 | 0x65 => {}
                0x40..=0x4f => rex = byte,
                _ => return Some((p, at)),
            }
            p.rex = rex;
        }
        None
    }
}

/// A ModRM byte with its register numbers widened by REX.
struct ModRm {
    register_form: bool,
    /// The three-bit field that extends the opcode.
    digit: u8,
    reg: u8,
    rm: u8,
    /// Bytes of ModRM, SIB and displacement together.
    len: usize,
}

impl ModRm {
    fn read(bytes: &[u8], rex: u8) -> Option<Self> {
        let byte = *bytes.first()?;
        let (mode, digit, low) = (byte >> 6, byte >> 3 & 7, byte & 7);
        let mut len = 1;
        if mode != 3 {
            let mut base = low;
            if low == 4 {
                base = *bytes.get(1)? & 7;
                len += 1;
            }
            len += match mode {
                0 if base == 5 => 4,
                1 => 1,
                2 => 4,
                _ => 0,
            };
        }
        (bytes.len() >= len).then_some(Self {
            register_form: mode == 3,
            digit,
            reg: digit | (rex & 4) << 1,
            rm: low | (rex & 1) << 3,
            len,
        })
    }
}

/// What follows `clzero` in a clearing loop, `add rax, 64; cmp rax, end; jb` back
/// to the `clzero`: the register that holds `end`.
fn loop_end(after_clzero: &[u8]) -> Option<u8> {
    let &[0x48, 0x83, 0xc0, 0x40, rex @ (0x48 | 0x4c), 0x39, cmp, 0x72, 0xf4, ..] = after_clzero else {
        return None;
    };
    (cmp & 0xc7 == 0xc0).then_some(cmp >> 3 & 7 | (rex & 4) << 1)
}

/// The instruction at the start of `code` and its length, if it is one of [`ConsoleOnly`].
pub fn decode(code: &[u8]) -> Option<(ConsoleOnly, usize)> {
    let (p, start) = Prefixes::read(code)?;
    let [0x0f, opcode, rest @ ..] = &code[start..] else { return None };
    // None of these instructions takes LOCK.
    if p.lock {
        return None;
    }
    let at = start + 2;
    let modrm = || ModRm::read(rest, p.rex);
    match *opcode {
        0x0b => Some((ConsoleOnly::Ud2, at)),
        0x01 => {
            let what = match *rest.first()? {
                0xfa => ConsoleOnly::Monitorx,
                0xfb => ConsoleOnly::Mwaitx,
                // A 32-bit address is one line, never the loop.
                0xfc => match loop_end(&rest[1..]).filter(|_| !p.address) {
                    Some(end_reg) => return Some((ConsoleOnly::ClzeroLoop { end_reg }, at + 10)),
                    None => ConsoleOnly::Clzero,
                },
                0xfd => ConsoleOnly::Rdpru,
                _ => return None,
            };
            Some((what, at + 1))
        }
        0xae if p.size => {
            let m = modrm()?;
            (!m.register_form && m.digit == 6).then_some((ConsoleOnly::Clwb, at + m.len))
        }
        0xc7 if p.rep => {
            let m = modrm()?;
            (m.register_form && m.digit == 7).then_some((ConsoleOnly::Rdpid(m.rm), at + m.len))
        }
        // F2 is INSERTQ, 66 alone is EXTRQ, F3 is neither.
        0x78 | 0x79 if p.repeat == 0xf2 || (p.size && p.repeat == 0) => {
            let m = modrm()?;
            if !m.register_form {
                return None;
            }
            let immediate = *opcode == 0x78;
            let (len, idx) = if immediate { (*rest.get(m.len)?, *rest.get(m.len + 1)?) } else { (0, 0) };
            let size = at + m.len + if immediate { 2 } else { 0 };
            let what = match (p.repeat == 0xf2, immediate) {
                (true, _) => ConsoleOnly::Insertq { dst: m.reg, src: m.rm, reg: !immediate, len, idx },
                (false, true) if m.digit == 0 => ConsoleOnly::Extrq { dst: m.rm, src: None, len, idx },
                (false, true) => return None,
                (false, false) => ConsoleOnly::Extrq { dst: m.reg, src: Some(m.rm), len, idx },
            };
            Some((what, size))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_encoding_decodes_with_its_length() {
        for (code, what) in [
            (&[0x0f, 0x01, 0xfa][..], ConsoleOnly::Monitorx),
            (&[0x0f, 0x01, 0xfb], ConsoleOnly::Mwaitx),
            (&[0x67, 0x0f, 0x01, 0xfc], ConsoleOnly::Clzero),
            (&[0x0f, 0x01, 0xfd], ConsoleOnly::Rdpru),
            (&[0x0f, 0x0b], ConsoleOnly::Ud2),
            (&[0x66, 0x0f, 0xae, 0x30], ConsoleOnly::Clwb),
            (&[0x66, 0x41, 0x0f, 0xae, 0x74, 0x24, 0x40], ConsoleOnly::Clwb),
            (&[0x66, 0x0f, 0xae, 0x35, 1, 2, 3, 4], ConsoleOnly::Clwb),
            (&[0x66, 0x0f, 0xae, 0x34, 0x25, 1, 2, 3, 4], ConsoleOnly::Clwb),
            (&[0xf3, 0x41, 0x0f, 0xc7, 0xf9], ConsoleOnly::Rdpid(9)),
            (&[0x66, 0x41, 0x0f, 0x78, 0xc3, 12, 8], ConsoleOnly::Extrq { dst: 11, src: None, len: 12, idx: 8 }),
            (&[0x66, 0x44, 0x0f, 0x79, 0xca], ConsoleOnly::Extrq { dst: 9, src: Some(2), len: 0, idx: 0 }),
            (&[0xf2, 0x0f, 0x78, 0xca, 12, 8], ConsoleOnly::Insertq { dst: 1, src: 2, reg: false, len: 12, idx: 8 }),
            (&[0xf2, 0x45, 0x0f, 0x79, 0xca], ConsoleOnly::Insertq { dst: 9, src: 10, reg: true, len: 0, idx: 0 }),
        ] {
            assert_eq!(decode(code), Some((what, code.len())), "{code:02x?}");
            for cut in 0..code.len() {
                assert_eq!(decode(&code[..cut]), None, "{code:02x?} cut to {cut}");
            }
        }
    }

    #[test]
    fn neighbouring_encodings_are_left_alone() {
        for code in [
            &[0x0f, 0xae, 0x30][..],              // xsaveopt
            &[0x66, 0x0f, 0xae, 0x38],            // clflushopt
            &[0x66, 0x0f, 0xae, 0xf0],            // tpause
            &[0x0f, 0xc7, 0xf8],                  // rdseed
            &[0xf3, 0x0f, 0xc7, 0x38],            // memory form
            &[0x66, 0x0f, 0x78, 0xc8, 12, 8],     // /1
            &[0xf2, 0xf3, 0x0f, 0x79, 0xc8],      // F3 last
            &[0x0f, 0x01, 0xf9],                  // rdtscp
            &[0xf0, 0x0f, 0x01, 0xfc],            // lock
            &[0x90],
        ] {
            assert_eq!(decode(code), None, "{code:02x?}");
        }
    }

    #[test]
    fn a_clear_loop_names_its_end_register() {
        let code = |rex, cmp| [0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40, rex, 0x39, cmp, 0x72, 0xf4];
        assert_eq!(decode(&code(0x48, 0xd0)), Some((ConsoleOnly::ClzeroLoop { end_reg: 2 }, 12)));
        assert_eq!(decode(&code(0x4c, 0xc8)), Some((ConsoleOnly::ClzeroLoop { end_reg: 9 }, 12)));
        assert_eq!(decode(&code(0x48, 0xd1)), Some((ConsoleOnly::Clzero, 3)));
        assert_eq!(decode(&code(0x48, 0xd0)[..11]), Some((ConsoleOnly::Clzero, 3)));
        let narrow: Vec<u8> = std::iter::once(0x67).chain(code(0x48, 0xd0)).collect();
        assert_eq!(decode(&narrow), Some((ConsoleOnly::Clzero, 4)));
    }

    #[test]
    fn bit_fields_move_as_the_manual_says() {
        assert_eq!(extrq(0x0123_4567_89ab_cdef, 12, 8), 0xbcd);
        assert_eq!(extrq(u64::MAX, 0, 0), u64::MAX);
        assert_eq!(insertq(0, 0xfff, 8, 4), 0xff0);
        assert_eq!(insertq(u64::MAX, 0, 8, 56), 0x00ff_ffff_ffff_ffff);
        assert_eq!(insertq(1, 2, 0, 0), 2);
    }
}
