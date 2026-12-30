//! Which root parameters a pipeline's programs read (measuring build).
//!
//! A root signature may declare more than its program reads, so an argument
//! the title never set (`console/list/unset_args.rs`) is a fault only when a
//! stage reads it. The answer is in the stages' own DXIL (`PSV0`) against the
//! parameters the host signature declares. A create that finds its pipeline
//! by name never reads a stage, so nothing is read there either: the create
//! notes each distinct stage's key once ([`Reads::of`]) and the bindings are
//! read from the stage store at the first draw that lacks an argument.
//!
//! The signature's own driver-extension table is declared and never bound
//! (`derived_root.rs`): [`placeholders`] names it, so no draw is asked about
//! it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::pipeline::AMD_EXT_SPACE;
use windows::Win32::Graphics::Direct3D12::ID3D12RootSignature;

use super::super::prepare::precreate::StageKey;
use super::super::make::root_layout::{Binding, Class, RootLayout, SFI_RESOURCE_HEAP, stage_bindings, visibility};
#[cfg(feature = "diagnostics")]
use super::super::make::root_layout::SFI_RAY_QUERY;
use super::super::{PixelForm, ShaderBytecode, ShaderContainer};

/// Stages a pipeline names at most: a pre-raster pair and a pixel stage.
const STAGES: usize = 3;

/// Where a stage's bindings are found.
#[derive(Clone)]
enum Source {
    /// The stage store's entry of a console container.
    Stored(StageKey),
    /// The bindings and feature flags of host DXIL the plan held; `None`:
    /// unreadable.
    Given(Option<(Vec<Binding>, u64)>),
}

/// One thing a program reads through the title's root arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Read {
    /// The read-only view at `entry` of the table at parameter `table`.
    View { table: u32, entry: u32 },
    /// Views of the table at parameter `table` whose entry it works out.
    Indexed { table: u32 },
    /// The root SRV at parameter `param`.
    Root { param: u32 },
}

/// Each distinct stage seen: its name and form, with the visibility it reads
/// the signature under.
type Seen = HashMap<(u64, bool), (u32, Source)>;
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// What one pipeline object keeps: its stages' names, the parameters they
/// read once asked, and the parameters already reported.
#[derive(Default)]
pub(crate) struct Reads {
    stages: [(u64, bool); STAGES],
    /// More stages than [`STAGES`], or one without a container kind.
    partial: bool,
    mask: OnceLock<Option<u64>>,
    reads: OnceLock<Option<Vec<Read>>>,
    #[cfg(feature = "diagnostics")]
    traces: OnceLock<Option<bool>>,
    named: AtomicU64,
}

impl Reads {
    /// The stages of a create, by the `name` the hang report gives them.
    pub(crate) fn of(stages: &[ShaderBytecode<'_>], form: PixelForm, name: impl Fn(&[u8]) -> u64) -> Self {
        let mut reads = Self { partial: stages.len() > STAGES, ..Self::default() };
        let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = seen.get_or_insert_with(HashMap::new);
        for (at, shader) in reads.stages.iter_mut().zip(stages) {
            *at = (name(shader.bytes), form.force_z_order);
            if seen.contains_key(at) {
                continue;
            }
            let source = match shader.container {
                ShaderContainer::HostDxil => Source::Given(stage_bindings(shader.bytes)),
                _ => match super::super::make::ids::Ids::of(std::slice::from_ref(shader), form).console(0) {
                    Some(key) => Source::Stored(key),
                    None => Source::Given(None),
                },
            };
            seen.insert(*at, (visibility(shader.stage), source));
        }
        reads
    }

    /// The parameters of `root` the programs read, one bit each; `None` when
    /// a stage's bindings are not to be had. Read once.
    pub(crate) fn params(&self, root: &ID3D12RootSignature) -> Option<u64> {
        *self.mask.get_or_init(|| {
            let layout = RootLayout::of(root)?;
            let mut mask = 0;
            self.each_stage(|bindings, _, visibility| mask |= params_read(&layout, bindings, visibility))?;
            Some(mask)
        })
    }

    /// Every buffer or table the programs read on `root`; `None` as for
    /// [`Self::params`]. Read once.
    pub(crate) fn reads(&self, root: &ID3D12RootSignature) -> Option<&[Read]> {
        self.reads
            .get_or_init(|| {
                let layout = RootLayout::of(root)?;
                let mut reads = Vec::new();
                self.each_stage(|bindings, flags, visibility| views_read(&layout, bindings, flags, visibility, &mut reads))?;
                Some(reads)
            })
            .as_deref()
    }

    /// Whether a program holds a ray query; `None` when a stage is not to be
    /// had. Read once.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn traces(&self) -> Option<bool> {
        *self.traces.get_or_init(|| {
            let mut traces = false;
            self.each_stage(|_, flags, _| traces |= flags & SFI_RAY_QUERY != 0)?;
            Some(traces)
        })
    }

    /// Calls `with` for each stage's bindings, feature flags and visibility.
    fn each_stage(&self, mut with: impl FnMut(&[Binding], u64, u32)) -> Option<()> {
        if self.partial || self.stages[0].0 == 0 {
            return None;
        }
        for at in self.stages.iter().filter(|at| at.0 != 0) {
            let (visibility, source) = SEEN.lock().unwrap_or_else(PoisonError::into_inner).as_ref()?.get(at)?.clone();
            let (bindings, flags) = match source {
                Source::Given(given) => given?,
                Source::Stored(key) => {
                    let stage = super::super::stage::stages::stored_stage(super::super::prepare::disk::shaders(), &key)?;
                    stage_bindings(&super::super::stage::replace::resolve(&key, stage).ok()?.dxil)?
                }
            };
            with(&bindings, flags, visibility);
        }
        Some(())
    }

    /// The parameters of `missing` not reported for this pipeline before.
    pub(crate) fn first(&self, missing: u64) -> u64 {
        missing & !self.named.fetch_or(missing, Ordering::Relaxed)
    }
}

/// The parameters of `layout` that `bindings` name, one bit each. A derived
/// signature's parameter declares one register range, in parameter order, so
/// a range's place is its parameter's index.
fn params_read(layout: &RootLayout, bindings: &[Binding], visibility: u32) -> u64 {
    bindings
        .iter()
        .filter(|binding| !(binding.class == Class::Uav && binding.space == AMD_EXT_SPACE))
        .filter_map(|binding| layout.declared.iter().position(|d| d.covers(*binding, visibility)))
        .filter(|param| *param < 64)
        .fold(0, |mask, param| mask | 1 << param)
}

/// What `bindings` read: the read-only views they name, the root views, and,
/// for a program that indexes the heap itself (`flags`), the tables whose base
/// word it reads. A sampler table is among those: it is told from a view table
/// by what its slots hold.
fn views_read(layout: &RootLayout, bindings: &[Binding], flags: u64, visibility: u32, out: &mut Vec<Read>) {
    use enginehook_decompiler::engine::layout::{ROOT_VIEW_SPACE, TABLE_SPACE, TABLE_VIEW_SPACE, VIEW_WORDS};
    for binding in bindings.iter().filter(|binding| layout.covers(**binding, visibility)) {
        let read = match (binding.class, binding.space, binding.register) {
            (Class::Srv, space, register) if (space, register) == (VIEW_WORDS.space, VIEW_WORDS.index) => continue,
            (Class::Srv, ROOT_VIEW_SPACE, param) => Read::Root { param },
            (Class::Srv, space, entry) if (TABLE_VIEW_SPACE..TABLE_VIEW_SPACE + 256).contains(&space) => Read::View { table: space - TABLE_VIEW_SPACE, entry },
            (Class::Cbv, TABLE_SPACE, table) if flags & SFI_RESOURCE_HEAP != 0 => Read::Indexed { table },
            _ => continue,
        };
        if !out.contains(&read) {
            out.push(read);
        }
    }
}

/// The parameters of `root` that are declared and never bound, one bit each:
/// the driver-extension table (`derived_root.rs`), where it has one.
pub(in crate::pipeline) fn placeholders(root: &ID3D12RootSignature) -> u64 {
    RootLayout::of(root).map_or(0, |layout| placeholder_params(&layout))
}

fn placeholder_params(layout: &RootLayout) -> u64 {
    let at = layout.declared.iter().position(|d| d.class == Class::Uav && d.space == AMD_EXT_SPACE);
    at.filter(|param| *param < 64).map_or(0, |param| 1 << param)
}

#[cfg(test)]
mod tests {
    use crate::pipeline::make::root_layout::Declared;
    use super::*;

    const fn declared(class: Class, space: u32, first: u32, count: u32, visibility: u32) -> Declared {
        Declared { class, space, first, count, visibility }
    }

    /// Two title parameters, the view words, the extension table, the first
    /// one's constant views, the pixel mask.
    fn layout() -> RootLayout {
        let declared = vec![
            declared(Class::Cbv, 3, 0, 1, 0),
            declared(Class::Srv, 1, 1, 1, 0),
            declared(Class::Srv, 1, 255, 1, 0),
            declared(Class::Uav, AMD_EXT_SPACE, 0, 1, 0),
            declared(Class::Cbv, 0x100, 0, u32::MAX, 0),
            declared(Class::Cbv, 0xE000, 0, 1, 5),
        ];
        RootLayout { flags: 0, dwords: 9, declared }
    }

    const fn binding(class: Class, space: u32, register: u32) -> Binding {
        Binding { class, space, register }
    }

    #[test]
    fn a_program_reads_the_parameters_its_bindings_name() {
        let layout = layout();
        let read = |bindings: &[Binding], visibility| params_read(&layout, bindings, visibility);
        assert_eq!(read(&[], 1), 0);
        assert_eq!(read(&[binding(Class::Srv, 1, 1)], 1), 0b10);
        assert_eq!(read(&[binding(Class::Cbv, 3, 0), binding(Class::Cbv, 0x100, 17)], 1), 0b1_0001);
        assert_eq!(read(&[binding(Class::Cbv, 0xE000, 0)], 1), 0, "declared to the pixel stage only");
        assert_eq!(read(&[binding(Class::Cbv, 0xE000, 0)], 5), 0b10_0000);
    }

    #[test]
    fn what_a_program_reads_is_told_by_register_by_index_and_by_root_view() {
        let layout = layout();
        let read = |bindings: &[Binding], flags| {
            let mut out = Vec::new();
            views_read(&layout, bindings, flags, 1, &mut out);
            out
        };
        // The layout's appended ranges are constant views: a read-only one of
        // the same space is declared by the same table.
        let mut wide = layout.declared.clone();
        wide.push(declared(Class::Srv, 0x100, 0, u32::MAX, 0));
        let wide = RootLayout { declared: wide, ..RootLayout { flags: 0, dwords: 9, declared: Vec::new() } };
        let mut out = Vec::new();
        let view = binding(Class::Srv, 0x100, 7);
        views_read(&wide, &[view, view, binding(Class::Cbv, 0x100, 8)], 0, 1, &mut out);
        assert_eq!(out, [Read::View { table: 0, entry: 7 }], "once, and no constant view");
        assert_eq!(read(&[binding(Class::Cbv, 3, 0)], 0), [], "no heap index in the program");
        assert_eq!(read(&[binding(Class::Cbv, 3, 0)], SFI_RESOURCE_HEAP), [Read::Indexed { table: 0 }]);
        assert_eq!(read(&[binding(Class::Srv, 1, 1), binding(Class::Srv, 1, 255)], 0), [Read::Root { param: 1 }], "not the view words");
    }

    #[test]
    fn the_extension_table_is_never_an_unset_argument() {
        let layout = layout();
        assert_eq!(placeholder_params(&layout), 0b1000);
        assert_eq!(params_read(&layout, &[binding(Class::Uav, AMD_EXT_SPACE, 0)], 1), 0);
        let without = RootLayout { declared: layout.declared[..3].to_vec(), ..layout };
        assert_eq!(placeholder_params(&without), 0);
    }

    #[test]
    fn a_parameter_is_reported_once_for_each_pipeline() {
        let reads = Reads::default();
        assert_eq!(reads.first(0b11), 0b11);
        assert_eq!(reads.first(0b110), 0b100);
        assert_eq!(reads.first(0b111), 0);
    }
}
