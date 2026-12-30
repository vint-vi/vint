//! The container of a shader program, the console's and the host's (`DXBC`): a
//! table of named parts. Read as far as the pipeline needs it.

#[cfg(any(test, feature = "shader-capture"))]
mod digest;
#[cfg(any(test, feature = "shader-capture"))]
pub(crate) use digest::resign;

/// The name of a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FourCC(pub [u8; 4]);

impl FourCC {
    pub const DXIL: FourCC = FourCC(*b"DXIL");
    pub const PSV0: FourCC = FourCC(*b"PSV0");
    pub const ISG1: FourCC = FourCC(*b"ISG1");
    pub const OSG1: FourCC = FourCC(*b"OSG1");
    pub const PSG1: FourCC = FourCC(*b"PSG1");
    pub const SFI0: FourCC = FourCC(*b"SFI0");
}

#[derive(Debug, Clone, Copy)]
pub struct Part<'a> {
    pub fourcc: FourCC,
    /// Of the part's header, from the container's first byte.
    pub offset: usize,
    pub data: &'a [u8],
}

#[derive(Debug, Clone)]
pub struct Container<'a> {
    pub parts: Vec<Part<'a>>,
}

const HEADER_SIZE: usize = 0x20;
const MAX_PARTS: usize = 256;

impl<'a> Container<'a> {
    /// `None`: `data` does not start with a whole container.
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        if !data.starts_with(b"DXBC") {
            return None;
        }
        let data = data.get(..u32_at(data, 0x18)? as usize)?;
        let count = u32_at(data, 0x1C)? as usize;
        let table_end = HEADER_SIZE + 4 * count;
        if count > MAX_PARTS || table_end > data.len() {
            return None;
        }
        let part = |i: usize| {
            let offset = u32_at(data, HEADER_SIZE + 4 * i)? as usize;
            let header = data.get(offset..).filter(|_| offset >= table_end)?;
            let fourcc = FourCC(*header.first_chunk()?);
            let size = u32_at(header, 4)? as usize;
            Some(Part { fourcc, offset, data: header.get(8..)?.get(..size)? })
        };
        Some(Container { parts: (0..count).map(part).collect::<Option<_>>()? })
    }

    pub fn part(&self, fourcc: FourCC) -> Option<&Part<'a>> {
        self.parts.iter().find(|p| p.fourcc == fourcc)
    }
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?))
}

/// The output row of `SV_Position` in the host program `dxil` (the last stage
/// before the rasteriser). A pixel program's input must sit at the row the
/// previous stage writes it: the PSO create refuses a pixel input at another
/// row (measured: `E_INVALIDARG`). `None` when the program has no output
/// signature or writes no position.
pub(crate) fn output_position_row(dxil: &[u8]) -> Option<u32> {
    /// Bytes of a signature element: stream, name, index, system value, type,
    /// row, masks, precision.
    const ELEMENT: usize = 32;
    /// `D3D_NAME_POSITION`.
    const POSITION: u32 = 1;
    let container = Container::parse(dxil)?;
    let signature = container.part(FourCC::OSG1)?.data;
    let (count, first) = (u32_at(signature, 0)? as usize, u32_at(signature, 4)? as usize);
    let elements = signature.get(first..)?.chunks_exact(ELEMENT).take(count);
    let word = |element: &[u8], n: usize| u32_at(element, 4 * n);
    let mut positions = elements.filter(|e| (word(e, 0), word(e, 2), word(e, 3)) == (Some(0), Some(0), Some(POSITION)));
    word(positions.next()?, 5).filter(|&row| row != u32::MAX)
}

/// A container of `parts`, without a digest.
#[cfg(test)]
pub(crate) fn build(parts: &[(FourCC, &[u8])]) -> Vec<u8> {
    let table = HEADER_SIZE + 4 * parts.len();
    let total = table + parts.iter().map(|(_, d)| 8 + d.len()).sum::<usize>();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"DXBC");
    out.extend_from_slice(&[0; 16]);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(parts.len() as u32).to_le_bytes());
    let mut offset = table;
    for (_, d) in parts {
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += 8 + d.len();
    }
    for (fourcc, d) in parts {
        out.extend_from_slice(&fourcc.0);
        out.extend_from_slice(&(d.len() as u32).to_le_bytes());
        out.extend_from_slice(d);
    }
    out
}

#[cfg(test)]
#[path = "dxbc_tests.rs"]
mod tests;
