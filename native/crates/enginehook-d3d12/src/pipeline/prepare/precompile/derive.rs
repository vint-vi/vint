//! The derived pipelines' stages: the masked variant of every listed base
//! ([`super::super::precreate::derive`]), built where the console
//! containers are.
//!
//! After the container and forms passes, when the store does not
//! mark a derivation by this code (`precreate::derive::current`):
//!
//! 1. One sweep over the containers finds the item of each key a base names:
//!    a graphics base's pixel (its default or forced-`Z_ORDER` form: the
//!    record does not say which, the masked form ignores the force flag),
//!    a mesh base's console sources (default form).
//! 2. Each base's variant, on the workers:
//!    - graphics: the row the last pre-raster stage (from the store) writes
//!      the position at, then the masked pixel at that row, translated
//!      through the container pass's own step ([`Shared::one`], a refusal is
//!      stored the same way); a depth-only base needs neither;
//!    - mesh: the masked pair through the mesh create's own stage build
//!      ([`crate::pipeline::stage::translate::prepare_mesh_stages`]), which answers
//!      the final stage keys.
//!    A limited variant (`crate::pipeline::variant::limited`) goes the same way, with
//!    the mesh stage in its limited form.
//! 3. The records are handed to the walk (`precreate::derive::publish`),
//!    which creates and lists those the list lacks, then marks the
//!    derivation done when it was complete.
//!
//! A base whose container or stage is not found is counted missing (the
//! derivation is incomplete and runs again next boot); a base whose variant
//! the create would refuse is counted under that name and not derived (its
//! base create stops by the same name in play).

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::pipeline::prepare::precreate::derive::{self as rules, Base, Derived};
use crate::pipeline::prepare::precreate::list::{Graphics, Mesh, MeshSource, Record};

/// A base's variant whose last pre-raster stage names no position row.
pub const DERIVE_POSITION_ROW: &str = "precompile-derive-position-row";
/// A mesh variant whose stage build kept a stage without a key.
pub const DERIVE_UNKEYED: &str = "precompile-derive-unkeyed";

/// What the derivation did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeriveReport {
    /// Bases among the listed records.
    pub bases: usize,
    /// Variant records derived.
    pub derived: usize,
    /// Bases whose container or stage was not found.
    pub missing: usize,
    /// Bases whose variant the create refuses (by name in the tally).
    pub refused: usize,
}

/// How many bases of `records` a derivation would look at: none when the
/// store marks a derivation by this code.
pub(super) fn pending(store: &StageStore, records: &[Record]) -> usize {
    if rules::current(store) { 0 } else { rules::bases(records).len() }
}

/// Why one base was not derived.
enum Miss {
    Missing,
    Refused(&'static str),
}

impl Shared<'_> {
    /// Derives the variants of the bases among `records` from `items` (see
    /// the module text), unless the store marks it done. Publishes them for
    /// the walk when there is any base.
    pub(super) fn derive<T, F>(&self, records: &[Record], items: &[T], unpack: &F, workers: usize) -> DeriveReport
    where
        T: Sync,
        F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    {
        if rules::current(self.store) {
            return DeriveReport::default();
        }
        let bases = rules::bases(records);
        if bases.is_empty() {
            return DeriveReport::default();
        }
        let (derived, report) = self.derive_bases(&bases, items, unpack, workers);
        tracing::info!(
            bases = report.bases,
            derived = report.derived,
            missing = report.missing,
            refused = report.refused,
            "pipeline: derived pipelines built for the pre-create walk"
        );
        rules::publish(derived);
        report
    }

    /// [`Self::derive`] of `bases`, answering what it derived.
    pub(super) fn derive_bases<T, F>(&self, bases: &[Base<'_>], items: &[T], unpack: &F, workers: usize) -> (Derived, DeriveReport)
    where
        T: Sync,
        F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    {
        let mut wanted = HashSet::new();
        for base in bases {
            match base {
                Base::Graphics(g) => wanted.extend(g.ps),
                Base::Mesh(_, source) => wanted.extend(std::iter::once(source.mesh).chain(source.pixel)),
            }
        }
        self.progress.begin(Pass::Derived, bases.len());
        let found = if wanted.is_empty() { HashMap::new() } else { self.locate(&wanted, items, unpack, workers) };
        let next = AtomicUsize::new(0);
        let out = Mutex::new((Vec::with_capacity(bases.len()), DeriveReport { bases: bases.len(), ..DeriveReport::default() }));
        self.on_workers(workers, || {
            while self.goes_on() {
                let Some(base) = bases.get(next.fetch_add(1, Ordering::Relaxed)) else { return };
                let derived = match base {
                    Base::Graphics(g) => self.graphics(g, &found, items, unpack),
                    Base::Mesh(m, source) => mesh(m, *source, &found, items, unpack),
                };
                self.progress.settle(Pass::Derived);
                let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
                match derived {
                    Ok(record) => {
                        count!(PRECOMPILE_DERIVED);
                        out.1.derived += 1;
                        out.0.push(record);
                    }
                    Err(Miss::Missing) => {
                        count!(PRECOMPILE_DERIVE_MISSING);
                        out.1.missing += 1;
                    }
                    Err(Miss::Refused(name)) => {
                        out.1.refused += 1;
                        drop(out);
                        self.refuse(name);
                    }
                }
            }
        });
        let (records, report) = out.into_inner().unwrap_or_else(PoisonError::into_inner);
        (Derived { records, complete: report.missing == 0 }, report)
    }

    /// The item of each key in `wanted`, by the default and the forced
    /// `Z_ORDER` key of every container.
    fn locate<T, F>(&self, wanted: &HashSet<StageKey>, items: &[T], unpack: &F, workers: usize) -> HashMap<StageKey, usize>
    where
        T: Sync,
        F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    {
        let next = AtomicUsize::new(0);
        let found = Mutex::new(HashMap::with_capacity(wanted.len()));
        self.on_workers(workers, || {
            while self.goes_on() {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(index) else { return };
                let Some(container) = unpack(item) else { continue };
                for key in [PixelForm::PLAIN, forms::FORCED].map(|form| stage_key::stage_key(&container, form)) {
                    if wanted.contains(&key) {
                        found.lock().unwrap_or_else(PoisonError::into_inner).entry(key).or_insert(index);
                    }
                }
            }
        });
        found.into_inner().unwrap_or_else(PoisonError::into_inner)
    }

    /// The variant record of the graphics base `g`.
    fn graphics<T, F>(&self, g: &Graphics, found: &HashMap<StageKey, usize>, items: &[T], unpack: &F) -> std::result::Result<Record, Miss>
    where
        F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>>,
    {
        // A depth-only pass: the walk builds the host depth pixel.
        let Some(pixel) = g.ps else { return Ok(Record::Graphics(Box::new(rules::masked_graphics(g, None)))) };
        let last = rules::last_pre_raster(g).ok_or(Miss::Refused(DERIVE_POSITION_ROW))?;
        // The variant create reads the stored stage as is (`masked::resolve`).
        let stage = stages::stored_stage(Some(self.store), &last).ok_or(Miss::Missing)?;
        let row = crate::dxbc::output_position_row(&stage.dxil).ok_or(Miss::Refused(DERIVE_POSITION_ROW))?;
        let container = found.get(&pixel).and_then(|&at| items.get(at)).and_then(unpack).ok_or(Miss::Missing)?;
        let form = forms::masked(Some(row), crate::pipeline::variant::masked::mask_early(true, &g.depth));
        let key = stage_key::stage_key(&container, form);
        match self.one(&container, key, translator::form(ShaderStage::Pixel, form), usize::MAX) {
            Outcome::Refused(name) | Outcome::PresentRefused(name) => Err(Miss::Refused(name)),
            Outcome::Translated | Outcome::Present | Outcome::Duplicate => {
                Ok(Record::Graphics(Box::new(rules::masked_graphics(g, Some(key)))))
            }
        }
    }
}

/// The variant record of the mesh base `m` with the variant's `source`.
fn mesh<T, F>(
    m: &Mesh,
    source: MeshSource,
    found: &HashMap<StageKey, usize>,
    items: &[T],
    unpack: &F,
) -> std::result::Result<Record, Miss>
where
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>>,
{
    let container = |key: &StageKey| found.get(key).and_then(|&at| items.get(at)).and_then(unpack);
    let ms = container(&source.mesh).ok_or(Miss::Missing)?;
    let ps = match &source.pixel {
        Some(key) => Some(container(key).ok_or(Miss::Missing)?),
        None => None,
    };
    let keys = match crate::pipeline::stage::translate::prepare_mesh_stages(&ms, ps.as_deref(), source.pixel_form()) {
        Ok(keys) => keys,
        Err(Error::Unsupported { shape, .. }) => return Err(Miss::Refused(shape)),
        Err(_) => return Err(Miss::Refused("mesh-precompile-failed")),
    };
    rules::variant_mesh(m, source, keys).map(|mesh| Record::Mesh(Box::new(mesh))).ok_or(Miss::Refused(DERIVE_UNKEYED))
}
