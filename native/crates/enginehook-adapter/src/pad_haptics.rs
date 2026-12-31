//! VINT, 2026-12-31. Optional input/pad-haptics. The community fork's
//! PadHaptics group (GPL-3.0) is mixed by this build but has no audio send.
//! Copy it just before output and leave every mix group untouched.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::Refusal;
use enginehook_pads::haptics;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, InjectionForm, Kind, Point, SiteEntry, SiteTable};

const SEAM: &str = "input/pad-haptics";
const ROWS: &str = include_str!("../sites/pad-haptics.toml");
const TABLE: Refusal = Refusal::new("pad-haptics-site-table");
const PATCH: Refusal = Refusal::new("pad-haptics-patch-failed");
const NAMES: Names = Names {
    image: Refusal::new("pad-haptics-image-mismatch"),
    row: Refusal::new("pad-haptics-site-row"),
    bytes: Refusal::new("pad-haptics-site-bytes"),
};

const OUTPUT: usize = 0x4e5_9960;
const MANAGER: usize = 0xa92_4088;
const PAD_ID: usize = 0xaa3_6944;
const FRAME: usize = 256;
const GROUP_SIZE: usize = 0x820;
static IMAGE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

fn decode(site: &SiteEntry) -> Result<&[u8], Refusal> {
    site.verify().map_err(|_| NAMES.row)?;
    if site.name != "mix_group_output"
        || site.rva != Some(OUTPUT as u64)
        || site.kind != Kind::InlineHook
        || site.point != Point::Entry
        || site.injection != InjectionForm::Entry
        || site.bytes.len() != 17
        || site.fields.get("manager_rva").and_then(|v| v.as_int()) != Some(MANAGER as i64)
        || site
            .fields
            .get("pad_group_index_rva")
            .and_then(|v| v.as_int())
            != Some(PAD_ID as i64)
    {
        return Err(NAMES.row);
    }
    Ok(&site.bytes)
}

fn one(rows: &[&[u8]]) -> Result<(), Refusal> {
    if rows.len() == 1 {
        Ok(())
    } else {
        Err(NAMES.row)
    }
}

pub(super) fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("pad-haptics", TABLE);
    };
    crate::audit::run(
        "pad-haptics",
        &table,
        image,
        observed,
        &[SEAM],
        NAMES,
        decode,
        |bytes| (OUTPUT, bytes.len(), true),
        one,
    )
}

/// No refusal in this optional feature should preclude ordinary game audio.
pub(super) fn install(base: usize, observed: &ImageIdentity) {
    if !haptics::enabled() {
        return;
    }
    match install_checked(base, observed) {
        Ok(()) => haptics::start(),
        Err(reason) => tracing::warn!(
            reason = reason.name(),
            "DualSense audio haptics unavailable for this session"
        ),
    }
}

fn install_checked(base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| TABLE)?;
    let rows = install::rows(&table, observed, &[SEAM], NAMES, decode)?;
    one(&rows)?;
    let bytes = rows[0];
    // SAFETY: this build is mapped, and its identity and the single constant
    // RVA were verified. The title is not yet running.
    unsafe { install::live(base, [(OUTPUT, bytes)], NAMES)? };
    IMAGE.store(base, Ordering::Release);
    // SAFETY: the complete 17-byte entry consists of three pushes, a stack
    // adjustment and a load relative to rcx. No RIP-relative operands. The
    // seam stores the original before the first mixer call can occur.
    unsafe {
        enginehook_seam::detour(
            base + OUTPUT,
            bytes,
            &[],
            output as *const () as usize,
            &ORIGINAL,
        )
    }
    .map_err(|_| PATCH)
}

unsafe extern "system" fn output(group: usize) -> usize {
    if haptics::capturing() {
        // SAFETY: the mixer owns this live group and its frame throughout the call.
        unsafe { capture(IMAGE.load(Ordering::Acquire), group) };
    }
    // SAFETY: the seam installed an original entry of this exact signature.
    let original = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> usize>(
            ORIGINAL.load(Ordering::Acquire),
        )
    };
    unsafe { original(group) }
}

/// The sole mixer callback. Nothing in this path locks, allocates or logs.
/// SAFETY: globals are inside the verified image. The mixer keeps the
/// manager, its group array and this group's channel buffers alive.
unsafe fn capture(base: usize, group: usize) {
    unsafe {
        let manager = ((base + MANAGER) as *const usize).read_volatile();
        if manager == 0 {
            return;
        }
        let id = ((base + PAD_ID) as *const u16).read_volatile();
        let count = ((manager + 0x14) as *const u32).read_volatile();
        let groups = ((manager + 0x18) as *const usize).read_volatile();
        if !is_pad(group, groups, id, count) {
            return;
        }
        let channels = ((group + 0x7d0) as *const u32).read_volatile();
        if channels == 0 {
            return;
        }
        let buffers = (group + 0x670) as *const *const f32;
        let left = *buffers;
        let right = if channels == 1 { left } else { *buffers.add(1) };
        if !left.is_null() && !right.is_null() {
            haptics::submit(
                std::slice::from_raw_parts(left, FRAME),
                std::slice::from_raw_parts(right, FRAME),
            );
        }
    }
}

fn is_pad(group: usize, groups: usize, id: u16, count: u32) -> bool {
    groups != 0
        && id != u16::MAX
        && u32::from(id) < count
        && groups.checked_add(usize::from(id) * GROUP_SIZE) == Some(group)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_tap_requires_the_complete_known_entry_and_globals() {
        let mut table = SiteTable::parse(ROWS).unwrap();
        let expected = [
            0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xa0, 0, 0, 0, 0x48, 0x8b, 0xb1, 0xb0, 7, 0, 0,
        ];
        let rows = install::rows(&table, &table.image, &[SEAM], NAMES, decode).unwrap();
        one(&rows).unwrap();
        assert_eq!(rows[0], expected);
        assert!(one(&[]).is_err());
        let mut mismatch = expected;
        mismatch[16] ^= 1;
        // SAFETY: the test verifies only the bytes of this stack array.
        assert_eq!(
            unsafe { install::live(mismatch.as_ptr() as usize, [(0, rows[0])], NAMES) },
            Err(NAMES.bytes)
        );
        table.sites[0].fields.remove("manager_rva");
        assert_eq!(decode(&table.sites[0]), Err(NAMES.row));
    }

    #[test]
    fn rejects_unknown_image_before_reading_it() {
        assert_eq!(
            install_checked(0, &ImageIdentity::unknown()),
            Err(NAMES.image)
        );
    }

    #[test]
    fn only_the_live_pad_group_matches() {
        let base = 0x1000;
        let group = base + 3 * GROUP_SIZE;
        assert!(is_pad(group, base, 3, 4));
        assert!(!is_pad(group, base, 3, 3));
        assert!(!is_pad(group, base, 2, 4));
        assert!(!is_pad(group, 0, 0, 1));
        assert!(!is_pad(group, base, u16::MAX, u32::MAX));
        assert!(!is_pad(group, usize::MAX, 2, 3));
    }
}
