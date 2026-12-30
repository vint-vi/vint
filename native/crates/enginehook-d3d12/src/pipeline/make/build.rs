use super::super::*;
use super::book::{self, Built, Name};
use super::super::prepare::compiling::Stages;
use super::create::Asked;
use super::ids::Ids;
use super::super::prepare::precreate::Listing;

/// The host input elements of `layout` and the NUL-terminated semantic names
/// they point at (`semantic-name-nul` for a name with an inner NUL). The
/// names must outlive every use of the elements.
fn host_input_layout(layout: &[InputElement<'_>]) -> Result<(Vec<CString>, Vec<D3D12_INPUT_ELEMENT_DESC>)> {
    let names = layout
        .iter()
        .map(|element| CString::new(element.semantic_name).map_err(|_| refusal("semantic-name-nul")))
        .collect::<Result<Vec<_>>>()?;
    let elements = layout
        .iter()
        .zip(names.iter())
        .map(|(element, name)| D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(name.as_ptr().cast()),
            SemanticIndex: element.semantic_index,
            Format: element.format,
            InputSlot: element.input_slot,
            AlignedByteOffset: element.aligned_byte_offset,
            InputSlotClass: element.input_slot_class,
            InstanceDataStepRate: element.instance_data_step_rate,
        })
        .collect();
    Ok((names, elements))
}

impl Pipeline {
    /// Creates the graphics pipeline state `plan` names on `device` through
    /// `ID3D12Device::CreateGraphicsPipelineState`.
    ///
    /// The plan is checked first; a refusal names the shape and no host object
    /// is created. The D3D12 description is filled field for field from the
    /// plan; the input semantic names are copied into one CString each and
    /// pointer into the input-element array, both kept alive until the host
    /// call returns.
    pub fn create_graphics(
        device: &ID3D12Device,
        plan: &GraphicsPipelinePlan<'_>,
    ) -> Result<Self> {
        Self::create_graphics_as(device, plan, None, None)
    }

    /// [`Self::create_graphics`], with the stage-store keys of plan stages
    /// the caller already translated (`given`, plan order), for the pre-create
    /// list, and the name of the pipeline when it is a variant of a base
    /// ([`Name::of`]). A create without them translates its console stages and
    /// names itself.
    pub(in crate::pipeline) fn create_graphics_as(
        device: &ID3D12Device,
        plan: &GraphicsPipelinePlan<'_>,
        given: Option<&[Option<super::super::prepare::precreate::StageKey>]>,
        name: Option<Name>,
    ) -> Result<Self> {
        plan.check()?;
        let ids = Ids::of(plan.stages, plan.pixel);
        let name = name.or_else(|| super::recipe::graphics(plan, &ids));
        Self::create_named(device, plan, &ids, given, name)
    }

    /// [`Self::create_graphics`] for the title's own create: `None`, with
    /// nothing done, when it is to be answered "not yet"
    /// ([`super::super::prepare::deferred::not_yet`]).
    pub fn create_asked(device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>) -> Result<Option<Self>> {
        plan.check()?;
        let ids = Ids::of(plan.stages, plan.pixel);
        let name = super::recipe::graphics(plan, &ids);
        // One that the process made already is answered from the book: putting it
        // off would save nothing. Asked first, because "not yet" is also told to
        // the seam that runs the title's create.
        let held = |name: &Name| super::book::of(device).is_some_and(|book| book.base(name.key).is_some());
        if name.as_ref().is_some_and(|name| !held(name) && super::super::prepare::deferred::not_yet(name.key.0)) {
            return Ok(None);
        }
        Self::create_named(device, plan, &ids, None, name).map(Some)
    }

    /// The pipeline of a checked plan whose stages are `ids`.
    fn create_named(
        device: &ID3D12Device,
        plan: &GraphicsPipelinePlan<'_>,
        ids: &Ids,
        given: Option<&[Option<super::super::prepare::precreate::StageKey>]>,
        name: Option<Name>,
    ) -> Result<Self> {
        // VINT, 2026-12-30. The output and calibration are full-screen pixel
        // passes. Keep the original VS, raster state and title descriptor heap.
        if !plan.pixel.quad_mask && let Some((index, stage)) = plan.stages.iter().enumerate()
            .find_map(|(i, stage)| crate::hdr::replacement(stage).map(|replacement| (i, replacement)))
        {
            super::root_layout::check_stage(plan.root_signature.raw(), super::root_layout::visibility(stage.stage),
                stage.bytes, blake3::hash(stage.bytes).as_bytes())?;
            let mut stages = plan.stages.to_vec();
            stages[index] = stage;
            let mapped = GraphicsPipelinePlan { stages: &stages, ..*plan };
            // A host stage cannot match the console source a second time.
            return Self::create_graphics_as(device, &mapped, None, None);
        }
        #[cfg(feature = "shader-capture")]
        let name = name.filter(|_| !crate::measure::capture::wanted(plan.stages));
        // Named by the plan: one the process made before is answered here,
        // before any stage is read or a description is built.
        let pso = book::pipeline(device, name.as_ref(), || {
            // A mesh plan has no field in `D3D12_GRAPHICS_PIPELINE_STATE_DESC`,
            // so it is created from the host pipeline-state stream. The routing
            // is before any translation: that path owns the emitter order,
            // including the console mesh's probe translation and the linked
            // re-emit that a program needing the pixel stage's inputs takes.
            if plan.stages.iter().any(|shader| shader.stage == ShaderStage::Mesh) {
                Self::build_mesh(device, plan, ids, name.as_ref())
            } else {
                Self::build_graphics(device, plan, ids, given, name.as_ref())
            }
        })?;
        // VINT, 2026-12-30. Identify title stages on cache hits as well as fresh builds.
        crate::ray_regeneration::pipeline(&pso, plan.stages);
        Ok(Pipeline { pso, inputs: name.map(|name| name.key.0) })
    }

    /// The driver's pipeline of a vertex or rectangle-list plan.
    fn build_graphics(
        device: &ID3D12Device,
        plan: &GraphicsPipelinePlan<'_>,
        ids: &Ids,
        given: Option<&[Option<super::super::prepare::precreate::StageKey>]>,
        name: Option<&Name>,
    ) -> Result<Built> {
        let (_names, elements) = host_input_layout(plan.input_layout)?;
        let input_layout = D3D12_INPUT_LAYOUT_DESC {
            pInputElementDescs: if elements.is_empty() {
                std::ptr::null()
            } else {
                elements.as_ptr()
            },
            NumElements: elements.len() as u32,
        };

        let empty = D3D12_SHADER_BYTECODE::default();
        // The seam's fact: which stages still carry a console container. The
        // translator runs once here, before the description is filled, and its
        // results stay alive until the host call returns.
        let translated = TranslatedStages::build(plan.stages, plan.pixel, ids)?;
        translated.check_bindings(plan.root_signature.raw(), plan.stages)?;
        let mut vs = empty;
        let mut ps = empty;
        let mut gs = empty;
        // The pre-create list's keys: every stage must have one, or the
        // create is not one the list can rebuild.
        let mut keys = super::super::prepare::precreate::GraphicsKeys {
            rect_list: plan.rect_list,
            masked: plan.pixel.quad_mask,
            mask_early: plan.pixel.mask_early,
            bounds: plan.depth_bounds,
            ..Default::default()
        };
        let mut keyed = true;
        for (index, shader) in plan.stages.iter().enumerate() {
            let bytes = translated.bytecode(index, shader);
            let bytecode = D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            };
            let key = translated.key(index).or_else(|| given.and_then(|g| g.get(index).copied().flatten()));
            // The masked variant's keyless pixel is the host depth pixel (a
            // host pixel has no masked form, `variant::masked::sources`): listed
            // without a key, rebuilt by the walk from the pre-raster stage.
            let depth_pixel = shader.stage == ShaderStage::Pixel && plan.pixel.quad_mask && given.is_some() && key.is_none();
            keys.depth_pixel |= depth_pixel;
            keyed &= key.is_some() || depth_pixel;
            match shader.stage {
                ShaderStage::Vertex => (vs, keys.vs) = (bytecode, key),
                ShaderStage::Pixel => (ps, keys.ps) = (bytecode, key),
                ShaderStage::Geometry => (gs, keys.gs) = (bytecode, key),
                // `check` refused every other stage before this loop; the
                // named refusal is repeated here so no stage is ever dropped
                // silently.
                ShaderStage::Hull | ShaderStage::Domain => {
                    return Err(refusal("shader-stage-unported"));
                }
                ShaderStage::Compute => return Err(refusal("stage-not-in-pipeline")),
                // A mesh plan returned above; this arm keeps the match total
                // and refuses a shape the routing missed rather than dropping
                // the stage.
                ShaderStage::Mesh => return Err(refusal("mesh-stage-routing")),
            }
        }
        // A rectangle-list plan's geometry slot is the host stage that
        // completes each rectangle (`check` refused a title GS beside it). It
        // is emitted from the final vertex and pixel stages' signatures, and
        // stays alive until the host call returns.
        let rect_gs = if plan.rect_list {
            let stage = |wanted| plan.stages.iter().enumerate().find(|(_, s)| s.stage == wanted);
            let (index, vertex) = stage(ShaderStage::Vertex).ok_or(refusal("graphics-stage-missing"))?;
            let pixel = stage(ShaderStage::Pixel).map(|(index, pixel)| translated.bytecode(index, pixel));
            Some(super::rect::geometry_stage(translated.bytecode(index, vertex), pixel)?)
        } else {
            None
        };
        if let Some(host) = &rect_gs {
            gs = D3D12_SHADER_BYTECODE { pShaderBytecode: host.as_ptr().cast(), BytecodeLength: host.len() };
        }

        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: `plan.root_signature` is a live `RootSignature` borrowed
            // for this call and its COM reference outlives the call; the
            // descriptor copies only the raw pointer for the duration of the
            // host call and `ManuallyDrop` keeps the binding from releasing
            // it.
            pRootSignature: unsafe { std::mem::transmute_copy(plan.root_signature.raw()) },
            VS: vs,
            PS: ps,
            DS: empty,
            HS: empty,
            GS: gs,
            // The plan named no stream output: `check` refused any request.
            StreamOutput: D3D12_STREAM_OUTPUT_DESC::default(),
            BlendState: plan.blend_state,
            SampleMask: plan.sample_mask,
            RasterizerState: plan.rasterizer_state,
            DepthStencilState: plan.depth_stencil_state,
            InputLayout: input_layout,
            IBStripCutValue: plan.strip_cut_value,
            PrimitiveTopologyType: plan.topology,
            NumRenderTargets: plan.num_render_targets,
            RTVFormats: plan.render_target_formats,
            DSVFormat: plan.dsv_format,
            SampleDesc: plan.sample_desc,
            NodeMask: plan.node_mask,
            // The plan named no cached PSO: `check` refused any request.
            CachedPSO: D3D12_CACHED_PIPELINE_STATE::default(),
            Flags: plan.flags,
        };
        // The record the walk makes the masked variant of this base from: its
        // pixel is this one's masked form behind these very stages.
        let masked_pixel = || super::super::variant::masked::listed_pixel(plan, |index| translated.bytecode(index, &plan.stages[index]));
        let listing = |key: &_| Listing::graphics(key, &desc, keyed.then_some(&keys), masked_pixel);
        let asked = Asked::of(plan, |links: &_| super::super::variant::masked_job::ahead(device, plan, name, links));
        // `names`, `elements`, the shader bytes and the root signature all
        // outlive this call.
        let built = if plan.depth_bounds {
            super::bounds::create(device, &desc, listing, asked)?
        } else {
            super::create::graphics(device, &desc, listing, asked)?
        };
        #[cfg(feature = "shader-capture")]
        super::super::measure::captured::note_graphics(&built.pso, plan, &translated, rect_gs.as_deref());
        Ok(built)
    }

    /// Creates the compute pipeline state `plan` names on `device` through
    /// `ID3D12Device::CreateComputePipelineState`.
    ///
    /// The plan is checked first; a refusal names the shape and no host object
    /// is created. The D3D12 description is filled field for field from the
    /// plan.
    pub fn create_compute(device: &ID3D12Device, plan: &ComputePipelinePlan<'_>) -> Result<Self> {
        plan.check()?;
        // VINT, 2026-12-30. Replace the two HDR LUT builders before cache
        // lookup, only on a root meeting the native shader's full contract.
        if let Some(stage) = crate::hdr::replacement(&plan.stage) {
            super::root_layout::check_stage(plan.root_signature.raw(), super::root_layout::ANY_STAGE,
                stage.bytes, blake3::hash(stage.bytes).as_bytes())?;
            return Self::create_compute(device, &ComputePipelinePlan {stage, ..*plan});
        }
        // As `create_graphics_as`.
        let ids = Ids::of(std::slice::from_ref(&plan.stage), PixelForm::default());
        let name = super::recipe::compute(plan, &ids);
        #[cfg(feature = "shader-capture")]
        let name = name.filter(|_| !crate::measure::capture::wanted(std::slice::from_ref(&plan.stage)));
        let pso = book::pipeline(device, name.as_ref(), || Self::build_compute(device, plan, &ids))?;
        crate::ray_regeneration::pipeline(&pso, std::slice::from_ref(&plan.stage));
        Ok(Pipeline { pso, inputs: name.map(|name| name.key.0) })
    }

    /// The driver's pipeline of a compute plan.
    fn build_compute(device: &ID3D12Device, plan: &ComputePipelinePlan<'_>, ids: &Ids) -> Result<Built> {
        // One stage, so at most one translation, under the key `ids` took;
        // it stays alive until the host call returns.
        let host = if plan.stage.needs_translation() {
            let key = super::ids::console_key(ids, 0)?;
            Some(super::super::stage::translate::translate_stage_at(plan.stage.stage, plan.stage.bytes, PixelForm::default(), key)?)
        } else {
            None
        };
        // Outside any pixel scope the store key is the translation key.
        let key = host.as_ref().map(|(_, key)| *key);
        let host = host.map(|(host, _)| host);
        if let (Some(host), Some(key)) = (&host, &key) {
            super::root_layout::check_stage(plan.root_signature.raw(), super::root_layout::ANY_STAGE, &host.dxil, key)?;
        }
        let cs: &[u8] = match &host {
            Some(host) => &host.dxil[..],
            None => plan.stage.bytes,
        };
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            // SAFETY: `plan.root_signature` is a live `RootSignature` borrowed
            // for this call and its COM reference outlives the call; the
            // descriptor copies only the raw pointer for the duration of the
            // host call and `ManuallyDrop` keeps the binding from releasing
            // it.
            pRootSignature: unsafe { std::mem::transmute_copy(plan.root_signature.raw()) },
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: cs.as_ptr().cast(),
                BytecodeLength: cs.len(),
            },
            NodeMask: plan.node_mask,
            // The plan named no cached PSO: `check` refused any request.
            CachedPSO: D3D12_CACHED_PIPELINE_STATE::default(),
            Flags: plan.flags,
        };
        // The compute shader bytes and root signature outlive this call.
        let built = super::create::compute(device, &desc, Stages::Plan(std::slice::from_ref(&plan.stage)), key)?;
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_pipeline(&built.pso, plan.root_signature.raw(), std::slice::from_ref(&plan.stage), vec![("cs", cs)], None);
        Ok(built)
    }

    /// Creates the mesh pipeline state `plan` names through
    /// `ID3D12Device2::CreatePipelineState` and the host pipeline-state stream.
    ///
    /// `D3D12_GRAPHICS_PIPELINE_STATE_DESC` has no mesh stage, so a plan whose
    /// stages include [`ShaderStage::Mesh`] takes the stream form: the root
    /// signature, the mesh stage, the pixel stage when the plan names one, the
    /// fixed-function state, the render-target array, the depth format, the
    /// sample description, the topology, the node mask and the flags. A mesh
    /// pipeline has no input assembler, so none is named: elements
    /// beside a program with an empty input signature feed nothing, beside any
    /// other they are `mesh-input-layout`; a vertex or geometry stage beside it is
    /// `mesh-with-vertex` / `mesh-with-geometry`.
    ///
    /// Translation order, stage by stage:
    ///
    /// - A console mesh is translated by itself. The translator reads from the
    ///   program whether D3D12 has room for all its outputs; when it has, that
    ///   translation is the bytecode the PSO receives.
    /// - When it has not (`stage::translator::NEEDS_LINK`), the pixel stage is
    ///   translated in linked form (`stage::translator::linked_pixel`) and the mesh
    ///   again with only the outputs that one reads
    ///   (`stage::translator::linked_mesh`).
    /// - A mesh stage the plan already holds as host DXIL is **final**: the
    ///   plan states it needs no translation and no link, so its bytes go to
    ///   the device as they stand. They are never measured against the link
    ///   budget, because that would decide the case from payload tables; a
    ///   stage whose program would need the link must not be offered as final
    ///   by the seam that produced it.
    /// - A console pixel is translated once, linked or unlinked. A host-DXIL
    ///   pixel is never translated: its DXIL's own input signature is the link
    ///   input.
    fn build_mesh(device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>, ids: &Ids, name: Option<&Name>) -> Result<Built> {
        let state = super::mesh_stream::MeshState::of(plan);
        let root = plan.root_signature.raw();
        // Every emitter call (or stage-store read) happens here, device-free,
        // and its results stay alive until the host call returns.
        // `create_graphics_as` checked the plan before routing it here.
        let stages = enginehook_telemetry::timed!(super::super::prepare::compiling::MESH_STAGES, MeshStages::build(plan.stages, plan.pixel, ids))?;
        stages.check_bindings(root, plan.stages)?;
        // The stream holds raw copies of the root signature and the stage
        // pointers; the plan's root and `stages` outlive the host call.
        let mut stream = super::mesh_stream::stream(root, stages.mesh(), stages.pixel(), &state);
        let desc = super::mesh_stream::desc(&mut stream);
        let device2: ID3D12Device2 = device.cast().map_err(|_| {
            Error::Unsupported {
                step: Step::Pipeline,
                shape: "mesh-needs-device2",
            }
        })?;
        let key = super::mesh_stream::key(root, stages.mesh(), stages.pixel(), &state);
        let shape = super::super::prepare::compiling::Shape {
            kind: "mesh",
            bytes: [stages.mesh().len(), stages.pixel().map_or(0, <[u8]>::len), 0],
            stages: Stages::Plan(plan.stages),
            form: Some(plan.pixel.into()),
        };
        let keys = stages.keys();
        // The masked variant of a depth-only pass carries the host depth
        // pixel (`variant::masked::sources`): listed by its form, not by a key.
        let pixel = match plan.stages.iter().find(|shader| shader.stage == ShaderStage::Pixel) {
            None => super::super::prepare::precreate::MeshPixel::None,
            Some(shader)
                if plan.pixel.quad_mask
                    && shader.container == ShaderContainer::HostDxil
                    && super::super::variant::masked::is_mesh_depth_pixel(shader.bytes) =>
            {
                super::super::prepare::precreate::MeshPixel::Depth
            }
            Some(_) => super::super::prepare::precreate::MeshPixel::Keyed,
        };
        let listing = Listing::mesh(&key, root, keys, pixel, &state, || super::super::stage::translate::mesh_source(plan.stages, plan.pixel));
        let ahead = |links: &_| super::super::variant::masked_job::ahead(device, plan, name, links);
        let built = super::create::stream(device, &device2, Some(root), key, &desc, shape, listing, ahead)?;
        #[cfg(feature = "shader-capture")]
        super::super::measure::captured::note_mesh(&built.pso, plan, stages.mesh(), stages.pixel());
        Ok(built)
    }

    /// The key of this pipeline in the process's book ([`super::book`]), if its
    /// create had one.
    pub fn inputs(&self) -> Option<u128> {
        self.inputs
    }

    /// The host pipeline state handle, for a host API that binds one.
    pub fn raw(&self) -> &ID3D12PipelineState {
        &self.pso
    }
}
