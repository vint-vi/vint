use std::ffi::c_void;

use enginehook_seam::sitetable::{Field, SiteTable};
use enginehook_settings::effects::{Effect, Effects};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::decode;
use super::*;

const ROWS: &str = include_str!("../../sites/screen-effects.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

struct FakeImage {
    base: usize,
}

impl FakeImage {
    const LEN: usize = 0x0500_0000;

    fn new(table: &SiteTable) -> FakeImage {
        // SAFETY: a fresh read-write allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), Self::LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len()) };
        }
        FakeImage { base }
    }

    fn at(&self, rva: usize, len: usize) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) }
    }

    fn changed<'t>(&self, table: &'t SiteTable) -> Vec<&'t str> {
        let rows = table.sites.iter();
        rows.filter(|r| self.at(r.rva.unwrap() as usize, r.bytes.len()) != &r.bytes[..])
            .map(|r| r.name.as_str())
            .collect()
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn the_rows_decode_and_every_row_is_a_whole_instruction_patch() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    for entry in &table.sites {
        let row = decode(entry).unwrap_or_else(|_| panic!("{}", entry.name));
        assert_eq!(row.effect, Effect::AimVignette);
        assert_eq!(row.to.len(), row.bytes.len());
        assert_ne!(&row.to[..], row.bytes);
    }
    let audit = audit(&[], &table.image);
    assert!(audit.whole.is_ok());
    assert_eq!(audit.rows.len(), table.sites.len());
    assert!(!audit.accepted(), "an empty image holds none of the bytes");
}

#[test]
fn a_row_that_names_another_effect_or_a_bad_patch_is_refused() {
    let table = table();
    let find = |name: &str| table.sites.iter().find(|row| row.name == name).unwrap().clone();
    let mut row = find("aim_vignette_aim");
    row.fields.insert("effect".to_owned(), Field::Str("effect_nothing".to_owned()));
    assert_eq!(decode(&row).unwrap_err().name(), "screen-effects-site-row");
    let mut row = find("aim_vignette_aim");
    row.fields.insert("to".to_owned(), Field::Str("90".to_owned()));
    assert!(decode(&row).is_err(), "a patch keeps the length");
    let mut row = find("aim_vignette_aim");
    row.fields.insert("form".to_owned(), Field::Str("detour".to_owned()));
    assert!(decode(&row).is_err());
}

#[test]
fn an_effect_that_is_on_reads_and_writes_nothing() {
    let table = table();
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    // The default keeps the effect: not even the image identity is looked at.
    install_table(&table, 0, &other, Effects::default()).expect("nothing to do");
    install_table(&table, 0, &other, Effects::default().with(Effect::Vignette)).expect("nothing to do");
}

#[test]
fn aim_vignette_off_writes_both_jumps_to_their_own_target() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut effects = Effects::default();
    effects.set(Effect::AimVignette, false);
    install_table(&table, image.base, &table.image, effects).expect("installed");
    assert_eq!(image.changed(&table), ["aim_vignette_aim", "aim_vignette_fast"]);
    assert_eq!(image.at(0x496aaf + 7, 2), [0xeb, 0x27]);
    assert_eq!(image.at(0x496b47 + 10, 2), [0xeb, 0x43]);
}

#[test]
fn mismatched_bytes_refuse_and_write_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation.
    unsafe { ((image.base + 0x496b47) as *mut u8).write(0x00) };
    let mut effects = Effects::default();
    effects.set(Effect::AimVignette, false);
    let refusal = install_table(&table, image.base, &table.image, effects).unwrap_err();
    assert_eq!(refusal.name(), "screen-effects-site-bytes");
    // Only the byte this test changed differs; nothing was written.
    assert_eq!(image.changed(&table), ["aim_vignette_fast"]);
}

#[test]
fn another_image_is_refused() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let mut effects = Effects::default();
    effects.set(Effect::AimVignette, false);
    let refusal = install_table(&table, image.base, &other, effects).unwrap_err();
    assert_eq!(refusal.name(), "screen-effects-image-mismatch");
    assert!(image.changed(&table).is_empty());
}
