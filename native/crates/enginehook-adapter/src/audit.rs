//! Offline site audit: the installers' own checks (table, image identity, row
//! decode, contract shape, bytes at each site) run over a read-only buffer of
//! the mapped title image. Nothing is patched and nothing executes.
//!
//! Each seam module exposes `audit(image, observed)` next to its `install`;
//! both call the same `decode` and shape functions, so the audit cannot
//! drift from the installer. This module owns the shared walk and the report.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

/// The verdict of one row.
#[derive(Debug, Clone)]
pub struct AuditRow {
    pub seam: String,
    pub name: String,
    pub rva: usize,
    pub len: usize,
    /// Whether the installer writes this row's bytes (some rows only carry a
    /// fact the hooks read).
    pub patches: bool,
    pub verdict: Result<(), Refusal>,
}

/// The verdict of one module's table.
#[derive(Debug, Clone)]
pub struct Audit {
    pub module: &'static str,
    /// Table, image identity, row count and contract shape.
    pub whole: Result<(), Refusal>,
    pub rows: Vec<AuditRow>,
}

impl Audit {
    /// A module whose table does not even parse.
    pub fn refused(module: &'static str, refusal: Refusal) -> Self {
        Audit {
            module,
            whole: Err(refusal),
            rows: Vec::new(),
        }
    }

    /// Whether the installer would accept this table on this image.
    pub fn accepted(&self) -> bool {
        self.whole.is_ok() && self.rows.iter().all(|row| row.verdict.is_ok())
    }
}

/// The refusals a module's installer names: the installer's own.
pub use enginehook_seam::install::Names;

/// Walks the rows of `seams` in `table` the way an installer does.
pub fn run<'t, R>(
    module: &'static str,
    table: &'t SiteTable,
    image: &[u8],
    observed: &ImageIdentity,
    seams: &[&str],
    names: Names,
    decode: impl Fn(&'t SiteEntry) -> Result<R, Refusal>,
    span: impl Fn(&R) -> (usize, usize, bool),
    shape: impl Fn(&[R]) -> Result<(), Refusal>,
) -> Audit {
    let mut whole = table.verify_image(observed).map_err(|_| names.image);
    let entries: Vec<&SiteEntry> = seams
        .iter()
        .flat_map(|seam| table.sites.iter().filter(move |site| site.seam == *seam))
        .collect();
    if whole.is_ok() && entries.len() != table.sites.len() {
        whole = Err(names.row);
    }
    let mut rows = Vec::with_capacity(entries.len());
    let mut decoded = Vec::with_capacity(entries.len());
    let mut all_decoded = true;
    for entry in entries {
        let mut row = AuditRow {
            seam: entry.seam.clone(),
            name: entry.name.clone(),
            rva: entry
                .rva
                .and_then(|rva| usize::try_from(rva).ok())
                .unwrap_or(0),
            len: entry.bytes.len(),
            patches: true,
            verdict: Ok(()),
        };
        match decode(entry) {
            Ok(value) => {
                let (rva, len, patches) = span(&value);
                row.rva = rva;
                row.len = len;
                row.patches = patches;
                let live = rva.checked_add(len).and_then(|end| image.get(rva..end));
                if live != Some(&entry.bytes[..]) {
                    row.verdict = Err(names.bytes);
                }
                decoded.push(value);
            }
            Err(refusal) => {
                row.verdict = Err(refusal);
                all_decoded = false;
            }
        }
        rows.push(row);
    }
    // Rows of the table no installer claims: the whole table is refused (as
    // the installers do), but their digest and bytes are still reported.
    for entry in table
        .sites
        .iter()
        .filter(|site| !seams.contains(&site.seam.as_str()))
    {
        let rva = entry
            .rva
            .and_then(|rva| usize::try_from(rva).ok())
            .unwrap_or(0);
        let live = rva
            .checked_add(entry.bytes.len())
            .and_then(|end| image.get(rva..end));
        let verdict = if entry.verify().is_err() {
            Err(names.row)
        } else if live != Some(&entry.bytes[..]) {
            Err(names.bytes)
        } else {
            Ok(())
        };
        rows.push(AuditRow {
            seam: format!("{} (unclaimed)", entry.seam),
            name: entry.name.clone(),
            rva,
            len: entry.bytes.len(),
            patches: false,
            verdict,
        });
    }
    if whole.is_ok() && all_decoded {
        whole = shape(&decoded);
    }
    Audit {
        module,
        whole,
        rows,
    }
}

/// Every module's audit, in boot order; the measuring build's own rows last.
/// The frame begin carries no sites.
#[cfg(windows)]
pub fn audit_all(image: &[u8], observed: &ImageIdentity) -> Vec<Audit> {
    let audits = vec![
        crate::cpu_heaps::audit(image, observed),
        crate::cpu_alloc_sites::audit(image, observed),
        crate::streamed_chunks::audit(image, observed),
        crate::no_pool::audit(image, observed),
        crate::pacing::audit(image, observed),
        crate::frame_start::audit(image, observed),
        crate::frame_marks::audit(image, observed),
        crate::loading_screens::audit(image, observed),
        crate::output_size::audit(image, observed),
        crate::fsr4::audit(image, observed),
        crate::upscaler::audit(image, observed),
        crate::file_handles::audit(image, observed),
        crate::job_workers::audit(image, observed),
        crate::job_wake::audit(image, observed),
        crate::write_back::audit(image, observed),
        crate::batch_list_fill::audit(image, observed),
        crate::early_submit::audit(image, observed),
        crate::group_ahead::audit(image, observed),
        #[cfg(target_arch = "x86_64")]
        crate::occlusion_raster::audit(image, observed),
        crate::recorder_priority::audit(image, observed),
        crate::first_list::audit(image, observed),
        crate::wide_clear::audit(image, observed),
        crate::pipeline_jobs::audit(image, observed),
        crate::device::audit(image, observed),
        crate::buffer::audit(image, observed),
        crate::bvh_memory::audit(image, observed),
        crate::xdxr::audit(image, observed),
        crate::packed_bvh::audit(image, observed),
        crate::geometry_reads::audit(image, observed),
        crate::texture::audit(image, observed),
        crate::texture::lock_audit(image, observed),
        crate::texture::views::audit(image, observed),
        crate::depth_copy::audit(image, observed),
        crate::descriptors::audit(image, observed),
        crate::title_capacity::audit(image, observed),
        crate::root_srv::audit(image, observed),
        crate::dstorage::audit(image, observed),
        crate::dstorage::textures::sites::audit(image, observed),
        crate::pipeline_order::audit(image, observed),
        crate::pipeline_deferred::audit(image, observed),
        crate::interface_requests::audit(image, observed),
        crate::indirect_mesh::audit(image, observed),
        crate::map_instances::audit(image, observed),
        crate::water_queue::audit(image, observed),
        crate::sound_commands::audit(image, observed),
        crate::sound_flags::audit(image, observed),
        crate::title_settings::audit(image, observed),
        crate::texture_detail::audit(image, observed),
        crate::profile_override::audit(image, observed),
        crate::title_controls::audit(image, observed),
        crate::title_graphics_tab::audit(image, observed),
        crate::prompt_icons::audit(image, observed),
        crate::first_person::audit(image, observed),
        crate::pad_effects::audit(image, observed),
        crate::pad_haptics::audit(image, observed),
        crate::photo_delete::audit(image, observed),
        crate::screen_effects::audit(image, observed),
        crate::title_fixes::audit(image, observed),
        crate::script_fixes::audit(image, observed),
        crate::script_fixes::time::audit(image, observed),
        crate::mod_files::audit(image, observed),
        crate::benchmark::audit(image, observed),
        crate::rt_gather::audit(image, observed),
    ];
    #[cfg(feature = "telemetry")]
    let audits = [audits, vec![crate::cull_count::audit(image, observed), crate::effect_placement::audit(image, observed), crate::shadow_lights::audit(image, observed), crate::record_phases::audit(image, observed), crate::thread_roles::audit(image, observed), crate::title_counts::audit(image, observed)]].concat();
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    let audits = [audits, vec![crate::mesh_bounds::audit(image, observed)]].concat();
    audits
}

/// Pairs of patching rows whose byte ranges overlap: `(a, b)` as
/// `module/name`.
pub fn overlaps(audits: &[Audit]) -> Vec<(String, String)> {
    let mut spans: Vec<(usize, usize, String)> = audits
        .iter()
        .flat_map(|audit| {
            audit.rows.iter().filter(|row| row.patches).map(move |row| {
                (
                    row.rva,
                    row.rva.saturating_add(row.len),
                    format!("{}/{}", audit.module, row.name),
                )
            })
        })
        .collect();
    spans.sort();
    let mut found = Vec::new();
    for (index, (_, end, name)) in spans.iter().enumerate() {
        for (start, _, other) in &spans[index + 1..] {
            if start >= end {
                break;
            }
            found.push((name.clone(), other.clone()));
        }
    }
    found
}
