//! The seam's rows decoded once into its plan: where the apply is, and the
//! language and subtitles members' offsets in a settings wrapper, read from
//! the title's own parser records and code.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::sitetable::SiteEntry;
use enginehook_settings::knobs::Store;
use enginehook_settings::model::Language;

use super::{BAD_ROW, SEAM};

/// The apply's displaced entry: `push r15; push r14; push r13`.
pub const APPLY_ENTRY: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];

/// A parser record: u32 hash, u32 size, u16, then u32 member offsets.
const RECORD_OFFSETS: usize = 0xA;

/// Where the two members live in a wrapper and what "on" is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// `general.language` (u32, joaat of the title's language code).
    pub language: usize,
    /// `hud.subtitles` (u32; 0 = off).
    pub subtitles: usize,
    /// The title's own "subtitles on" value.
    pub subtitles_on: u32,
}

/// Everything the install needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan<'a> {
    pub apply_rva: usize,
    pub apply_bytes: &'a [u8],
    /// Every compared-only row: `(rva, bytes)`.
    pub compared: [(usize, &'a [u8]); 3],
    pub layout: Layout,
}

/// The values the hook writes into a wrapper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Values {
    pub language: u32,
    pub subtitles: u32,
}

fn int(entry: &SiteEntry, key: &str) -> Result<usize, Refusal> {
    entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Member `index`'s offset in a parser record whose hash must be `hash`.
pub fn record_member(bytes: &[u8], hash: u32, index: usize) -> Option<usize> {
    if u32_at(bytes, 0)? != hash {
        return None;
    }
    let size = u32_at(bytes, 4)?;
    let offset = u32_at(bytes, RECORD_OFFSETS + 4 * index)?;
    (offset < size).then_some(offset as usize)
}

/// `mov eax, imm32; mov [rsi+disp32], eax`: `(disp, imm)`.
pub fn store_of(bytes: &[u8]) -> Option<(usize, u32)> {
    let [0xB8, i0, i1, i2, i3, 0x89, 0x86, d0, d1, d2, d3] = *bytes else { return None };
    let disp = usize::try_from(i32::from_le_bytes([d0, d1, d2, d3])).ok()?;
    Some((disp, u32::from_le_bytes([i0, i1, i2, i3])))
}

/// The plan from the seam's rows (exactly one of each form).
pub fn plan<'a>(rows: &[&'a SiteEntry]) -> Result<Plan<'a>, Refusal> {
    let (mut apply, mut root, mut general, mut subtitles) = (None, None, None, None);
    for entry in rows {
        entry.verify().map_err(|_| BAD_ROW)?;
        if entry.seam != SEAM {
            return Err(BAD_ROW);
        }
        let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
        let slot = match entry.fields.get("form").and_then(|f| f.as_str()) {
            Some("apply-detour") => &mut apply,
            Some("root-record") => &mut root,
            Some("general-record") => &mut general,
            Some("subtitles-default") => &mut subtitles,
            _ => return Err(BAD_ROW),
        };
        if slot.replace((rva, *entry)).is_some() {
            return Err(BAD_ROW);
        }
    }
    let ((apply_rva, apply), (root_rva, root), (general_rva, general), (subtitles_rva, subtitles)) =
        (apply.ok_or(BAD_ROW)?, root.ok_or(BAD_ROW)?, general.ok_or(BAD_ROW)?, subtitles.ok_or(BAD_ROW)?);
    if apply.bytes != APPLY_ENTRY {
        return Err(BAD_ROW);
    }
    let hash = |entry: &SiteEntry| u32::try_from(int(entry, "record_hash")?).map_err(|_| BAD_ROW);
    let general_at = record_member(&root.bytes, hash(root)?, int(root, "general_member")?).ok_or(BAD_ROW)?;
    let language_at =
        record_member(&general.bytes, hash(general)?, int(general, "language_member")?).ok_or(BAD_ROW)?;
    let language = int(apply, "root")? + general_at + language_at;
    let (subtitles_at, subtitles_on) = store_of(&subtitles.bytes).ok_or(BAD_ROW)?;
    let wrapper_len = int(apply, "wrapper_len")?;
    // Both members are u32 inside a wrapper, apart, and "on" is not "off".
    if language + 4 > wrapper_len || subtitles_at + 4 > wrapper_len || language.abs_diff(subtitles_at) < 4 || subtitles_on == 0
    {
        return Err(BAD_ROW);
    }
    Ok(Plan {
        apply_rva,
        apply_bytes: &apply.bytes,
        compared: [(root_rva, &root.bytes), (general_rva, &general.bytes), (subtitles_rva, &subtitles.bytes)],
        layout: Layout { language, subtitles: subtitles_at, subtitles_on },
    })
}

/// What the hook writes for a resolved `language` and the subtitles choice.
/// `None` only for [`Language::Auto`] (resolve it first).
pub fn values(layout: &Layout, language: Language, subtitles: bool) -> Option<Values> {
    Some(Values { language: language.profile_hash()?, subtitles: if subtitles { layout.subtitles_on } else { 0 } })
}

/// `stores` moved from the collection to the wrapper that holds it at
/// `collection`; `None` when one falls outside `wrapper_len`.
pub fn in_wrapper(mut stores: Vec<Store>, collection: usize, wrapper_len: usize) -> Option<Vec<Store>> {
    for store in &mut stores {
        store.offset = store.offset.checked_add(u32::try_from(collection).ok()?)?;
        if store.offset as usize + usize::from(store.width) > wrapper_len || !matches!(store.width, 1 | 4) {
            return None;
        }
    }
    Some(stores)
}

/// Writes `stores` (wrapper offsets, [`in_wrapper`]) into `wrapper`; `false`
/// when one falls outside.
pub fn write_start(wrapper: &mut [u8], stores: &[Store]) -> bool {
    stores.iter().all(|store| {
        let (at, width) = (store.offset as usize, usize::from(store.width));
        let Some(slot) = wrapper.get_mut(at..at + width) else { return false };
        slot.copy_from_slice(&store.value.to_le_bytes()[..width]);
        true
    })
}

/// Writes `values` into `wrapper` (a wrapper's bytes) at the layout's
/// offsets; `false` when a member falls outside.
pub fn write(wrapper: &mut [u8], layout: &Layout, values: Values) -> bool {
    let mut put = |at: usize, value: u32| match wrapper.get_mut(at..at + 4) {
        Some(slot) => {
            slot.copy_from_slice(&value.to_le_bytes());
            true
        }
        None => false,
    };
    put(layout.language, values.language) && put(layout.subtitles, values.subtitles)
}
