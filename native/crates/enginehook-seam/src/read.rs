//! Guarded reads of the title's tables: every read is bounds-checked against
//! a length the caller declared, and arithmetic is checked. A table the title
//! owns is never trusted by shape.

/// Why a read of the title's memory was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    #[error("a read of {len} bytes at offset {offset:#x} is outside {size:#x}")]
    OutOfBounds {
        offset: usize,
        len: usize,
        size: usize,
    },
    #[error("the count {count} exceeds the declared maximum {max}")]
    CountTooLarge { count: usize, max: usize },
}

/// A read-only view of a table of little-endian `u32` the title owns, as a
/// byte slice the caller has already bounded.
#[derive(Debug, Clone, Copy)]
pub struct U32Table<'a> {
    bytes: &'a [u8],
}

impl<'a> U32Table<'a> {
    pub fn new(bytes: &'a [u8]) -> U32Table<'a> {
        U32Table { bytes }
    }

    pub fn len(&self) -> usize {
        self.bytes.len() / 4
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The entry at `index`, or `OutOfBounds`.
    pub fn get(&self, index: u32) -> Result<u32, ReadError> {
        read_u32_le(self.bytes, index as usize * 4)
    }

    /// Every entry at `indices`, in order, or the first refusal.
    pub fn all(&self, indices: &[u32]) -> Result<Vec<u32>, ReadError> {
        indices.iter().map(|&index| self.get(index)).collect()
    }
}

/// The RVA a 5-byte `call rel32` at `rva` reaches; `None` for any other
/// bytes or a target below RVA 0. The one decoder of every call-redirect row.
pub fn call_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    let [0xE8, rel @ ..] = bytes else { return None };
    let rel: [u8; 4] = rel.try_into().ok()?;
    usize::try_from(i64::try_from(rva).ok()? + 5 + i64::from(i32::from_le_bytes(rel))).ok()
}

/// Reads a little-endian `u32` at `offset`.
pub fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, ReadError> {
    let end = offset.checked_add(4).ok_or(ReadError::OutOfBounds {
        offset,
        len: 4,
        size: bytes.len(),
    })?;
    let field = bytes.get(offset..end).ok_or(ReadError::OutOfBounds {
        offset,
        len: 4,
        size: bytes.len(),
    })?;
    Ok(u32::from_le_bytes(field.try_into().expect("four bytes")))
}

/// Reads a little-endian `u64` at `offset`.
pub fn read_u64_le(bytes: &[u8], offset: usize) -> Result<u64, ReadError> {
    let end = offset.checked_add(8).ok_or(ReadError::OutOfBounds {
        offset,
        len: 8,
        size: bytes.len(),
    })?;
    let field = bytes.get(offset..end).ok_or(ReadError::OutOfBounds {
        offset,
        len: 8,
        size: bytes.len(),
    })?;
    Ok(u64::from_le_bytes(field.try_into().expect("eight bytes")))
}

/// Reads the `u32` at `index` of a table at `at`, whose readable length the
/// caller declares and has validated.
///
/// # Safety
/// `at` points to `len` readable bytes for the duration of the call, and the
/// caller holds whatever guard makes that true.
pub unsafe fn read_u32_at(at: *const u8, len: usize, index: u32) -> Result<u32, ReadError> {
    if at.is_null() {
        return Err(ReadError::OutOfBounds {
            offset: index as usize * 4,
            len: 4,
            size: 0,
        });
    }
    // SAFETY: as this function's contract.
    let bytes = unsafe { std::slice::from_raw_parts(at, len) };
    read_u32_le(bytes, index as usize * 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_rel32_names_its_target() {
        // `call $-0` : back to its own first byte.
        assert_eq!(call_target(0x1000, &[0xE8, 0xFB, 0xFF, 0xFF, 0xFF]), Some(0x1000));
        assert_eq!(call_target(0x1000, &[0xE8, 0x10, 0, 0, 0]), Some(0x1015));
        assert_eq!(call_target(0, &[0xE8, 0xF0, 0xFF, 0xFF, 0xFF]), None, "below the image");
        assert_eq!(call_target(0x1000, &[0xE9, 0x10, 0, 0, 0]), None, "a jump");
        assert_eq!(call_target(0x1000, &[0xE8, 0x10, 0, 0]), None, "four bytes");
        assert_eq!(call_target(0x1000, &[0xE8, 0x10, 0, 0, 0, 0x90]), None, "six bytes");
    }

    #[test]
    fn reads_inside_and_refuses_outside() {
        let bytes = [1u8, 0, 0, 0, 2, 0, 0, 0];
        assert_eq!(read_u32_le(&bytes, 0), Ok(1));
        assert_eq!(read_u32_le(&bytes, 4), Ok(2));
        assert!(matches!(
            read_u32_le(&bytes, 5),
            Err(ReadError::OutOfBounds { .. })
        ));
        assert!(matches!(
            read_u32_le(&bytes, usize::MAX),
            Err(ReadError::OutOfBounds { .. })
        ));
        assert_eq!(
            read_u64_le(&bytes, 0),
            Ok(1 | (2u64 << 32))
        );
    }

    #[test]
    fn a_table_index_is_bounded() {
        let bytes = [7u8, 0, 0, 0, 8, 0, 0, 0];
        let table = U32Table::new(&bytes);
        assert_eq!(table.len(), 2);
        assert_eq!(table.get(1), Ok(8));
        assert!(matches!(table.get(2), Err(ReadError::OutOfBounds { .. })));
        assert_eq!(table.all(&[1, 0]), Ok(vec![8, 7]));
        assert!(matches!(table.all(&[0, 9]), Err(ReadError::OutOfBounds { .. })));
    }

    #[test]
    fn a_null_table_is_refused() {
        assert!(matches!(
            // SAFETY: the pointer is checked before it is used.
            unsafe { read_u32_at(std::ptr::null(), 16, 0) },
            Err(ReadError::OutOfBounds { .. })
        ));
    }
}
