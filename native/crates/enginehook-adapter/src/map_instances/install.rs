//! Site rows and installation of the instance list's refresh.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target, detour};

use super::{
    DRAW, FLAG_STANDS, FLAG_STOOD_FOR, LIST_PARTS, LIST_PLACES, MARK, OBJECT, OBJECT_FLAGS, OBJECT_LIST, POOL, SEAM, SHIFT, draw, mark, shift,
};

pub(super) const ROWS: &str = include_str!("../../sites/map-instances.toml");

const BAD_TABLE: Refusal = Refusal::new("map-instances-site-table");
const BAD_IMAGE: Refusal = Refusal::new("map-instances-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("map-instances-site-row");
const BAD_BYTES: Refusal = Refusal::new("map-instances-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("map-instances-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `mov r8, [rip+d32]`: the mark's first instruction, naming the pool.
const POOL_LOAD: [u8; 3] = [0x4C, 0x8B, 0x05];
/// `mov rax, [rcx+80h]`: the shift's first instruction, its object's parent.
const PARENT_LOAD: [u8; 7] = [0x48, 0x8B, 0x81, 0x80, 0, 0, 0];
/// The shift's conditions, one instruction each: where it stands in the row,
/// its opcode, the field it reads and the bit it tests. They are the fields
/// `shifted` reads.
const CONDITIONS: [(usize, &[u8], usize, Option<u8>); 5] = [
    (0x00, &[0xF6, 0x81], OBJECT_FLAGS, Some(FLAG_STANDS)),          // test byte [rcx+94h], 1
    (0x09, &[0xF6, 0x80], OBJECT_FLAGS, Some(FLAG_STOOD_FOR)),       // test byte [rax+94h], 2
    (0x12, &[0x48, 0x8B, 0x89], OBJECT_LIST, None),                  // mov rcx, [rcx+110h]
    (0x19, &[0x44, 0x0F, 0xB7, 0x89], LIST_PARTS, None),             // movzx r9d, word [rcx+88h]
    (0x26, &[0x48, 0x8B, 0x89], LIST_PLACES, None),                  // mov rcx, [rcx+80h]
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Entry of the title's mark; the target is the pool pointer.
    Mark,
    /// Entry of the hide shift.
    Shift,
    /// The conditions under which the shift changes a list. Compared only.
    Conditions,
    /// The call that builds a node's fire draw data.
    Draw,
    /// The handle lookup that function calls first. Compared only.
    Object,
}

const FORMS: [(&str, Form); 5] = [
    ("mark", Form::Mark),
    ("shift", Form::Shift),
    ("shift-conditions", Form::Conditions),
    ("draw-call", Form::Draw),
    ("object-call", Form::Object),
];

impl Form {
    /// The row's bytes are only compared.
    fn compared_only(self) -> bool {
        matches!(self, Form::Conditions | Form::Object)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
    /// What the bytes name: the pool pointer or the called function (0: none).
    pub target: usize,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let name = entry.fields.get("form").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
    let (_, form) = *FORMS.iter().find(|(form, _)| *form == name).ok_or(BAD_ROW)?;
    let named = match form {
        Form::Mark => {
            let disp = bytes.strip_prefix(&POOL_LOAD).and_then(|d| <[u8; 4]>::try_from(d).ok()).ok_or(BAD_ROW)?;
            usize::try_from((rva + bytes.len()) as i64 + i64::from(i32::from_le_bytes(disp))).ok()
        }
        Form::Shift => (bytes == PARENT_LOAD).then_some(0),
        Form::Conditions => CONDITIONS.iter().all(|c| reads(bytes, *c)).then_some(0),
        Form::Draw | Form::Object => call_target(rva, bytes),
    };
    let target = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    if named != Some(target) {
        return Err(BAD_ROW);
    }
    Ok(Row { form, rva, bytes, target })
}

/// The instruction at `at` is `opcode` on the field `field`, with `bit`.
fn reads(bytes: &[u8], (at, opcode, field, bit): (usize, &[u8], usize, Option<u8>)) -> bool {
    let rest = bytes.get(at..).and_then(|b| b.strip_prefix(opcode)).and_then(|b| b.strip_prefix(&(field as u32).to_le_bytes()));
    rest.is_some_and(|rest| bit.is_none_or(|bit| rest.first() == Some(&bit)))
}

/// One row of each form.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let once = FORMS.iter().all(|(_, form)| rows.iter().filter(|r| r.form == *form).count() == 1);
    if once { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // Targets first: a hook never finds one unset.
    for row in &rows {
        match row.form {
            Form::Mark => POOL.store(image_base + row.target, Ordering::Release),
            Form::Draw => DRAW.store(image_base + row.target, Ordering::Release),
            Form::Object => OBJECT.store(image_base + row.target, Ordering::Release),
            Form::Shift | Form::Conditions => {}
        }
    }
    for row in &rows {
        let at = image_base + row.rva;
        // SAFETY: bytes just compared with the image, whole instructions no
        // branch enters; the title has not started (the patch writer refuses
        // otherwise).
        let written = unsafe {
            match row.form {
                Form::Mark => detour(at, row.bytes, &[POOL_LOAD.len()], mark as *const () as usize, &MARK),
                Form::Shift => detour(at, row.bytes, &[], shift as *const () as usize, &SHIFT),
                Form::Draw => call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, draw as *const () as usize),
                Form::Conditions | Form::Object => Ok(()),
            }
        };
        written.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("map-instances", BAD_TABLE);
    };
    crate::audit::run(
        "map-instances",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), !row.form.compared_only()),
        shape,
    )
}
