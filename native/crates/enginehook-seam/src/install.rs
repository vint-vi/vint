//! The checks every installer makes before its first write: the table is for
//! this image, every row of it is claimed and decodes, and the image holds
//! each row's bytes.
//!
//! A seam keeps what is its own: the row type, the decode, the shape of its
//! rows, the refusal names and the writes. It calls [`rows`], judges the
//! shape, calls [`live`], and only then writes. Nothing here writes.

use enginehook_contract::refusal::Refusal;

use crate::sitetable::{ImageIdentity, SiteEntry, SiteTable};

/// The refusals a seam names for the checks of this module.
#[derive(Clone, Copy, Debug)]
pub struct Names {
    /// The table is for another image.
    pub image: Refusal,
    /// A row no seam of the installer claims.
    pub row: Refusal,
    /// The image does not hold a row's bytes.
    pub bytes: Refusal,
}

/// The rows of `seams` in `table`, decoded: the seams in the order given,
/// each one's rows in the table's order.
///
/// Refused, in this order: by `names.image` when the table is not for the
/// `observed` image; by the first refusal `decode` gives; by `names.row` when
/// the table holds a row of another seam.
pub fn rows<'t, R>(
    table: &'t SiteTable,
    observed: &ImageIdentity,
    seams: &[&str],
    names: Names,
    decode: impl Fn(&'t SiteEntry) -> Result<R, Refusal>,
) -> Result<Vec<R>, Refusal> {
    table.verify_image(observed).map_err(|_| names.image)?;
    let rows: Vec<R> = seams
        .iter()
        .flat_map(|seam| table.sites.iter().filter(move |site| site.seam == *seam))
        .map(decode)
        .collect::<Result<_, _>>()?;
    if rows.len() != table.sites.len() {
        return Err(names.row);
    }
    Ok(rows)
}

/// Every row of `table`, decoded, for a `decode` that refuses a row of
/// another seam itself.
///
/// Refused, in this order: by `names.image` when the table is not for the
/// `observed` image; by the first refusal `decode` gives.
pub fn every_row<'t, R>(
    table: &'t SiteTable,
    observed: &ImageIdentity,
    names: Names,
    decode: impl Fn(&'t SiteEntry) -> Result<R, Refusal>,
) -> Result<Vec<R>, Refusal> {
    table.verify_image(observed).map_err(|_| names.image)?;
    table.sites.iter().map(decode).collect()
}

/// Compares each span, `(rva, bytes)`, with the image loaded at `image_base`;
/// the first one that differs is refused by `names.bytes`.
///
/// # Safety
/// `image_base` is the base of a mapped image that holds every span given.
pub unsafe fn live<'a>(
    image_base: usize,
    spans: impl IntoIterator<Item = (usize, &'a [u8])>,
    names: Names,
) -> Result<(), Refusal> {
    for (rva, expected) in spans {
        // SAFETY: the caller's image holds the span.
        let live = unsafe { std::slice::from_raw_parts((image_base + rva) as *const u8, expected.len()) };
        if live != expected {
            return Err(names.bytes);
        }
    }
    Ok(())
}

/// The bytes of a row field written as pairs of hex digits with nothing
/// between them; `None` for an odd count or a pair that is not a number.
///
/// Stricter than [`crate::sitetable::decode_hex`], which reads a row's own
/// `bytes` and lets spaces and underscores through.
pub fn hex_pairs(text: &str) -> Option<Vec<u8>> {
    let pairs = text.as_bytes().chunks(2);
    pairs.map(|pair| std::str::from_utf8(pair).ok().filter(|p| p.len() == 2).and_then(|p| u8::from_str_radix(p, 16).ok())).collect()
}

#[cfg(test)]
mod tests;
