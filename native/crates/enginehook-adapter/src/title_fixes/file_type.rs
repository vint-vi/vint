//! Menu idle: a file that is in none of its archive's tables has no type
//! (`fix_menu_idle`).
//!
//! The title finds the type of a file of an archive in one of three tables:
//! resources, compressed and plain files. It tests the first two searches for
//! null and not the third, so a file in none of them ends the game (seen after
//! some time in the main menu). Found by Kestrel Next (its issue 3, GPL-3.0);
//! that the answer is 255 by Polka, by way of Suspect and Visix (GPL-3.0).
//!
//! For "no type" the title itself has 255: its search of a type by the file's
//! extension and the same question to its other loader answer that, and no
//! type is registered under it. 0 is a type, that of an archive. The third
//! search's one call gives a record of 255 in place of null; every present one
//! is the title's own.

use std::sync::atomic::AtomicUsize;

use super::own;

/// The title's third search, `ptr(archive, u32 file)`.
pub(super) static SEARCH: AtomicUsize = AtomicUsize::new(0);

/// Holds the byte the title reads (+0xE).
static NO_TYPE: [u8; 16] = [0xFF; 16];

pub(super) extern "system" fn plain(archive: usize, file: u32) -> *const u8 {
    // SAFETY: the title's search, with its own arguments.
    let search: extern "system" fn(usize, u32) -> *const u8 =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u32) -> *const u8>(own(&SEARCH)) };
    or_no_type(search(archive, file))
}

/// `found`, or a record of no type for null.
pub(super) fn or_no_type(found: *const u8) -> *const u8 {
    if found.is_null() { NO_TYPE.as_ptr() } else { found }
}
