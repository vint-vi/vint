//! The programs a screen effect is drawn by, prepared without the effects the
//! settings leave out ([`stage_key::leave_out`]).
//!
//! The container pass prepares every program whole, whatever the settings are.
//! This pass comes after it and before the pipelines:
//!
//! 1. The title's programs are asked once which effects each can leave out
//!    ([`find_effect_programs`]) and the few that can are kept, container
//!    included, in [`FILE`] beside the cache's folders. While every effect is
//!    on and there is no such file, nothing here runs.
//! 2. [`leave_out_effects`] settles what this process leaves out. From here on
//!    the stage key of such a program is the one of its changed form, for the
//!    pre-create list too, whose records keep source keys.
//! 3. The changed forms the store lacks are translated
//!    ([`precompile_effects`]): the default form of each program and every
//!    listed or derived pixel form of it. Nothing else is looked at.
//! 4. The listed pipelines made of them are made before the title starts: the
//!    note of the finished preparation names the effects left out, so a change
//!    prepares again ([`super::super::preparation`]), and the driver's cache
//!    answers for what the change left alone.
//!
//! The forms made before stay in the store and in the driver's cache, so an effect
//! put back finds its programs and pipelines there. [`DONE`] in the store's
//! folder names what the last pass covered: a start with the same settings and
//! the same list does nothing.

use enginehook_decompiler::effects::{self, Effects};
use enginehook_cache::{Sealed, read_sealed, write_sealed};

use super::super::precreate::{self, derive};
use super::*;

/// The programs and their containers, beside the cache's folders.
const FILE: &str = "screen-effect-programs";
/// The layout of [`FILE`], part of its tag with the translator's build (whose
/// matchers chose the programs).
const LAYOUT: &str = "strips-length-container/1";
/// The note of the last pass, in the shader store.
const DONE: &str = "screen-effects";

/// A program of the title that draws a screen effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectProgram {
    /// What can be left out of it.
    pub strips: Effects,
    pub container: Vec<u8>,
}

fn io() -> Error {
    refused("pipeline-cache-io")
}

fn tag(stamp: &str) -> u64 {
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    h.update(LAYOUT.as_bytes());
    h.update(env!("ENGINEHOOK_TRANSLATOR_SOURCE_HASH").as_bytes());
    h.update(stamp.as_bytes());
    h.digest()
}

fn encode(programs: &[EffectProgram]) -> Vec<u8> {
    let mut out = (programs.len() as u32).to_le_bytes().to_vec();
    for program in programs {
        out.push(program.strips.bits());
        out.extend_from_slice(&(program.container.len() as u32).to_le_bytes());
        out.extend_from_slice(&program.container);
    }
    out
}

fn decode(bytes: &[u8]) -> Option<Vec<EffectProgram>> {
    let (count, mut rest) = bytes.split_first_chunk::<4>()?;
    let mut programs = Vec::new();
    for _ in 0..u32::from_le_bytes(*count) {
        let (bits, tail) = rest.split_first()?;
        let (len, tail) = tail.split_first_chunk::<4>()?;
        let (container, tail) = tail.split_at_checked(u32::from_le_bytes(*len) as usize)?;
        programs.push(EffectProgram { strips: Effects::from_bits(*bits), container: container.to_vec() });
        rest = tail;
    }
    rest.is_empty().then_some(programs)
}

/// The programs an earlier start found under `root` in the title's files that
/// `stamp` names; `None` when none looked.
pub fn effect_programs(root: &Path, stamp: &str) -> Result<Option<Vec<EffectProgram>>> {
    Ok(match read_sealed(&root.join(FILE), tag(stamp)).map_err(|_| io())? {
        Sealed::Payload(bytes) => decode(&bytes),
        _ => None,
    })
}

/// Finds the programs among `items` and keeps them for [`effect_programs`].
/// `size` and `unpack` as [`precompile_stages`].
pub fn find_effect_programs<T, F, S>(root: &Path, stamp: &str, items: &[T], size: S, unpack: F, workers: usize, watch: Watch<'_>) -> Result<Vec<EffectProgram>>
where
    T: Sync,
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    S: Fn(&T) -> usize,
{
    let store = disk::shader_store(root)?;
    let programs = find(store, items, size, &unpack, workers, watch)?;
    if programs.is_empty() {
        tracing::warn!(refusal = "screen-effect-programs-not-found", "pipeline: no program of this title draws a screen effect in a known shape: the settings remove none");
    }
    write_sealed(&root.join(FILE), tag(stamp), &encode(&programs)).map_err(|_| io())?;
    Ok(programs)
}

fn find<T, F, S>(store: &StageStore, items: &[T], size: S, unpack: &F, workers: usize, watch: Watch<'_>) -> Result<Vec<EffectProgram>>
where
    T: Sync,
    F: for<'a> Fn(&'a T) -> Option<Cow<'a, [u8]>> + Sync,
    S: Fn(&T) -> usize,
{
    let items: Vec<&T> = items.iter().filter(|item| size(item) <= effects::MAX_CONTAINER).collect();
    let progress = Progress::new(watch);
    let shared = forms::shared(store, &progress);
    let (next, found) = (AtomicUsize::new(0), Mutex::new(BTreeMap::new()));
    progress.begin(Pass::Effects, items.len());
    shared.on_workers(workers, || {
        while shared.goes_on() {
            let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) else { return };
            if let Some(container) = unpack(item) {
                let strips = effects::drawn_by(&container);
                if strips.any() {
                    let program = EffectProgram { strips, container: container.into_owned() };
                    let content = *blake3::hash(&program.container).as_bytes();
                    found.lock().unwrap_or_else(PoisonError::into_inner).insert(content, program);
                }
            }
            progress.settle(Pass::Effects);
        }
    });
    if progress.cancelled() {
        return Err(refused(PRECOMPILE_CANCELLED));
    }
    Ok(found.into_inner().unwrap_or_else(PoisonError::into_inner).into_values().collect())
}

/// Settles that this process leaves `asked` out of `programs`, and answers how
/// many of their stages under `root` are to be translated
/// ([`precompile_effects`]). Once, after the container pass and before
/// [`crate::pipeline::install_disk_cache`].
pub fn leave_out_effects(root: &Path, asked: Effects, programs: &[EffectProgram]) -> Result<usize> {
    let store = disk::shader_store(root)?;
    let contents: Vec<_> = programs.iter().map(|p| (*blake3::hash(&p.container).as_bytes(), p.strips)).collect();
    if !stage_key::leave_out(asked, &contents) {
        return Err(refused("screen-effects-settled-twice"));
    }
    derive::rekey_published();
    if store.note(DONE).is_some_and(|text| text == done(root, asked).as_bytes()) {
        return Ok(0);
    }
    let pending = pending(root, store, programs).len();
    if pending == 0 {
        mark(root, store, asked);
    }
    Ok(pending)
}

/// What a pass over the present list leaves noted. The list only grows, so its
/// length says whether a later run named another form.
fn done(root: &Path, asked: Effects) -> String {
    let list = std::fs::metadata(crate::pipeline::stage::stage_store::folder(root).join(enginehook_cache::pipeline_logs::RECIPES_FILE)).map_or(0, |m| m.len());
    format!("left_out = {}\nlist = {list}\nrows = {}\n", asked.bits(), own_rows::id())
}

fn mark(root: &Path, store: &StageStore, asked: Effects) {
    // Derived records are not in the list yet: the next start looks again.
    if !derive::any_published() {
        store.set_note(DONE, done(root, asked).as_bytes());
    }
}

/// The stage keys of `programs` in their default form, and in each form the
/// list or a derivation names, that `store` lacks.
fn pending(root: &Path, store: &StageStore, programs: &[EffectProgram]) -> HashSet<StageKey> {
    let theirs = stage_keys();
    let mut listed = precreate::form_keys(&precreate::listed_records(root));
    listed.extend(derive::published_keys());
    listed.retain(|key| theirs.contains(key));
    listed.extend(programs.iter().map(|p| whole_key(p)));
    forms::pending(store, &listed)
}

/// The stage key of `program` in its default form.
fn whole_key(program: &EffectProgram) -> StageKey {
    stage_key::stage_key(&program.container, PixelForm::PLAIN)
}

/// The stage keys of the settled programs in every form, as this process
/// makes them.
fn stage_keys() -> HashSet<StageKey> {
    stage_key::effect_sources().map(stage_key::host_key).collect()
}

/// Translates the stages [`leave_out_effects`] counted, on `workers` threads.
pub fn precompile_effects(root: &Path, asked: Effects, programs: &[EffectProgram], workers: usize, watch: Watch<'_>) -> Result<PrecompileReport> {
    let store = disk::shader_store(root)?;
    let report = build(store, pending(root, store, programs), programs, workers, watch)?;
    mark(root, store, asked);
    Ok(report)
}

fn build(store: &StageStore, mut pending: HashSet<StageKey>, programs: &[EffectProgram], workers: usize, watch: Watch<'_>) -> Result<PrecompileReport> {
    let progress = Progress::new(watch);
    let shared = forms::shared(store, &progress);
    let whole: Vec<&EffectProgram> = programs.iter().filter(|p| pending.remove(&whole_key(p))).collect();
    let next = AtomicUsize::new(0);
    progress.begin(Pass::Effects, whole.len());
    shared.on_workers(workers, || {
        while shared.goes_on() {
            let Some(program) = whole.get(next.fetch_add(1, Ordering::Relaxed)) else { return };
            shared.one(&program.container, whole_key(program), TranslatorForm::Plain, usize::MAX);
            progress.settle(Pass::Effects);
        }
    });
    shared.stored()?;
    let forms = if pending.is_empty() {
        FormsReport::default()
    } else {
        shared.build_forms(pending, programs, &|p: &EffectProgram| Some(Cow::Borrowed(&p.container[..])), workers)
    };
    shared.stored()?;
    let mut report = shared.tally.into_inner().unwrap_or_else(PoisonError::into_inner);
    report.containers = whole.len();
    (report.forms, report.forms_missing) = (forms.built, forms.missing);
    Ok(report)
}

#[cfg(test)]
#[path = "effects_tests.rs"]
mod tests;
