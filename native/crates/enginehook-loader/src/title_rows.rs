//! The title's facts that the diagnostics of this crate read and patch: the
//! rows of `sites/title-diagnostics.toml`.
//!
//! A row is given out only for the image the table is for and with its digest
//! right; whether the mapped image holds its bytes is asked by whoever writes
//! there ([`Row::is_in`]).

use enginehook_seam::sitetable::{ImageIdentity, NotifyEntry, SiteTable};

const ROWS: &str = include_str!("../sites/title-diagnostics.toml");

/// Why a row cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Missing {
    #[error("the table of the title's places does not parse")]
    Table,
    #[error("another build of the title")]
    Image,
    #[error("the row of the title's place is not whole")]
    Row,
}

/// One place of the title.
pub struct Row {
    /// Offset in the image.
    pub at: usize,
    entry: NotifyEntry,
}

/// The row `name`, for the image `observed`.
pub fn row(name: &str, observed: &ImageIdentity) -> Result<Row, Missing> {
    let table = SiteTable::parse(ROWS).map_err(|_| Missing::Table)?;
    table.verify_image(observed).map_err(|_| Missing::Image)?;
    let entry = table.notify(name).ok_or(Missing::Row)?.clone();
    entry.verify().map_err(|_| Missing::Row)?;
    let at = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(Missing::Row)?;
    Ok(Row { at, entry })
}

impl Row {
    /// The whole instructions the title has there.
    pub fn bytes(&self) -> &[u8] {
        &self.entry.bytes
    }

    /// The row's field `key`: another offset in the image, or a value.
    pub fn field(&self, key: &str) -> Result<usize, Missing> {
        self.entry.field(key).ok_or(Missing::Row)
    }

    /// Whether the image mapped at `base` holds the row's bytes.
    ///
    /// # Safety
    /// `base..base + size` is a mapped image.
    pub unsafe fn is_in(&self, base: usize, size: usize) -> bool {
        if self.at.checked_add(self.bytes().len()).is_none_or(|end| end > size) {
            return false;
        }
        // SAFETY: by this function's contract, the span is inside the image.
        unsafe { std::slice::from_raw_parts((base + self.at) as *const u8, self.bytes().len()) == self.bytes() }
    }

    /// Where the rip-relative operand that ends the row's bytes leads.
    #[cfg(test)]
    pub(crate) fn leads_to(&self) -> usize {
        let len = self.bytes().len();
        let disp = i32::from_le_bytes(self.bytes()[len - 4..].try_into().unwrap());
        (self.at as i64 + len as i64 + i64::from(disp)) as usize
    }
}

/// The identity the table is for.
#[cfg(test)]
pub(crate) fn known() -> ImageIdentity {
    SiteTable::parse(ROWS).expect("the rows parse").image
}

#[cfg(test)]
mod tests;
