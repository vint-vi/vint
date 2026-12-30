//! Site rows of seam `content/texture-stream` (`sites/texture-stream.toml`):
//! decode, install and offline audit.
//!
//! Six `call-redirect` rows (slot construct, its view, downgrade readiness,
//! block completion, finalise, the flush's clamp view) are patched together
//! or not at all; the `fact` rows
//! patch nothing and carry the engine addresses the native block completion
//! reads or calls, decoded once from each instruction's rip-relative
//! displacement and checked against `target_rva`.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, patch};

use crate::dstorage::title::install::call_target;
use super::engine::{self, Facts};
use super::{block, slot};

/// Seam of the streamed-texture drain decisions.
pub const SEAM_STREAM: &str = "content/texture-stream";

const ROWS: &str = include_str!("../../../sites/texture-stream.toml");

const BAD_TABLE: Refusal = Refusal::new("texture-stream-site-table");
const BAD_IMAGE: Refusal = Refusal::new("texture-stream-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("texture-stream-site-row");
const BAD_BYTES: Refusal = Refusal::new("texture-stream-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("texture-stream-patch-failed");
const SUBMIT_UNRESOLVED: Refusal = Refusal::new("texture-stream-submit-unresolved");
const INSTALLED_TWICE: Refusal = Refusal::new("texture-stream-installed-twice");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The engine decision a patched row belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The slot construct's call.
    SlotCreate,
    /// The slot addref's construct call: the slot's first texture is known.
    SlotConstruct,
    /// The drain's downgrade readiness test.
    Ready,
    /// The drain's block completion.
    Block,
    /// The retire's finalise.
    Finalise,
    /// The flush's downgrade clamp view.
    FlushView,
}

/// An engine address a `fact` row carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fact {
    LayoutTable,
    SlotTable,
    PendingHead,
    DoneHead,
    DoneTail,
    Release,
    BatchSeq,
    FileOffset,
    StreamSource,
    DescriptorInit,
    /// The engine's deferred release of a record's resource.
    ResourceReplace,
    /// The locks of the page records, from the last release of a slot.
    PageLocks,
    LockAcquire,
    LockRelease,
}

pub const ROLES: [Role; 6] = [Role::SlotCreate, Role::SlotConstruct, Role::Ready, Role::Block, Role::Finalise, Role::FlushView];
pub const FACTS: [Fact; 14] = [
    Fact::LayoutTable,
    Fact::SlotTable,
    Fact::PendingHead,
    Fact::DoneHead,
    Fact::DoneTail,
    Fact::Release,
    Fact::BatchSeq,
    Fact::FileOffset,
    Fact::StreamSource,
    Fact::DescriptorInit,
    Fact::ResourceReplace,
    Fact::PageLocks,
    Fact::LockAcquire,
    Fact::LockRelease,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Patch(Role),
    Fact(Fact),
}

#[derive(Clone)]
pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub target_rva: usize,
    pub kind: Kind,
}

/// The address a rip-relative displacement at `disp_at` names.
fn rip_target(rva: usize, bytes: &[u8], disp_at: usize) -> Option<usize> {
    let disp: [u8; 4] = bytes.get(disp_at..disp_at + 4)?.try_into().ok()?;
    usize::try_from(rva as i64 + bytes.len() as i64 + i64::from(i32::from_le_bytes(disp))).ok()
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let text = |key: &str| entry.fields.get(key).and_then(|f| f.as_str());
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok());
    if entry.seam != SEAM_STREAM {
        return Err(BAD_ROW);
    }
    let target_rva = int("target_rva").ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let (kind, decoded) = match text("form") {
        Some("call-redirect") => {
            let role = match text("role") {
                Some("slot-create") => Role::SlotCreate,
                Some("slot-construct") => Role::SlotConstruct,
                Some("ready") => Role::Ready,
                Some("block") => Role::Block,
                Some("finalise") => Role::Finalise,
                Some("flush-view") => Role::FlushView,
                _ => return Err(BAD_ROW),
            };
            if bytes.len() != 5 {
                return Err(BAD_ROW);
            }
            (Kind::Patch(role), call_target(rva, bytes))
        }
        Some("fact") => {
            let fact = match text("fact") {
                Some("layout-table") => Fact::LayoutTable,
                Some("slot-table") => Fact::SlotTable,
                Some("pending-head") => Fact::PendingHead,
                Some("done-head") => Fact::DoneHead,
                Some("done-tail") => Fact::DoneTail,
                Some("release") => Fact::Release,
                Some("batch-seq") => Fact::BatchSeq,
                Some("file-offset") => Fact::FileOffset,
                Some("stream-source") => Fact::StreamSource,
                Some("descriptor-init") => Fact::DescriptorInit,
                Some("resource-replace") => Fact::ResourceReplace,
                Some("page-locks") => Fact::PageLocks,
                Some("lock-acquire") => Fact::LockAcquire,
                Some("lock-release") => Fact::LockRelease,
                _ => return Err(BAD_ROW),
            };
            let disp_at = int("disp_at").ok_or(BAD_ROW)?;
            (Kind::Fact(fact), rip_target(rva, bytes, disp_at))
        }
        _ => return Err(BAD_ROW),
    };
    if decoded != Some(target_rva) {
        return Err(BAD_ROW);
    }
    Ok(Row { rva, bytes, target_rva, kind })
}

/// Exactly one row per role and per fact: a missing decision or fact is a
/// missing seam.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let once = |kind: Kind| rows.iter().filter(|row| row.kind == kind).count() == 1;
    let complete = rows.len() == ROLES.len() + FACTS.len()
        && ROLES.iter().all(|&role| once(Kind::Patch(role)))
        && FACTS.iter().all(|&fact| once(Kind::Fact(fact)));
    if complete { Ok(()) } else { Err(BAD_ROW) }
}

/// The engine addresses of the fact rows plus the hook targets, at `image_base`.
pub fn facts(rows: &[Row<'_>], image_base: usize, submit: usize) -> Result<Facts, Refusal> {
    let at = |kind: Kind| {
        rows.iter().find(|row| row.kind == kind).map(|row| image_base + row.target_rva).ok_or(BAD_ROW)
    };
    Ok(Facts {
        layout_table: at(Kind::Fact(Fact::LayoutTable))?,
        slot_table: at(Kind::Fact(Fact::SlotTable))?,
        pending_head: at(Kind::Fact(Fact::PendingHead))?,
        done_head: at(Kind::Fact(Fact::DoneHead))?,
        done_tail: at(Kind::Fact(Fact::DoneTail))?,
        release: at(Kind::Fact(Fact::Release))?,
        batch_seq: at(Kind::Fact(Fact::BatchSeq))?,
        file_offset: at(Kind::Fact(Fact::FileOffset))?,
        stream_source: at(Kind::Fact(Fact::StreamSource))?,
        texture_update: at(Kind::Patch(Role::SlotCreate))?,
        slot_construct: at(Kind::Patch(Role::SlotConstruct))?,
        submit,
        descriptor_init: at(Kind::Fact(Fact::DescriptorInit))?,
        resource_replace: at(Kind::Fact(Fact::ResourceReplace))?,
        page_locks: at(Kind::Fact(Fact::PageLocks))?,
        lock_acquire: at(Kind::Fact(Fact::LockAcquire))?,
        lock_release: at(Kind::Fact(Fact::LockRelease))?,
    })
}

fn hook(role: Role) -> usize {
    match role {
        Role::SlotCreate => slot::slot_view as *const () as usize,
        Role::SlotConstruct => slot::slot_construct as *const () as usize,
        Role::Ready => engine::ready as *const () as usize,
        Role::Block => block::block as *const () as usize,
        Role::Finalise => super::finalise::finalise as *const () as usize,
        Role::FlushView => super::slot_view::flush_view as *const () as usize,
    }
}

/// The compiled-in table.
pub fn table() -> Result<SiteTable, Refusal> {
    SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)
}

/// Installs the whole set on the image at `image_base`; `submit` is the
/// engine's function, decoded by the dstorage rows.
pub fn install(image_base: usize, observed: &ImageIdentity, submit: usize) -> Result<(), Refusal> {
    install_table(&table()?, image_base, observed, submit)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, submit: usize) -> Result<(), Refusal> {
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    if submit == 0 {
        return Err(SUBMIT_UNRESOLVED);
    }
    let rows: Vec<Row<'_>> = table.by_seam(SEAM_STREAM).map(decode).collect::<Result<_, _>>()?;
    if rows.len() != table.sites.len() {
        return Err(BAD_ROW);
    }
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    if !engine::set_facts(facts(&rows, image_base, submit)?) {
        return Err(INSTALLED_TWICE);
    }
    let mut done: Vec<(usize, &[u8])> = Vec::with_capacity(ROLES.len());
    for row in &rows {
        let Kind::Patch(role) = row.kind else { continue };
        let at = image_base + row.rva;
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not started.
        if unsafe { call_site(at, old, hook(role)) }.is_err() {
            for &(at, old) in done.iter().rev() {
                // SAFETY: the bytes this function wrote, put back.
                let now = unsafe { std::slice::from_raw_parts(at as *const u8, old.len()) }.to_vec();
                // SAFETY: puts back the five bytes written above, before the title has started.
                let _ = unsafe { patch(at, &now, old) };
            }
            return Err(PATCH_FAILED);
        }
        done.push((at, row.bytes));
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = table() else {
        return crate::audit::Audit::refused("texture-stream", BAD_TABLE);
    };
    crate::audit::run(
        "texture-stream",
        &table,
        image,
        observed,
        &[SEAM_STREAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), matches!(row.kind, Kind::Patch(_))),
        shape,
    )
}

#[cfg(test)]
#[path = "tests_sites.rs"]
mod tests;
