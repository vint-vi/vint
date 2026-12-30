//! Whose upscaler answers the four FidelityFX calls: the one shipped with the
//! program, or one the user put in its place.
//!
//! The answer is read from the code that will run, not from a setting: the
//! file each module was really loaded from, and the first bytes of the four
//! entries in memory against that file. So both ways in are seen: other files
//! (`fsr4_dll_dir`, or files replaced beside the program), and a tool in the
//! process that takes over the shipped files' entries (OptiScaler loaded as
//! `dxgi.dll`). A `fsr4_dll_dir` that holds a copy of the shipped files is
//! still the shipped upscaler. Read once, when the DLLs are loaded.

use super::model::build_of;

/// SDK 2.4.0 `signedbin/amd_fidelityfx_loader_dx12.dll`, 39 184 bytes. The
/// shipped upscaler DLL is a row of [`super::model::BUILDS`].
pub const SHIPPED_LOADER: &str = "caad22187ba608284ec912135202ae15506be944ad2e3c1689ad944631c417c7";

/// The entry bytes compared: more than any jump a hook writes there, less than
/// the shortest entry.
const ENTRY_BYTES: usize = 16;

/// Whose code answers the four calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The shipped files, unchanged in memory.
    Shipped,
    /// A loaded DLL is not the shipped file.
    OtherFiles,
    /// The shipped files, with their entries taken over by a tool in the process.
    TakenOver,
}

impl Origin {
    /// Whether the user's own upscaler answers.
    pub fn is_own(self) -> bool {
        self != Origin::Shipped
    }

    /// For the log and a stop's line.
    pub const fn text(self) -> &'static str {
        match self {
            Origin::Shipped => "shipped FidelityFX DLLs",
            Origin::OtherFiles => "the user's own upscaler: other DLL files",
            Origin::TakenOver => "the user's own upscaler: a tool in the process takes the calls",
        }
    }
}

/// One loaded module and the file it was loaded from.
pub struct Loaded<'a> {
    pub base: usize,
    pub file: &'a [u8],
    /// The file's BLAKE3 (hex).
    pub blake3: &'a str,
    /// The addresses `GetProcAddress` answered for the four calls.
    pub entries: [usize; 4],
}

/// Whose code answers, for the two loaded modules.
///
/// # Safety
/// Each `base` is the base of a module loaded from its `file`.
pub unsafe fn of(loader: &Loaded<'_>, upscaler: &Loaded<'_>) -> Origin {
    if !loader.blake3.eq_ignore_ascii_case(SHIPPED_LOADER) || build_of(upscaler.blake3).is_none() {
        return Origin::OtherFiles;
    }
    // SAFETY: by this function's contract.
    if unsafe { taken_over(loader) || taken_over(upscaler) } { Origin::TakenOver } else { Origin::Shipped }
}

/// Whether an entry is not the file's own code: it is outside the module, or
/// its first bytes are others.
///
/// # Safety
/// `module.base` is the base of a module loaded from `module.file`.
pub(super) unsafe fn taken_over(module: &Loaded<'_>) -> bool {
    module.entries.iter().any(|&entry| {
        let own = entry
            .checked_sub(module.base)
            .and_then(|rva| file_offset(module.file, rva))
            .and_then(|at| module.file.get(at..at + ENTRY_BYTES));
        // SAFETY: the entry lies in the file-backed part of a section of the
        // loaded module, with all the bytes compared.
        own.is_none_or(|own| own != unsafe { std::slice::from_raw_parts(entry as *const u8, ENTRY_BYTES) })
    })
}

/// Where the PE `file` holds the byte at `rva`; `None` outside its sections'
/// file-backed parts.
pub(super) fn file_offset(file: &[u8], rva: usize) -> Option<usize> {
    let word = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize);
    let half = |at: usize| Some(u16::from_le_bytes(file.get(at..at + 2)?.try_into().ok()?) as usize);
    let pe = word(0x3C)?;
    let sections = pe + 24 + half(pe + 20)?;
    (0..half(pe + 6)?).find_map(|index| {
        let row = sections + 40 * index;
        let (address, size, offset) = (word(row + 12)?, word(row + 16)?, word(row + 20)?);
        (address..address + size.saturating_sub(ENTRY_BYTES)).contains(&rva).then(|| offset + rva - address)
    })
}

#[cfg(test)]
#[path = "origin_tests.rs"]
mod tests;
