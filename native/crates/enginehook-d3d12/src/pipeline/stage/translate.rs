use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::stage_key::{self, stage_key};
use super::stages::HostStage;
use super::translator::{self, NEEDS_LINK, Stopped};
use super::super::*;

/// What [`set_host_device`] was last told.
static HOST_DEVICE: std::sync::Mutex<Option<Device>> = std::sync::Mutex::new(None);

/// The five facts of [`set_host_device`], in its order.
pub(crate) type Device = (u32, bool, u32, bool, bool);

pub(in crate::pipeline) fn host_device() -> Option<Device> {
    #[cfg(test)]
    if let Some(device) = TEST_DEVICE.get() {
        return Some(device);
    }
    *HOST_DEVICE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Sets the translator's host facts from the device the stages run on, once
/// at device creation and before the first stage is translated: the host
/// facts are part of every stage key and of the stage store's identity.
///
/// `vendor` is the adapter's PCI vendor. On an AMD adapter the translator
/// emits the float forms the AMD compiler turns into its native instructions
/// (the console's legacy multiply as one multiply plus a zero test on
/// `min(|a|, |b|)`, max/min/med3, fract), each exact against the console
/// instruction. `through_ags` is whether the device is made through AGS
/// ([`crate::device::AdapterInfo::through_ags`]): only then does the
/// translator emit the AMD driver-extension intrinsics, whose pattern any
/// other device (WARP, a plain device) would run as a real atomic on an
/// unbound view. `ags_extensions` is the extension mask that device reported
/// (`ags::bits`): the min/max/med3 intrinsics need `intrinsics16`; without it
/// the plain form stays. No bit is required to open the device. `radv` is whether the
/// AMD adapter's driver is Mesa RADV ([`crate::device::AdapterInfo::radv`]):
/// it gets the forms its compiler alone makes faster. Other vendors keep
/// the generic forms. `points_cut` is the device's own word on its point
/// samplers ([`crate::device::DeviceInfo::points_cut`]). Hardware facts
/// read once, not a switch.
///
/// What the translator is told of it: [`super::translator::card`].
pub fn set_host_device(vendor: u32, through_ags: bool, ags_extensions: u32, radv: bool, points_cut: bool) {
    *HOST_DEVICE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some((vendor, through_ags, ags_extensions, radv, points_cut));
    EXACT_VIEW_STARTS.store(starts_exact(vendor, radv), Ordering::Relaxed);
}

/// [`exact_view_starts`] of the device [`set_host_device`] was told of.
static EXACT_VIEW_STARTS: AtomicBool = AtomicBool::new(false);

const fn starts_exact(vendor: u32, radv: bool) -> bool {
    radv && vendor == crate::gpu_build::AMD_VENDOR
}

/// Whether a raw buffer view starts on its exact 4-byte element here instead
/// of on 16 bytes with the rest in its word. RADV alone takes it; the view
/// maker (`descriptor::view_word::buffer_word`) and the translated programs
/// both go by this. Read at every view create.
#[inline]
pub(crate) fn exact_view_starts() -> bool {
    #[cfg(test)]
    if let Some((vendor, _, _, radv, _)) = TEST_DEVICE.get() {
        return starts_exact(vendor, radv);
    }
    EXACT_VIEW_STARTS.load(Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    static TEST_DEVICE: std::cell::Cell<Option<Device>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` as if [`set_host_device`] had been told of `device`, on this
/// thread alone.
#[cfg(test)]
pub(crate) fn with_test_device<R>(device: Device, f: impl FnOnce() -> R) -> R {
    let before = TEST_DEVICE.replace(Some(device));
    let out = f();
    TEST_DEVICE.set(before);
    out
}

/// Whether a device on an adapter of `vendor` is an AMD one, and whether it
/// takes the AMD intrinsics: made through AGS, with the extension bit they
/// need among those it reported.
pub(crate) const fn host_forms(vendor: u32, through_ags: bool, ags_extensions: u32) -> (bool, bool) {
    let amd = vendor == crate::gpu_build::AMD_VENDOR;
    (amd, amd && through_ags && ags_extensions & crate::device::AGS_EXTENSIONS != 0)
}

/// Translates one console shader container to its host shader.
///
/// Called once per stage at the PSO create, from the plan's
/// [`ShaderBytecode::needs_translation`] fact. The container is the one the
/// title's stage slot holds: a `DXBC` container whose `DXIL` part carries the
/// console GFX10 programs ([`super::translator`]).
/// The compressed `0xDCE7` record is the title's own inflate input, so it is a
/// named refusal here rather than bytes this crate unpacks by hand.
///
/// Every refusal has a stable name: those of the translator
/// ([`enginehook_decompiler::engine::Stopped`], `shader-read-*`,
/// `shader-improve-*`, `shader-write-*`, `shader-form`), `immediate-sampler-*`,
/// `stage-mismatch` when the stage is not the one the plan named, and `no-dxil`
/// for one without bytecode. Nothing is guessed.
///
/// `pixel` carries the pixel stage's translation inputs read at the seam (the
/// shader object's force flag, the masked variant); other stages ignore it.
#[cfg(test)]
pub(in crate::pipeline) fn translate_stage(stage: ShaderStage, container: &[u8], pixel: PixelForm) -> Result<HostStage> {
    translate_stage_keyed(stage, container, pixel).map(|(host, _)| host)
}

/// [`translate_stage`], with the stage-store key the stage is kept under.
pub(in crate::pipeline) fn translate_stage_keyed(
    stage: ShaderStage,
    container: &[u8],
    pixel: PixelForm,
) -> Result<(HostStage, super::super::prepare::precreate::StageKey)> {
    refuse_compressed(container)?;
    translate_stage_at(stage, container, pixel, stage_key(container, pixel.of(stage)))
}

/// The console SGD5 record: the title inflates it before the create. Unpacking
/// it here would be console bytecode decoding, so it is refused by name.
fn refuse_compressed(container: &[u8]) -> Result<()> {
    if container.len() >= 2 && u16::from_le_bytes([container[0], container[1]]) == 0xDCE7 {
        return Err(Error::Unsupported { step: Step::Pipeline, shape: "shader-translate-compressed" });
    }
    Ok(())
}

/// [`translate_stage_keyed`] for a stage whose key the create already took
/// (`key` = the stage key of `container` in `pixel`'s form for `stage`:
/// [`super::super::make::ids::Ids`]), so the container is hashed once per create.
pub(in crate::pipeline) fn translate_stage_at(
    stage: ShaderStage,
    container: &[u8],
    pixel: PixelForm,
    key: super::super::prepare::precreate::StageKey,
) -> Result<(HostStage, super::super::prepare::precreate::StageKey)> {
    refuse_compressed(container)?;
    super::own_rows::proven(container).map_err(|error| stopped(&key, &error))?;
    // A stage the process map or the disk store holds under its key was
    // translated from these exact bytes (the key is their BLAKE3 and the emit
    // inputs); its DXIL is read from the store for this create and is not kept
    // (`stages`).
    if let Some(host) = super::stages::stored_stage(super::super::prepare::disk::shaders(), &key) {
        return finish_stage(stage, key, host);
    }
    // One emit per distinct program (`stages`): a stage shared by many
    // pipelines is translated once per process, and once per translator build
    // when the disk cache is installed.
    let form = translator::form(stage, pixel);
    let host = super::emit_panic::scope("translate", &key, container.len(), || super::stages::host_stage_keyed(key, container, form))
        .map_err(|error| stopped(&key, &error))?;
    finish_stage(stage, key, host)
}

/// The checks and bookkeeping every answer of [`translate_stage_keyed`]
/// takes, a held stage or a new one: the stage it names, its bytes, the
/// native replacement listed for its key, and the immediate samplers it
/// booked.
fn finish_stage(
    stage: ShaderStage,
    key: super::super::prepare::precreate::StageKey,
    host: HostStage,
) -> Result<(HostStage, super::super::prepare::precreate::StageKey)> {
    let named = |shape: &'static str| Error::Unsupported {
        step: Step::Pipeline,
        shape,
    };
    if host.stage != stage {
        return Err(named("shader-translate-stage-mismatch"));
    }
    if host.dxil.is_empty() {
        return Err(named("shader-translate-no-dxil"));
    }
    // A native replacement listed for this key answers in its place, once its
    // interface is the translated stage's (`replace`); a mismatch stops here.
    let host = super::replace::resolve(&key, host)?;
    // The immediate samplers this stage booked, written before the pipeline
    // naming them is returned (an empty list on almost every create).
    crate::descriptor::immediate::sync();
    Ok((host, key))
}

/// The refusal of a create whose stage `key` is not translated, with the
/// translator's reason in the log.
#[cold]
fn stopped(key: &super::super::prepare::precreate::StageKey, error: &Stopped) -> Error {
    if error.name != NEEDS_LINK {
        let key: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        tracing::error!(shader_key = %key, shape = error.name, why = %error.why, "pipeline: a stage is not translated");
    }
    Error::Unsupported { step: Step::Pipeline, shape: error.name }
}

/// The translated stages of one create, in plan order.
///
/// Owns each emitter result so the host bytecode it holds stays alive until the
/// PSO description has been submitted; a stage the seam marked as already host
/// DXIL has no entry and is read from the plan.
pub(in crate::pipeline) struct TranslatedStages {
    hosts: Vec<Option<(HostStage, super::super::prepare::precreate::StageKey)>>,
}

impl TranslatedStages {
    /// Translates every stage the seam marked as a console container, once,
    /// under the key `ids` took for it ([`super::super::make::ids::Ids::of`] of the
    /// same stages and form).
    pub(in crate::pipeline) fn build(stages: &[ShaderBytecode<'_>], pixel: PixelForm, ids: &super::super::make::ids::Ids) -> Result<Self> {
        let mut hosts = Vec::with_capacity(stages.len());
        for (index, shader) in stages.iter().enumerate() {
            let at = |shader: &ShaderBytecode<'_>| {
                translate_stage_at(shader.stage, shader.bytes, pixel, super::super::make::ids::console_key(ids, index)?)
            };
            hosts.push(match shader.container {
                ShaderContainer::Console if shader.stage == ShaderStage::Geometry => {
                    Some(at(shader).map_err(|error| geometry_unported(shader.bytes, &error))?)
                }
                ShaderContainer::Console => Some(at(shader)?),
                // Host DXIL is the final shader: never translated again.
                ShaderContainer::HostDxil => None,
                ShaderContainer::Unknown => return Err(refusal("shader-container-unknown")),
            });
        }
        Ok(Self { hosts })
    }

    /// Refuses by name a translated stage that binds outside `root`
    /// ([`super::super::make::root_layout::check_stage`]); host DXIL stages are not checked.
    pub(in crate::pipeline) fn check_bindings(
        &self,
        root: &windows::Win32::Graphics::Direct3D12::ID3D12RootSignature,
        stages: &[ShaderBytecode<'_>],
    ) -> Result<()> {
        // The report names each stage by the key its translation took (no
        // second hash of the container).
        for (host, shader) in self.hosts.iter().zip(stages) {
            if let Some((host, key)) = host {
                super::super::make::root_layout::check_stage(root, super::super::make::root_layout::visibility(shader.stage), &host.dxil, key)?;
            }
        }
        Ok(())
    }

    /// The host bytecode of plan stage `index`.
    pub(in crate::pipeline) fn bytecode<'a>(&'a self, index: usize, shader: &ShaderBytecode<'a>) -> &'a [u8] {
        match &self.hosts[index] {
            Some((host, _)) => &host.dxil,
            None => shader.bytes,
        }
    }

    /// The stage-store key of plan stage `index`, when the create translated it.
    pub(in crate::pipeline) fn key(&self, index: usize) -> Option<super::super::prepare::precreate::StageKey> {
        self.hosts[index].as_ref().map(|(_, key)| *key)
    }
}

/// The refusal a console geometry stage the translator does not build answers:
/// `shader-geometry-stage-unported`. The 195 `GS_VoxelizeGeneric` programs the
/// title ships do translate; this answers any
/// geometry program the emitter refuses. A pipeline is never built without the
/// stage its stream names. The stop's context names the geometry container
/// (its stage key) and the translator's own reason. Failure path only: nothing
/// is formatted on a create that translates.
#[cold]
fn geometry_unported(container: &[u8], error: &Error) -> Error {
    let key: String = stage_key(container, PixelForm::default())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    tracing::error!(
        seam = "console/device",
        shape = "shader-geometry-stage-unported",
        geometry_key = %key,
        geometry_bytes = container.len(),
        reason = %error,
        "console pipeline: geometry stage has no host form"
    );
    Error::Unsupported { step: Step::Pipeline, shape: "shader-geometry-stage-unported" }
}

impl MeshStages<'_> {
    /// [`TranslatedStages::check_bindings`] for the mesh form: each stage the
    /// create translated, keyed by its console source in `stages`.
    pub(in crate::pipeline) fn check_bindings(
        &self,
        root: &windows::Win32::Graphics::Direct3D12::ID3D12RootSignature,
        stages: &[ShaderBytecode<'_>],
    ) -> Result<()> {
        let _ = stages;
        let pairs = [
            (ShaderStage::Mesh, Some(&self.mesh), self.sources[0]),
            (ShaderStage::Pixel, self.pixel.as_ref(), self.sources[1]),
        ];
        for (stage, bytes, source) in pairs {
            if let Some(bytes) = bytes
                && bytes.translated()
            {
                // The build's own source key (no second hash of the container).
                let key = source.unwrap_or_default();
                super::super::make::root_layout::check_stage(root, super::super::make::root_layout::visibility(stage), bytes.bytes(), &key)?;
            }
        }
        Ok(())
    }
}

/// One mesh-plan stage after the create decided its form.
#[derive(Debug)]
pub(in crate::pipeline) enum StageBytes<'a> {
    /// Host DXIL the plan already holds: passed to the device unchanged.
    Plan(&'a [u8]),
    /// An emitter result, shared so its bytecode outlives this value.
    Host(Arc<[u8]>),
}

impl StageBytes<'_> {
    pub(in crate::pipeline) fn bytes(&self) -> &[u8] {
        match self {
            Self::Plan(bytes) => bytes,
            Self::Host(dxil) => dxil,
        }
    }

    /// True when the bytes came from the console translator.
    fn translated(&self) -> bool {
        matches!(self, Self::Host(_))
    }
}

/// The two shader stages of a mesh plan, produced device-free.
///
/// Building it runs every emitter call the create needs: the console mesh's
/// probe translation, the linked re-emit, and the pixel translation. The probe
/// emit is dropped when the program needs the link; see `create_mesh` for why
/// it cannot be reused or skipped. The fields keep each result alive until the
/// pipeline-state stream has been submitted.
///
/// Every answer is in the stage store under its key, the refusal that asks for
/// the link too: a create of stages made before translates nothing.
#[derive(Debug)]
pub(in crate::pipeline) struct MeshStages<'a> {
    mesh: StageBytes<'a>,
    pixel: Option<StageBytes<'a>>,
    /// The stage-store keys of the final mesh and pixel stages, when kept.
    keys: [Option<super::super::prepare::precreate::StageKey>; 2],
    /// The translation keys of the console mesh and pixel sources (the
    /// build's inputs), naming them in a binding refusal.
    sources: [Option<super::super::prepare::precreate::StageKey>; 2],
    /// Whether the mesh links to the pixel stage.
    #[cfg(test)]
    linked: bool,
}

impl<'a> MeshStages<'a> {
    /// Produces both stages of a mesh plan from the plan's stage list. `ids` are
    /// the stages' identities ([`super::super::make::ids::Ids::of`] of the same stages and
    /// form), taken once per create.
    pub(in crate::pipeline) fn build(stages: &[ShaderBytecode<'a>], form: PixelForm, ids: &super::super::make::ids::Ids) -> Result<Self> {
        let mesh_at = stages.iter().position(|shader| shader.stage == ShaderStage::Mesh).ok_or_else(|| refusal("mesh-stage-routing"))?;
        let pixel_at = stages.iter().position(|shader| shader.stage == ShaderStage::Pixel);
        let id = |at: usize| ids.get(at).ok_or_else(|| refusal("shader-container-unknown"));
        let inputs = super::mesh_memo::Inputs {
            mesh: id(mesh_at)?,
            pixel: pixel_at.map(id).transpose()?,
            form: [form.force_z_order, form.quad_mask, form.mask_early],
        };
        let source = |id: Option<super::mesh_memo::StageId>| match id {
            Some(super::mesh_memo::StageId::Console(source)) => Some(stage_key::host_key(&source)),
            _ => None,
        };
        let made = Self::emit(stages[mesh_at], pixel_at.map(|at| stages[at]), form, &inputs)?;
        Ok(Self { sources: [source(Some(inputs.mesh)), source(inputs.pixel)], ..made })
    }

    /// The console mesh's probe translation (or the plan's host DXIL mesh).
    fn probe(
        mesh_stage: ShaderBytecode<'a>,
        pixel: PixelForm,
        inputs: &super::mesh_memo::Inputs,
    ) -> Result<(StageBytes<'a>, Option<super::super::prepare::precreate::StageKey>)> {
        // The plan's own fact decides the mesh form. `HostDxil` is the final
        // host program: the plan states it needs no translation and no link,
        // so its bytes are the plan's and are never measured to choose a case.
        match mesh_stage.container {
            ShaderContainer::HostDxil => Ok((StageBytes::Plan(mesh_stage.bytes), None)),
            ShaderContainer::Console => {
                if pixel.mesh_limit {
                    // The base program's native replacement, if there were
                    // one, has no limited form: never drawn without it.
                    super::replace::refuse_listed(&stage_key::source_key(mesh_stage.bytes, PixelForm::default()))?;
                }
                let (host, key) = translate_stage_at(mesh_stage.stage, mesh_stage.bytes, pixel, console(inputs.mesh)?)?;
                Ok((StageBytes::Host(host.dxil), Some(key)))
            }
            ShaderContainer::Unknown => Err(refusal("shader-container-unknown")),
        }
    }

    /// Every emitter call of one build (see the type text).
    fn emit(
        mesh_stage: ShaderBytecode<'a>,
        pixel_stage: Option<ShaderBytecode<'a>>,
        pixel: PixelForm,
        inputs: &super::mesh_memo::Inputs,
    ) -> Result<Self> {
        // Linking is the translator's answer: a mesh whose outputs are more
        // than D3D12 has room for is refused by [`NEEDS_LINK`], and the pair is
        // made from the console programs, each with what the other reads.
        match Self::probe(mesh_stage, pixel, inputs) {
            Ok((mesh, mesh_key)) => Self::unlinked(mesh, mesh_key, pixel_stage, pixel, inputs),
            Err(Error::Unsupported { shape: NEEDS_LINK, .. }) => Self::linked_pair(mesh_stage, pixel_stage, pixel, inputs),
            Err(error) => Err(error),
        }
    }

    /// A mesh that does not link: the pixel stage in its plain form.
    fn unlinked(
        mesh: StageBytes<'a>,
        mesh_key: Option<super::super::prepare::precreate::StageKey>,
        pixel_stage: Option<ShaderBytecode<'a>>,
        pixel: PixelForm,
        inputs: &super::mesh_memo::Inputs,
    ) -> Result<Self> {
        let (pixel, pixel_key) = match pixel_stage {
            Some(stage) => {
                let (bytes, key) = StageBytes::pixel_keyed(stage, None, inputs.pixel, pixel)?;
                (Some(bytes), key)
            }
            None => (None, None),
        };
        Ok(Self { mesh, pixel, keys: [mesh_key, pixel_key], sources: [None; 2], #[cfg(test)] linked: false })
    }

    /// A mesh that links: the pixel in linked form, the mesh re-emitted
    /// against it.
    fn linked_pair(
        mesh_stage: ShaderBytecode<'a>,
        pixel_stage: Option<ShaderBytecode<'a>>,
        pixel: PixelForm,
        inputs: &super::mesh_memo::Inputs,
    ) -> Result<Self> {
        let limit = pixel.mesh_limit;
        // The pixel stage's input signature is the link input: a console pixel
        // is translated once in linked form, a host-DXIL pixel is its own.
        // The linked pair is re-emitted from the console programs: a stage
        // with a native replacement has no linked form and stops by name
        // rather than silently losing its replacement.
        if mesh_stage.container == ShaderContainer::Console {
            super::replace::refuse_listed(&console_source(inputs.mesh)?)?;
        }
        if let Some(stage) = pixel_stage.as_ref()
            && stage.container == ShaderContainer::Console
        {
            super::replace::refuse_listed(&console_source(inputs.pixel.ok_or_else(|| refusal("shader-stage-identity-missing"))?)?)?;
        }
        let (pixel, pixel_key) = match pixel_stage {
            Some(stage) => {
                let (bytes, key) = StageBytes::pixel_keyed(stage, Some(inputs), inputs.pixel, pixel)?;
                (Some(bytes), key)
            }
            None => (None, None),
        };
        // The console mesh, with only the outputs the pixel stage reads.
        let pixel_bytes = pixel.as_ref().map(StageBytes::bytes);
        let key = inputs.linked_mesh_key();
        if mesh_stage.container == ShaderContainer::Console {
            super::own_rows::proven(mesh_stage.bytes).map_err(|error| stopped(&key, &error))?;
        }
        let (linked, mesh_key) = super::mesh_memo::linked(&key, ShaderStage::Mesh, || {
            let source = console(inputs.mesh).unwrap_or_default();
            super::emit_panic::scope("link mesh", &source, mesh_stage.bytes.len(), || {
                translator::linked_mesh(mesh_stage.bytes, pixel_bytes, limit)
            })
        })
        .map_err(|error| stopped(&key, &error))?;
        Ok(Self { mesh: StageBytes::Host(linked), pixel, keys: [mesh_key, pixel_key], sources: [None; 2], #[cfg(test)] linked: true })
    }

    pub(in crate::pipeline) fn mesh(&self) -> &[u8] {
        self.mesh.bytes()
    }

    /// Whether the mesh was re-emitted against the pixel stage's inputs.
    #[cfg(test)]
    pub(in crate::pipeline) fn linked(&self) -> bool {
        self.linked
    }

    pub(in crate::pipeline) fn pixel(&self) -> Option<&[u8]> {
        self.pixel.as_ref().map(StageBytes::bytes)
    }

    /// The stage-store keys of the final mesh and pixel stages, for the
    /// pre-create list; `None` for a stage the store does not hold.
    pub(in crate::pipeline) fn keys(&self) -> [Option<super::super::prepare::precreate::StageKey>; 2] {
        self.keys
    }
}

/// The console sources of a mesh plan's stages for the pre-create list
/// ([`super::super::prepare::precreate::MeshSource`]): each container's default-form
/// translation key and the pixel form. `None` when the mesh or the pixel
/// stage is not a console container (host DXIL is not built again).
///
/// Runs once per recorded create, never on a held pipeline: two hashes of the
/// containers.
pub(in crate::pipeline) fn mesh_source(stages: &[ShaderBytecode<'_>], form: PixelForm) -> Option<super::super::prepare::precreate::MeshSource> {
    let mesh = stages.iter().find(|s| s.stage == ShaderStage::Mesh)?;
    if mesh.container != ShaderContainer::Console {
        return None;
    }
    let pixel = match stages.iter().find(|s| s.stage == ShaderStage::Pixel) {
        Some(p) if p.container == ShaderContainer::Console => Some(stage_key(p.bytes, PixelForm::default())),
        // The masked variant of a depth-only pass: the host depth pixel,
        // built again from the masked form ([`prepare_mesh_stages`]).
        Some(p) if form.quad_mask && p.container == ShaderContainer::HostDxil && super::super::variant::masked::is_mesh_depth_pixel(p.bytes) => {
            None
        }
        Some(_) => return None,
        None => None,
    };
    Some(super::super::prepare::precreate::MeshSource {
        mesh: stage_key(mesh.bytes, PixelForm::default()),
        pixel,
        form: [form.force_z_order, form.quad_mask],
        mask_early: form.mask_early,
        limit: form.mesh_limit,
    })
}

/// Builds the final stages of a mesh create from its console containers,
/// as the create does ([`MeshStages::build`]):
/// the probe translation, the link test, the linked pixel and mesh forms or
/// the pixel translation in `form`. Each result goes to the stage store under
/// the key the create names it by, so the pre-create walk finds it. Used by
/// the boot precompile for the listed mesh creates and the masked mesh
/// variants it derives; the answer is the stage-store keys of the final
/// mesh and pixel stages (`None` for one the store does not keep), or the
/// create's own refusal for a pair it cannot build.
///
/// A masked form without a pixel container is a depth-only pass's variant:
/// its pixel stage is the host depth pixel the variant create adds
/// ([`super::super::variant::masked::depth_pixel`] at row 0, a mesh pair links by semantic).
pub(in crate::pipeline) fn prepare_mesh_stages(
    mesh: &[u8],
    pixel: Option<&[u8]>,
    form: PixelForm,
) -> Result<[Option<super::super::prepare::precreate::StageKey>; 2]> {
    let depth = match pixel {
        None if form.quad_mask => Some(super::super::variant::masked::depth_pixel(0).map_err(refusal)?),
        _ => None,
    };
    let mesh_stage = ShaderBytecode { stage: ShaderStage::Mesh, bytes: mesh, container: ShaderContainer::Console };
    let pixel_stage = match (pixel, depth.as_deref()) {
        (Some(bytes), _) => Some(ShaderBytecode { stage: ShaderStage::Pixel, bytes, container: ShaderContainer::Console }),
        (None, Some(bytes)) => Some(ShaderBytecode { stage: ShaderStage::Pixel, bytes, container: ShaderContainer::HostDxil }),
        (None, None) => None,
    };
    let inputs = super::mesh_memo::Inputs::of(&mesh_stage, pixel_stage.as_ref(), form).map_err(refusal)?;
    MeshStages::emit(mesh_stage, pixel_stage, form, &inputs).map(|stages| stages.keys())
}

impl<'a> StageBytes<'a> {
    /// Plan stage `stage` in the form the create needs.
    ///
    /// `link` picks the console pixel's linked translation. A host-DXIL stage
    /// is never translated: its bytes are the pixel's input signature whether
    /// or not the mesh links.
    #[cfg(test)]
    pub(in crate::pipeline) fn pixel(stage: ShaderBytecode<'a>, link: bool, pixel: PixelForm) -> Result<Self> {
        let inputs = if link {
            Some(super::mesh_memo::Inputs::of(&stage, Some(&stage), pixel).map_err(refusal)?)
        } else {
            None
        };
        let id = super::mesh_memo::StageId::of(&stage, pixel).map_err(refusal)?;
        Self::pixel_keyed(stage, inputs.as_ref(), Some(id), pixel).map(|(bytes, _)| bytes)
    }

    /// [`Self::pixel`] with the stage-store key the result is kept under.
    /// `link` carries the build's inputs when the console pixel links: its
    /// linked form is kept under [`super::mesh_memo::Inputs::linked_pixel_key`].
    /// `id` is the stage's identity in `pixel` ([`super::mesh_memo::StageId::of`]).
    fn pixel_keyed(
        stage: ShaderBytecode<'a>,
        link: Option<&super::mesh_memo::Inputs>,
        id: Option<super::mesh_memo::StageId>,
        pixel: PixelForm,
    ) -> Result<(Self, Option<super::super::prepare::precreate::StageKey>)> {
        match stage.container {
            ShaderContainer::HostDxil => Ok((Self::Plan(stage.bytes), None)),
            ShaderContainer::Console => match link {
                Some(inputs) => {
                    let linked = inputs.linked_pixel_key().ok_or_else(|| refusal("shader-container-unknown"))?;
                    super::own_rows::proven(stage.bytes).map_err(|error| stopped(&linked, &error))?;
                    let (host, key) = super::mesh_memo::linked(&linked, ShaderStage::Pixel, || {
                        let source = id.and_then(|id| console(id).ok()).unwrap_or_default();
                        super::emit_panic::scope("link pixel", &source, stage.bytes.len(), || translator::linked_pixel(stage.bytes, pixel))
                    })
                    .map_err(|error| stopped(&linked, &error))?;
                    Ok((Self::Host(host), key))
                }
                None => {
                    let key = console(id.ok_or_else(|| refusal("shader-stage-identity-missing"))?)?;
                    let (host, key) = translate_stage_at(stage.stage, stage.bytes, pixel, key)?;
                    Ok((Self::Host(host.dxil), Some(key)))
                }
            },
            ShaderContainer::Unknown => Err(refusal("shader-container-unknown")),
        }
    }
}

/// One pipeline-state stream subobject: its type word and its payload.
///
/// Laid out as `d3dx12.h`'s `CD3DX12_PIPELINE_STATE_STREAM_SUBOBJECT`
/// (`alignas(void*)`): the four-byte type word first, the payload at the next
/// offset its own alignment allows, and the whole subobject aligned to a
/// pointer. D3D12's walk steps each subobject by `4 + size_of::<T>()` (with the
/// payload's padding) rounded up to 8; a subobject aligned only to its payload
/// (a 4-aligned blend or depth desc) ends 4 bytes early and the runtime reads
/// the next type word in the padding ("Unknown Subobject Type").
#[repr(C, align(8))]
pub(in crate::pipeline) struct Sub<T>(pub(in crate::pipeline) D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, pub(in crate::pipeline) T);

/// The stage-store key of a console stage's identity; a host identity for a
/// stage the plan marks as a console container is refused by name.
/// The source identity of a console stage ([`stage_key::source_key`] in the
/// stage's form): what the replacement table is keyed by.
fn console_source(id: super::mesh_memo::StageId) -> Result<[u8; 32]> {
    match id {
        super::mesh_memo::StageId::Console(source) => Ok(source),
        super::mesh_memo::StageId::Host(_) => Err(refusal("shader-stage-identity-missing")),
    }
}

/// The stage-store key of a console stage: its source identity under this
/// host's settings ([`stage_key::host_key`]).
fn console(id: super::mesh_memo::StageId) -> Result<super::super::prepare::precreate::StageKey> {
    console_source(id).map(|source| stage_key::host_key(&source))
}
