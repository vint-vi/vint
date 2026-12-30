//! Site rows and installation of the DirectStorage seams: every row is
//! verified against the loaded image first, then the calls are redirected; a
//! patch that fails puts back what was written. No partial install.
//!
//! Form `call-redirect` only. Field `target_rva` names the function the call
//! reaches and must equal the target decoded from its bytes; `role = factory`
//! on the factory row, `destination = cpu | texture` and
//! `entry = submit | device-read | header-read | page-read` on read rows
//! (`device-read`, `header-read` and `page-read` only with `cpu`).

use enginehook_contract::refusal::Refusal;
pub use enginehook_seam::call_target;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, patch};

use crate::dstorage::{SEAM_FACTORY, SEAM_READ};
use super::hooks::{factory_get, read_cpu, read_cpu_device, read_cpu_header, read_cpu_pages, read_texture, set_device_read, set_header_read, set_page_read, set_submit};

const ROWS: &str = include_str!("../../../sites/dstorage.toml");

const BAD_TABLE: Refusal = Refusal::new("dstorage-site-table");
const BAD_IMAGE: Refusal = Refusal::new("dstorage-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("dstorage-site-row");
const BAD_BYTES: Refusal = Refusal::new("dstorage-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("dstorage-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Factory,
    Cpu,
    /// A `cpu` row whose call reaches the streaming device's locked
    /// page-list read (`entry = device-read`), not the submit.
    CpuDevice,
    /// A `cpu` row whose call reaches the streaming device's locked 16-byte
    /// header read (`entry = header-read`).
    CpuHeader,
    /// A `cpu` row whose call reaches the streamer batch's page-list read
    /// (`entry = page-read`).
    CpuPages,
    Texture,
}

pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub target_rva: usize,
    pub role: Role,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let field = |key: &str| entry.fields.get(key);
    if field("form").and_then(|f| f.as_str()) != Some("call-redirect") {
        return Err(BAD_ROW);
    }
    let target_rva = field("target_rva")
        .and_then(|f| f.as_int())
        .and_then(|v| usize::try_from(v).ok())
        .ok_or(BAD_ROW)?;
    let text = |key: &str| field(key).and_then(|f| f.as_str());
    let role = match (entry.seam.as_str(), text("role"), text("destination"), text("entry")) {
        (SEAM_FACTORY, Some("factory"), None, None) => Role::Factory,
        (SEAM_READ, None, Some("cpu"), Some("submit")) => Role::Cpu,
        (SEAM_READ, None, Some("cpu"), Some("device-read")) => Role::CpuDevice,
        (SEAM_READ, None, Some("cpu"), Some("header-read")) => Role::CpuHeader,
        (SEAM_READ, None, Some("cpu"), Some("page-read")) => Role::CpuPages,
        (SEAM_READ, None, Some("texture"), Some("submit")) => Role::Texture,
        _ => return Err(BAD_ROW),
    };
    if entry.bytes.len() != 5 || call_target(rva, &entry.bytes) != Some(target_rva) {
        return Err(BAD_ROW);
    }
    Ok(Row { rva, bytes: &entry.bytes, target_rva, role })
}

/// The entry function a read row reaches: submit, device read, header read
/// or page-list read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Submit,
    Device,
    Header,
    Pages,
}

fn entry_of(role: Role) -> Option<Entry> {
    match role {
        Role::Factory => None,
        Role::CpuDevice => Some(Entry::Device),
        Role::CpuHeader => Some(Entry::Header),
        Role::CpuPages => Some(Entry::Pages),
        Role::Cpu | Role::Texture => Some(Entry::Submit),
    }
}

/// The one function every row of `entry` reaches, `None` when the rows
/// disagree or there is none.
fn same(rows: &[Row<'_>], entry: Entry) -> Option<usize> {
    let mut reads = rows.iter().filter(|row| entry_of(row.role) == Some(entry));
    let first = reads.next()?.target_rva;
    reads.all(|row| row.target_rva == first).then_some(first)
}

/// One factory row; every row of one entry kind reaches the same function;
/// the four kinds are present and reach four different functions.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let factories = rows.iter().filter(|row| row.role == Role::Factory).count();
    let entries = [Entry::Submit, Entry::Device, Entry::Header, Entry::Pages].map(|entry| same(rows, entry));
    let [Some(a), Some(b), Some(c), Some(d)] = entries else { return Err(BAD_ROW) };
    let distinct = a != b && a != c && a != d && b != c && b != d && c != d;
    if factories == 1 && distinct { Ok(()) } else { Err(BAD_ROW) }
}

/// The function the rows of one entry kind reach (after [`shape`]).
fn target(rows: &[Row<'_>], entry: Entry) -> Result<usize, Refusal> {
    same(rows, entry).ok_or(BAD_ROW)
}

fn hook(role: Role) -> usize {
    match role {
        Role::Factory => factory_get as *const () as usize,
        Role::Cpu => read_cpu as *const () as usize,
        Role::CpuDevice => read_cpu_device as *const () as usize,
        Role::CpuHeader => read_cpu_header as *const () as usize,
        Role::CpuPages => read_cpu_pages as *const () as usize,
        Role::Texture => read_texture as *const () as usize,
    }
}

/// Installs the seams on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)?;
    // The decode pool exists before the title's first read.
    let workers = super::decode_pool::start()?;
    tracing::info!(workers, "dstorage decode pool started");
    // The load-stalled stop names the requests and statuses still owed.
    super::inflight::register_pending();
    // The streamed-texture drain answers ride on the same reads: installed
    // with them, all rows or a refusal (the host stops by name).
    crate::dstorage::textures::sites::install(image_base, observed, super::hooks::submit_address())
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM_FACTORY, SEAM_READ], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    set_submit(image_base + target(&rows, Entry::Submit)?);
    set_device_read(image_base + target(&rows, Entry::Device)?);
    set_header_read(image_base + target(&rows, Entry::Header)?);
    set_page_read(image_base + target(&rows, Entry::Pages)?);
    let mut done: Vec<(usize, &[u8])> = Vec::with_capacity(rows.len());
    for row in &rows {
        let at = image_base + row.rva;
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        if unsafe { call_site(at, old, hook(row.role)) }.is_err() {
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
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("dstorage", BAD_TABLE);
    };
    crate::audit::run(
        "dstorage",
        &table,
        image,
        observed,
        &[SEAM_FACTORY, SEAM_READ],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        shape,
    )
}
