//! `SGD5`: the engine's shader file. Each record holds one shader container,
//! deflate-packed. The header tables are not decoded yet, so records are
//! found by their marker and cross-checked by their sizes:
//!
//! ```text
//! u8 name length (with NUL), name, NUL, u8 kind,
//! u32 n, u32 0x000DDCE7, u32 n, u32 unpacked size, raw deflate (n - 12 bytes)
//! ```

pub const MAGIC: &[u8; 4] = b"SGD5";
const MARKER: [u8; 4] = 0x000D_DCE7_u32.to_le_bytes();
/// Containers are at most a few MiB; refuse to allocate for absurd sizes.
const MAX_UNPACKED: usize = 64 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record<'a> {
    /// Offset of the marker in the file.
    pub offset: usize,
    /// Like `PS_<name>_<hash>_Wrapped`; `None` if the bytes before the
    /// record do not read as one.
    pub name: Option<&'a str>,
    /// Record type, meaning unknown (0x32 most shaders, 0x41 mesh shaders
    /// and some material families, 0x3c compute, 0x40, 0x42).
    pub kind: u8,
    packed: &'a [u8],
    unpacked_size: usize,
}

impl Record<'_> {
    /// The container, or `None` if the stream is corrupt.
    pub fn unpack(&self) -> Option<Vec<u8>> {
        let mut state = zlib_rs::Inflate::new(false, 15);
        // Grow with the stream instead of trusting a potentially huge header.
        let initial = self.packed.len().saturating_mul(4).max(4096);
        let mut out = vec![0; self.unpacked_size.min(initial)];
        loop {
            let in_pos = state.total_in() as usize;
            let out_pos = state.total_out() as usize;
            if out_pos == out.len() && out_pos < self.unpacked_size {
                out.resize((2 * out_pos).min(self.unpacked_size), 0);
            }
            // The end marker can follow an exactly full buffer, even an
            // empty one. Give inflate one byte to expose any excess output.
            let mut extra = [0; 1];
            let dst = if out_pos == self.unpacked_size {
                &mut extra[..]
            } else {
                &mut out[out_pos..]
            };
            let status = state
                .decompress(&self.packed[in_pos..], dst, zlib_rs::InflateFlush::NoFlush)
                .ok()?;
            let next_out = state.total_out() as usize;
            if status == zlib_rs::Status::StreamEnd {
                return (next_out == self.unpacked_size).then_some(out);
            }
            if status != zlib_rs::Status::Ok
                || out_pos == self.unpacked_size
                || (state.total_in() as usize == in_pos && next_out == out_pos)
            {
                return None;
            }
        }
    }
}

/// An SGD5 file, or a file holding one (an archive: records are found by
/// their marker, so no index is needed).
pub fn is_sgd5(file: &[u8]) -> bool {
    memchr::memmem::find(file, MAGIC).is_some()
}

/// Every record in an SGD5 file, in file order.
pub fn records(file: &[u8]) -> impl Iterator<Item = Record<'_>> {
    memchr::memmem::find_iter(file, &MARKER).filter_map(|at| record(file, at))
}

fn record(file: &[u8], at: usize) -> Option<Record<'_>> {
    let u32_at = |o: usize| Some(u32::from_le_bytes(*file.get(o..)?.first_chunk()?) as usize);
    let n = u32_at(at.checked_sub(4)?)?;
    let unpacked_size = u32_at(at + 8)?;
    if u32_at(at + 4)? != n || n < 12 || unpacked_size > MAX_UNPACKED {
        return None;
    }
    let nul = at.checked_sub(6)?;
    Some(Record {
        offset: at,
        name: (file[nul] == 0).then(|| name_before(file, nul)).flatten(),
        kind: file[at - 5],
        packed: file.get(at..)?.get(12..n)?,
        unpacked_size,
    })
}

/// The printable name that ends at `nul` and follows its length byte.
fn name_before(file: &[u8], nul: usize) -> Option<&str> {
    // A one-byte length includes the NUL. Even a printable prefix cannot
    // move the length byte farther back than 255 bytes.
    let earliest = nul.saturating_sub(usize::from(u8::MAX));
    let start = file[earliest..nul]
        .iter()
        .rposition(|b| !b.is_ascii_graphic())
        .map_or(earliest, |p| earliest + p);
    // From 32 characters on, the length byte can be printable too.
    (start..nul)
        .find(|&l| usize::from(file[l]) == nul - l)
        .and_then(|l| std::str::from_utf8(&file[l + 1..nul]).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(name: &[u8], size: u32, data: &[u8]) -> Vec<u8> {
        let n = u32::try_from(data.len() + 12).unwrap().to_le_bytes();
        let mut bytes = vec![u8::try_from(name.len() + 1).unwrap()];
        bytes.extend(name);
        bytes.extend([0, 0x32]);
        bytes.extend(n);
        bytes.extend(MARKER);
        bytes.extend(n);
        bytes.extend(size.to_le_bytes());
        bytes.extend(data);
        bytes
    }

    #[test]
    fn archive_scan_recovers_after_false_markers_and_incomplete_headers() {
        let mut file = [MARKER, *MAGIC, MARKER].concat();
        assert!(is_sgd5(&file));
        let mut bad = packed(b"bad", 0, &[3, 0]);
        bad[6] ^= 1;
        file.extend(bad);
        file.extend(packed(b"too big", MAX_UNPACKED as u32 + 1, &[]));
        let start = file.len();
        let good = packed(b"Pixel", 4, &[115, 137, 112, 114, 6, 0]);
        file.extend(&good);
        for end in start..file.len() {
            assert!(records(&file[..end]).next().is_none(), "at {end}");
        }
        file.extend(packed(&[b'x'; 254], 0, &[3, 0]));
        let mut records = records(&file);
        let first = records.next().unwrap();
        assert_eq!(
            (first.offset, first.kind, first.name),
            (start + 12, 0x32, Some("Pixel"))
        );
        assert_eq!(first.unpack().unwrap(), b"DXBC");
        let second = records.next().unwrap();
        assert_eq!(second.name.unwrap().len(), 254);
        assert_eq!(second.unpack().unwrap(), b"");
        assert!(records.next().is_none());
    }

    #[test]
    fn deflate_must_finish_at_exactly_the_declared_size() {
        // A raw DEFLATE stream of 12,000 x's, long enough to grow the buffer twice.
        let data = [
            237, 193, 49, 1, 0, 0, 0, 194, 160, 218, 139, 111, 12, 31, 160, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 224, 111,
        ];
        let unpack = |size, data: &[u8]| {
            records(&packed(b"test", size, data))
                .next()
                .unwrap()
                .unpack()
        };
        assert_eq!(unpack(12000, &data).unwrap(), vec![b'x'; 12000]);
        for size in [0, 4096, 8192, 11999, 12001] {
            assert!(unpack(size, &data).is_none(), "{size}");
        }
        assert!(unpack(12000, &data[..data.len() - 1]).is_none());
        assert!(unpack(1, &[0xff]).is_none());
    }
}
