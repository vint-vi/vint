//! The masked variant's build, before the base create returns; the limited
//! variants of a mesh pipeline ([`super::limited`]), when a draw asks ([`Kind`]).
//!
//! The base create (console slot `0x2B0`) runs on the title's asynchronous
//! PSO job, and the title skips the pipeline's draws until that job returns.
//! A masked draw has nothing to draw with but the variant, so the create
//! returns only once a variant that must be built exists: the object appears
//! that much later, by the title's own rule, and no recording thread waits for
//! a compile. (It once returned with the base alone: a pedestrian's first
//! fade held a frame for 766 ms.)
//!
//! - **At the same time.** When the base must be compiled, a copy of what the
//!   variant needs is queued first ([`ahead`], [`super::super::prepare::scheduler`]), so the two
//!   compiles overlap where a thread is free. The create then takes the variant
//!   back and builds it, or finds in the process's book ([`super::super::make::book`]) that
//!   another thread did or does.
//! - **Limited variants** wait for a draw that wants one: nothing is compiled in
//!   play that neither the title nor a draw asked for. A draw without one is the
//!   same draw. For one the list cannot make, a copy of the plan is kept until
//!   then ([`Task`], [`Kept`]); it is built once.
//! - **Left for later.** A variant the preparation made ([`super::variants`])
//!   is no build: its task is a record of the pre-create list, made (a short
//!   call: the driver has its code) when an earlier run drew with it (beside its
//!   base), when the base is first bound (the masked one, [`Pending::ask`]), or
//!   when a draw needs it: on the pool, never on a recording thread.
//! - **Not compiled yet.** A limited variant no run drew with was left out of
//!   the preparation: its record is noted and the pool has the driver compile
//!   it when a draw asks, behind those it has.
//! - **None for the interface.** A pipeline of the interface's own programs
//!   ([`super::interface`]) has no masked variant: no draw of it can carry a
//!   partial mask, and one that did stops by name.
//! - **No draw waits.** A draw reads its variant through [`Pending::ready`]:
//!   the PSO, or nothing yet. A limited draw then keeps its `ExecuteIndirect`,
//!   the same draw. A masked one has nothing to be drawn with and is left out;
//!   its variant goes before all
//!   others ([`Pending::hurry`]), and the next one decides again.
//! - **Failure.** A variant that fails to build stops the product under the
//!   base create's own refusal (the console slot passes its stop,
//!   [`Failed`]), one not made from its record under [`SEAM`]; the name
//!   is kept first, so no draw is left out for ever. One that never comes
//!   stops as [`NEVER_READY`].

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, fence};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use enginehook_core::pipelines::{Form, PipelineKey};
use enginehook_telemetry::{count, counters, timed};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_DEPTH_STENCIL_DESC, D3D12_INDEX_BUFFER_STRIP_CUT_VALUE, D3D12_INPUT_CLASSIFICATION,
    D3D12_PIPELINE_STATE_FLAGS, D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D12_RASTERIZER_DESC, ID3D12Device,
    ID3D12PipelineState,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::super::make::book::{self, Links, Name};
use super::super::prepare::scheduler::lane::{self, Lane};
use super::super::prepare::scheduler::{self, Class};
use super::variants::{self, Listed, Plan};
use super::super::{
    Error, GraphicsPipelinePlan, InputElement, PixelForm, RootSignature, ShaderBytecode,
    ShaderContainer, ShaderStage,
};

counters! {
    // A masked variant built or made before its base's create returned
    // (timed: how much later the base was answered).
    pub MASKED_FIRST = "pipeline/masked-before-base-ready";
    // Masked variants queued while their base compiles.
    pub MASKED_AHEAD = "pipeline/masked-ahead";
    // Masked variants draws were left out for, counted when the first draw
    // with one is recorded; units: the frames from the first left out.
    pub MASKED_LATE = "pipeline/masked-late-frames";
    // Variants a draw asked for at least once, by kind.
    pub MASKED_USED = "pipeline/masked-used";
    pub LIMITED_USED = "pipeline/mesh-limited-used";
    // A limited draw whose variant was not there yet: `ExecuteIndirect`.
    pub LIMITED_LATE = "pipeline/mesh-limited-not-ready";
    // Variants queued for the pool.
    pub VARIANT_ASKED = "pipeline/variant-asked";
}

/// The seam a variant not made from its record stops under.
const SEAM: &str = "pipeline/variant";

/// The base create's stop for a variant that failed to build: the error
/// and the variant's plan, for the refusal's fields.
pub type Failed = fn(&Error, &GraphicsPipelinePlan<'_>) -> !;

/// The name a variant whose build failed answers (the product has stopped
/// under the build's own error by then).
pub(in crate::pipeline) const VARIANT_FAILED: &str = "sample-mask-variant-failed";
/// The same for a limited variant.
pub(in crate::pipeline) const LIMIT_FAILED: &str = "mesh-limit-variant-failed";
/// Masked draws were left out for [`NEVER`] frames and their variant did not
/// come: an object is missing on the screen, and nothing will bring it back.
const NEVER_READY: enginehook_contract::refusal::Refusal = enginehook_contract::refusal::Refusal::new("masked-form-never-ready");
/// A make takes a frame or two; a compile of an emptied driver cache, seconds.
const NEVER: u64 = 3600;

/// Which variant of the plan a build makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Kind {
    /// The quad-masked variant.
    Masked,
    /// The plan itself, which names the limited mesh form.
    Limited,
    /// The quad-masked variant of such a plan.
    LimitedMasked,
}

impl Kind {
    /// The form of the base's recipe this kind is.
    const fn form(self) -> Form {
        match self {
            Kind::Masked => Form::Masked,
            Kind::Limited => Form::Limited,
            Kind::LimitedMasked => Form::LimitedMasked,
        }
    }

    /// `name`: the variant's, by its base; none when the base has none.
    fn build(self, device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>, name: Option<Name>) -> Result<super::super::Pipeline, Error> {
        let masked = |name| {
            let sources = super::masked::sources(plan.stages, plan.sample_desc.Count).map_err(super::super::refusal)?;
            super::masked::create(device, plan, &sources, name)
        };
        match self {
            Kind::Masked => timed!(super::masked::MASKED_BUILD, masked(name)),
            Kind::LimitedMasked => timed!(super::limited::LIMITED_BUILD, masked(name)),
            Kind::Limited => {
                timed!(super::limited::LIMITED_BUILD, super::super::Pipeline::create_graphics_as(device, plan, None, name))
            }
        }
    }

    fn failure(self) -> &'static str {
        match self {
            Kind::Masked => VARIANT_FAILED,
            Kind::Limited | Kind::LimitedMasked => LIMIT_FAILED,
        }
    }
}

/// One input element, owned.
struct Element {
    semantic_name: String,
    semantic_index: u32,
    format: DXGI_FORMAT,
    input_slot: u32,
    aligned_byte_offset: u32,
    input_slot_class: D3D12_INPUT_CLASSIFICATION,
    instance_data_step_rate: u32,
}

/// The base plan, owned: the title's stream and stage bytes belong to the
/// base create's call, the build runs after it returned.
struct OwnedPlan {
    root: RootSignature,
    stages: Vec<(ShaderStage, Box<[u8]>, ShaderContainer)>,
    elements: Vec<Element>,
    blend_state: D3D12_BLEND_DESC,
    sample_mask: u32,
    rasterizer_state: D3D12_RASTERIZER_DESC,
    depth_stencil_state: D3D12_DEPTH_STENCIL_DESC,
    strip_cut_value: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    num_render_targets: u32,
    render_target_formats: [DXGI_FORMAT; 8],
    dsv_format: DXGI_FORMAT,
    sample_desc: DXGI_SAMPLE_DESC,
    node_mask: u32,
    flags: D3D12_PIPELINE_STATE_FLAGS,
    pixel: PixelForm,
    rect_list: bool,
    depth_bounds: bool,
}

impl OwnedPlan {
    /// A copy of `plan`. Its stream output and cached blob are absent: the
    /// base create's check refused either before the variant was asked for.
    fn of(plan: &GraphicsPipelinePlan<'_>) -> Self {
        Self {
            root: RootSignature::borrowed(plan.root_signature.raw()),
            stages: plan.stages.iter().map(|s| (s.stage, Box::from(s.bytes), s.container)).collect(),
            elements: plan
                .input_layout
                .iter()
                .map(|e| Element {
                    semantic_name: e.semantic_name.to_owned(),
                    semantic_index: e.semantic_index,
                    format: e.format,
                    input_slot: e.input_slot,
                    aligned_byte_offset: e.aligned_byte_offset,
                    input_slot_class: e.input_slot_class,
                    instance_data_step_rate: e.instance_data_step_rate,
                })
                .collect(),
            blend_state: plan.blend_state,
            sample_mask: plan.sample_mask,
            rasterizer_state: plan.rasterizer_state,
            depth_stencil_state: plan.depth_stencil_state,
            strip_cut_value: plan.strip_cut_value,
            topology: plan.topology,
            num_render_targets: plan.num_render_targets,
            render_target_formats: plan.render_target_formats,
            dsv_format: plan.dsv_format,
            sample_desc: plan.sample_desc,
            node_mask: plan.node_mask,
            flags: plan.flags,
            pixel: plan.pixel,
            rect_list: plan.rect_list,
            depth_bounds: plan.depth_bounds,
        }
    }

    /// Runs `f` on the plan this copy describes.
    fn with<R>(&self, f: impl FnOnce(&GraphicsPipelinePlan<'_>) -> R) -> R {
        let stages: Vec<ShaderBytecode<'_>> =
            self.stages.iter().map(|(stage, bytes, container)| ShaderBytecode { stage: *stage, bytes, container: *container }).collect();
        let input_layout: Vec<InputElement<'_>> = self
            .elements
            .iter()
            .map(|e| InputElement {
                semantic_name: &e.semantic_name,
                semantic_index: e.semantic_index,
                format: e.format,
                input_slot: e.input_slot,
                aligned_byte_offset: e.aligned_byte_offset,
                input_slot_class: e.input_slot_class,
                instance_data_step_rate: e.instance_data_step_rate,
            })
            .collect();
        f(&GraphicsPipelinePlan {
            root_signature: &self.root,
            stages: &stages,
            input_layout: &input_layout,
            blend_state: self.blend_state,
            sample_mask: self.sample_mask,
            rasterizer_state: self.rasterizer_state,
            depth_stencil_state: self.depth_stencil_state,
            strip_cut_value: self.strip_cut_value,
            topology: self.topology,
            num_render_targets: self.num_render_targets,
            render_target_formats: self.render_target_formats,
            dsv_format: self.dsv_format,
            sample_desc: self.sample_desc,
            node_mask: self.node_mask,
            flags: self.flags,
            stream_output: None,
            cached_pso: None,
            pixel: self.pixel,
            rect_list: self.rect_list,
            depth_bounds: self.depth_bounds,
        })
    }
}

/// The one copy of a base's plan that its limited variants share, made when the
/// first of them must be built.
#[derive(Default)]
pub(in crate::pipeline) struct Kept(Option<Arc<OwnedPlan>>);

/// The variant's build: the device, the base plan, and the stop.
struct Task {
    device: ID3D12Device,
    plan: Arc<OwnedPlan>,
    name: Option<Name>,
    failed: Failed,
}

/// How a variant comes to exist.
enum Work {
    Build(Box<Task>),
    /// Made from its record in the pre-create list.
    Make(Listed, Option<Name>),
}

/// One variant being built: the task until someone takes it, then the
/// answer.
pub(in crate::pipeline) struct Pending {
    kind: Kind,
    /// Its record in the pre-create list, for the used file: known from the
    /// start, or once its build listed it.
    id: OnceLock<Listed>,
    /// Asked for, the driver must compile it.
    compiles: bool,
    task: Mutex<Option<Work>>,
    /// Queued, or nothing to queue.
    asked: AtomicBool,
    /// A draw asked for it.
    used: AtomicBool,
    /// The thread that makes it, once one does.
    maker: OnceLock<Arc<Lane>>,
    /// The frame of the first masked draw left out for it, 0 for none.
    left_at: AtomicU64,
    done: OnceLock<Result<ID3D12PipelineState, &'static str>>,
}

impl Pending {
    fn new(kind: Kind, id: Option<Listed>, compiles: bool, work: Option<Work>) -> Self {
        Self {
            kind,
            id: id.map(OnceLock::from).unwrap_or_default(),
            compiles,
            asked: AtomicBool::new(work.is_none()),
            task: Mutex::new(work),
            used: AtomicBool::new(false),
            maker: OnceLock::new(),
            left_at: AtomicU64::new(0),
            done: OnceLock::new(),
        }
    }

    /// The `kind` variant of `plan` on `device`, whose base has the key `base`
    /// ([`super::super::Pipeline::inputs`]): built here (masked) or left until a draw
    /// asks (limited, with the plan in `kept`; `failed` stops on a build error),
    /// or, for one the list can make, its record, handed to the pool now only
    /// when an earlier run drew with it.
    pub(in crate::pipeline) fn spawn(device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>, base: Option<u128>, kind: Kind, kept: &mut Kept, failed: Failed) -> Arc<Self> {
        if kind == Kind::Masked && super::interface::draws(plan.stages) {
            // No draw of it can be masked: nothing is made, and one that is
            // stops by that name.
            count!(super::interface::MASKED_NONE);
            let pending = Self::new(kind, None, false, None);
            pending.publish(Err(super::interface::INTERFACE_MASK));
            return Arc::new(pending);
        }
        let base = book::of(device).zip(base).and_then(|(book, key)| book.base(PipelineKey(key)));
        let id = base.as_ref().and_then(|(_, links)| links.get(kind.form()));
        let name = base.map(|(name, _)| name.of(kind.form()));
        let what = variants::plan(device, id);
        variants::counted(what);
        match what {
            Plan::Build => {
                if kind == Kind::Masked {
                    // Not begun by another thread: this one makes it.
                    if let Some(name) = &name {
                        scheduler::shared().withdraw(name.key.0);
                    }
                    let pending = Self::new(kind, id, true, None);
                    timed!(MASKED_FIRST, pending.build(device, plan, name, failed));
                    return Arc::new(pending);
                }
                let plan = Arc::clone(kept.0.get_or_insert_with(|| Arc::new(OwnedPlan::of(plan))));
                let task = Task { device: device.clone(), plan, name, failed };
                Arc::new(Self::new(kind, id, true, Some(Work::Build(Box::new(task)))))
            }
            Plan::Make { id, now, prepared } => {
                let pending = Arc::new(Self::new(kind, Some(id), !prepared, Some(Work::Make(id, name))));
                if now {
                    pending.ask();
                }
                pending
            }
        }
    }

    /// Queues the variant, once.
    #[inline]
    pub(in crate::pipeline) fn ask(self: &Arc<Self>) {
        if !self.asked.load(Ordering::Relaxed) && !self.asked.swap(true, Ordering::Relaxed) {
            self.queue(Class::Soon { compiles: self.compiles });
        }
    }

    /// What the scheduler knows it by: its address, as long as it is queued.
    fn id(self: &Arc<Self>) -> u128 {
        Arc::as_ptr(self) as usize as u128
    }

    fn queue(self: &Arc<Self>, class: Class) {
        count!(VARIANT_ASKED);
        let pending = Arc::clone(self);
        scheduler::shared().post(self.id(), class, move || _ = pending.run());
    }

    /// A draw is left out for it: it goes before all others, and the thread that
    /// makes it already goes on at normal priority. Every draw left out calls
    /// this, so one the pool had no room for is started by the next.
    fn hurry(self: &Arc<Self>) {
        if !self.asked.swap(true, Ordering::Relaxed) {
            self.queue(Class::Now { draw: true });
        } else if !scheduler::shared().urge(self.id())
            && let Some(maker) = self.maker.get()
        {
            maker.raise_for_draw();
        }
    }

    /// Takes the task and builds or makes it on this thread; false when
    /// another thread took it.
    pub(in crate::pipeline) fn run(&self) -> bool {
        let _ = self.maker.set(lane::mine());
        let taken = self.task.lock().unwrap_or_else(PoisonError::into_inner).take();
        match taken {
            None => return false,
            Some(Work::Build(task)) => task.plan.with(|plan| self.build(&task.device, plan, task.name.clone(), task.failed)),
            Some(Work::Make(id, name)) => self.answer(variants::make(id, name.as_ref())),
        }
        true
    }

    /// Builds the variant of `plan` and publishes it.
    fn build(&self, device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>, name: Option<Name>, failed: Failed) {
        match self.kind.build(device, plan, name) {
            Ok(built) => {
                let listed = book::of(device).zip(built.inputs()).and_then(|(book, key)| book.base(PipelineKey(key)));
                if let Some(id) = listed.and_then(|(_, links)| links.get(Form::Base)) {
                    let _ = self.id.set(id);
                    // A draw may have asked before the id was here: with
                    // the fence in `first_use` one of the two notes it.
                    fence(Ordering::SeqCst);
                    if self.used.load(Ordering::Relaxed) {
                        variants::used(id, self.kind.form());
                    }
                }
                self.publish(Ok(built.pso));
            }
            Err(error) => {
                // Kept first: no draw is left out for ever.
                self.publish(Err(self.kind.failure()));
                failed(&error, plan)
            }
        }
    }

    /// Publishes what a record gave; a failure stops by its name.
    fn answer(&self, made: Result<ID3D12PipelineState, &'static str>) {
        match made {
            Ok(pso) => self.publish(Ok(pso)),
            Err(why) => {
                self.publish(Err(self.kind.failure()));
                enginehook_contract::refusal::stop(SEAM, enginehook_contract::refusal::Refusal::new(why));
            }
        }
    }

    /// A draw asked for this variant.
    #[inline]
    fn note_use(&self) {
        if !self.used.load(Ordering::Relaxed) && !self.used.swap(true, Ordering::Relaxed) {
            self.first_use();
        }
    }

    #[cold]
    fn first_use(&self) {
        match self.kind {
            Kind::Masked => count!(MASKED_USED),
            Kind::Limited | Kind::LimitedMasked => count!(LIMITED_USED),
        }
        fence(Ordering::SeqCst);
        if let Some(id) = self.id.get() {
            variants::used(*id, self.kind.form());
        }
    }

    /// The variant if it exists now; else it is asked for and the draw goes
    /// without (limited) or is left out (masked). Never waits.
    #[inline]
    pub(in crate::pipeline) fn ready(self: &Arc<Self>) -> Option<Result<&ID3D12PipelineState, &'static str>> {
        self.note_use();
        let Some(done) = self.done.get() else {
            self.late();
            return None;
        };
        if self.left_at.load(Ordering::Relaxed) != 0 {
            self.came();
        }
        Some(done.as_ref().map_err(|shape| *shape))
    }

    #[cold]
    fn late(self: &Arc<Self>) {
        if self.kind != Kind::Masked {
            count!(LIMITED_LATE);
            return self.ask();
        }
        let frame = super::super::prepare::burst::frame() + 1;
        let first = self.left_at.compare_exchange(0, frame, Ordering::Relaxed, Ordering::Relaxed);
        if first.is_err_and(|first| frame > first + NEVER) {
            enginehook_contract::refusal::stop(SEAM, NEVER_READY);
        }
        self.hurry();
    }

    /// The first draw with a variant others were left out for.
    #[cold]
    fn came(&self) {
        let first = self.left_at.swap(0, Ordering::Relaxed);
        if first != 0 {
            count!(MASKED_LATE, (super::super::prepare::burst::frame() + 1).saturating_sub(first));
        }
    }

    fn publish(&self, answer: Result<ID3D12PipelineState, &'static str>) {
        let _ = self.done.set(answer);
    }

    /// A build another thread has, answered by [`Self::publish`] (tests: the
    /// hand-off between the building thread and a masked draw, no device).
    #[cfg(test)]
    fn taken() -> Self {
        Self::new(Kind::Masked, None, false, None)
    }

    /// The same, and its later answer (tests).
    #[cfg(test)]
    pub(in crate::pipeline) fn coming() -> (Arc<Self>, impl FnOnce(ID3D12PipelineState)) {
        let pending = Arc::new(Self::taken());
        let publisher = Arc::clone(&pending);
        (pending, move |pso| publisher.publish(Ok(pso)))
    }

    /// A build that ended with `pso` (tests).
    #[cfg(test)]
    pub(in crate::pipeline) fn built(pso: ID3D12PipelineState) -> Arc<Self> {
        let pending = Self::taken();
        pending.publish(Ok(pso));
        Arc::new(pending)
    }

    /// The answer, when there is one (never waits).
    pub(in crate::pipeline) fn answered(&self) -> Option<&Result<ID3D12PipelineState, &'static str>> {
        self.done.get()
    }
}

/// The base pipeline `plan` describes is about to be made by the driver, under
/// `name` and with the listed variants `links`: a masked variant that must be
/// built is queued, for a thread that is free or would sleep. Only a head
/// start: when none took it by the end of the base, or when this build fails,
/// [`Pending::spawn`] does the build and answers for it.
pub(in crate::pipeline) fn ahead(device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>, name: Option<&Name>, links: &Links) {
    let Some(name) = name else { return };
    let Some(book) = book::of(device) else { return };
    if !leads(plan) || variants::plan(device, links.get(Form::Masked)) != Plan::Build {
        return;
    }
    count!(MASKED_AHEAD);
    let (device, plan, name) = (device.clone(), OwnedPlan::of(plan), name.of(Form::Masked));
    scheduler::shared().post(name.key.0, Class::Now { draw: false }, move || {
        // Its create, or another of the same pipeline, was first.
        if book.taken(name.key) {
            return;
        }
        if let Err(error) = plan.with(|plan| Kind::Masked.build(&device, plan, Some(name))) {
            tracing::warn!(?error, "pipeline: masked variant not built ahead of its base");
        }
    });
}

/// Whether `plan` is a base of the title's whose variant [`Pending::spawn`]
/// will build: console stages, not a variant itself, not the interface's.
fn leads(plan: &GraphicsPipelinePlan<'_>) -> bool {
    !plan.pixel.quad_mask
        && !plan.pixel.mesh_limit
        && plan.stages.iter().any(|s| s.container == ShaderContainer::Console)
        && super::masked::sources(plan.stages, plan.sample_desc.Count).is_ok()
        && !super::interface::draws(plan.stages)
}

#[cfg(test)]
#[path = "tests/masked_job.rs"]
mod tests;
