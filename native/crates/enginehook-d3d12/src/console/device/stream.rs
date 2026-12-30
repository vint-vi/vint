use super::*;

// The title's PSO creates (slots 0x2b0 / 0x1f0), timed: translation (or a
// store hit), root signature and the driver compile together.
enginehook_telemetry::counters! {
    pub PSO_GRAPHICS_CREATE = "pipeline/create-graphics";
    pub PSO_COMPUTE_CREATE = "pipeline/create-compute";
}

/// The 0x2B0 console stream record: `{u64 size, *const u8 stream}` at the call.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct PipelineStreamRecord {
    pub(super) size: u64,
    pub(super) stream: *const u8,
}

/// `CreateRootSignature(node_mask, blob, size, iid, out)`.
///
/// The blob is the PC serialized root signature the engine's own builder made;
/// the plan reads and checks exactly that (`RootSignaturePlan`). The host
/// object cannot be returned yet: the engine-visible root-signature object the
/// tree node holds and the list binds (`0x110`/`0x108`) have no ported shape,
/// so the slot stops after the check with that named fact.
pub(super) extern "system" fn create_root_signature(
    this: This,
    node_mask: u32,
    blob: *const u8,
    size: u64,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if !object::is(iid, &[ROOT_SIGNATURE_IID]) {
        count_refused();
        stop("root-signature-iid");
    }
    let bytes: &[u8] = if blob.is_null() || size == 0 {
        &[]
    } else {
        // SAFETY: the title passes the blob pointer and size it serialized.
        unsafe { std::slice::from_raw_parts(blob, size as usize) }
    };
    let plan = match RootSignaturePlan::from_serialized(bytes) {
        // The slot's own node mask is the one the host create uses.
        Ok(mut plan) => {
            plan.node_mask = node_mask;
            plan
        }
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this))]);
        }
    };
    if let Err(error) = plan.check() {
        count_refused();
        stop_error(&error, &[("this", ptr(this))]);
    }
    // The host signature the translated stages read: the title's parameters
    // at their indices, re-declared at the translator's registers, tables as
    // one heap-offset word, heap indexing on, plus one CBV table per title
    // view table (`pipeline/make/derived_root.rs`, `table_cbv_param.rs`).
    let (derived, words_param, table_cbvs) = match crate::pipeline::derive_root_signature(plan.blob) {
        Ok(derived) => derived,
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this))]);
        }
    };
    // The masked pixel variant's quad-mask constant, appended after the
    // engine's parameters (their indices unchanged): `pipeline/variant/mask_param.rs`.
    let (blob, mask_param) = match crate::pipeline::append_mask_param(&derived) {
        Ok(appended) => appended,
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this))]);
        }
    };
    // The limited mesh draw's record address (`pipeline/variant/mesh_limit_param.rs`).
    let (blob, mesh_limit_param) = match crate::pipeline::append_mesh_limit_param(&blob) {
        Ok(appended) => appended,
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this))]);
        }
    };
    let plan = RootSignaturePlan { blob: &blob, ..plan };
    // The blob is the PC versioned signature the title's function serialized with
    // `D3D12SerializeVersionedRootSignature`, so this is the host create and no
    // console decode. The host object is owned by the engine-visible object that
    // is handed out, and its release drops both.
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("root-signature-device");
    };
    let root = match RootSignature::create(device.device(), &plan) {
        Ok(root) => root,
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this))]);
        }
    };
    count_applied();
    let object = RootSignatureObject::new(root, mask_param, words_param, table_cbvs).with_mesh_limit_param(mesh_limit_param);
    object.publish(iid, out)
}

/// `CreatePipelineState` (`0x2B0`), the console stream form.
///
/// The record is the documented `{0x2B0, stream}`. The engine writes the stream's type words and
/// payloads at fixed offsets, and the stage, root signature and input-layout fields are pointers into
/// the engine's own objects:
///
/// | stream offset | pointer |
/// |---:|---|
/// | `+0x268`, `+0x270` | the input-layout element array and its count |
///
/// The root signature resolves to the host signature that object owns (this
/// device created it at slot `0x80`); each non-empty stage is the console
/// container the translator takes; the input layout's elements are copied with
/// their semantic names. Everything else in the stream is the value-side state
/// the decoder reads at its own offset. A pointer field that is not the shape
/// the note names, or a stream whose length is not `0x2B0`, is a named stop.
pub(super) extern "system" fn create_pipeline_stream(
    this: This,
    record: *const PipelineStreamRecord,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let Some(record) = (unsafe { record.as_ref() }) else {
        count_refused();
        stop("pipeline-stream-desc");
    };
    if record.size != pipeline_stream::GRAPHICS_STREAM_BYTES as u64 {
        count_refused();
        stop("pipeline-stream-shape");
    }
    if record.stream.is_null() {
        count_refused();
        stop("pipeline-stream-missing");
    }
    if !object::is(iid, &[PIPELINE_IID]) {
        count_refused();
        stop("pipeline-iid");
    }
    // A null out has nowhere to publish the object, and the host PSO would be
    // created and dropped for nothing: the answer is `E_POINTER`, before the
    // create.
    if out.is_null() {
        count_refused();
        stop("pipeline-stream-out");
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("pipeline-stream-device");
    };
    // The pixel shader object's force flag, read by the engine's PSO decision
    // that runs this create (adapter seam `create/pipeline-ps-order`). Without it
    // the create would guess a translator input: named stop.
    let Some(force_z_order) = crate::pipeline::pixel_shader_force() else {
        count_refused();
        stop("pipeline-pixel-shader-unscoped");
    };
    // SAFETY: the title passes its own 0x2B0-byte stream at the documented
    // pointer, and the length was checked above.
    let stream: &[u8] =
        unsafe { std::slice::from_raw_parts(record.stream.cast::<u8>(), record.size as usize) };
    let pointers = match pipeline_stream::stream_pointers(stream) {
        Ok(pointers) => pointers,
        Err(refusal) => {
            count_refused();
            stop(refusal.shape());
        }
    };

    // The root signature: the engine object at `+0x08` is the one this device
    // published, and its host signature is what the plan binds.
    let Some(root_object) = RootSignatureObject::from_console_pointer(pointers.root_signature) else {
        count_refused();
        stop("pipeline-root-signature-shape");
    };
    let root = RootSignature::borrowed(root_object.host());

    // The stage bytecode: only the slots the stream filled are stages, and the
    // type word in each slot names the stage (slot 0 is vertex *or* mesh).
    let mut stage_bytes: Vec<&[u8]> = Vec::new();
    let mut stages: Vec<(ShaderStage, &[u8])> = Vec::new();
    for slot in &pointers.stages {
        if slot.size == 0 && slot.pointer == 0 {
            // An empty slot is absent, not a stage: the measured stream carries
            // empty DS/HS/GS slots.
            continue;
        }
        if slot.pointer == 0 {
            count_refused();
            stop("shader-unresolved");
        }
        let Some(stage) = slot.stage else {
            count_refused();
            stop("stage-kind-mismatch");
        };
        if slot.size == 0 {
            count_refused();
            stop("shader-size-zero");
        }
        if slot.size > MAX_STAGE_BYTECODE {
            count_refused();
            stop("shader-size-oversize");
        }
        // SAFETY: the stream names its own bytecode allocation, whose length
        // the builder stored beside the pointer, and the length was bounded.
        let bytes =
            unsafe { std::slice::from_raw_parts(slot.pointer as usize as *const u8, slot.size as usize) };
        stage_bytes.push(bytes);
        stages.push((stage, bytes));
    }
    if stages.is_empty() {
        count_refused();
        stop("graphics-stage-missing");
    }
    let stages = stages.as_slice();

    // The input layout: a 32-byte element array, each with its own semantic
    // name. The names are copied so the plan borrows only this frame's bytes.
    let mut names: Vec<std::ffi::CString> = Vec::new();
    let mut rows: Vec<[u32; 7]> = Vec::new();
    if pointers.input_layout_count != 0 {
        if pointers.input_layout == 0 {
            count_refused();
            stop("input-layout-missing");
        }
        let count = pointers.input_layout_count as usize;
        let bytes = count
            .checked_mul(pipeline_stream::INPUT_ELEMENT_BYTES)
            .filter(|bytes| *bytes <= MAX_INPUT_LAYOUT)
            .unwrap_or(0);
        if bytes == 0 {
            count_refused();
            stop("input-layout-shape");
        }
        // SAFETY: the stream's input-layout pointer names the engine's own
        // element array of the count it stored.
        let raw = unsafe {
            std::slice::from_raw_parts(pointers.input_layout as usize as *const u8, bytes)
        };
        for index in 0..count {
            let base = index * pipeline_stream::INPUT_ELEMENT_BYTES;
            let name_pointer =
                u64::from_le_bytes(raw[base..base + 8].try_into().expect("8 bytes"));
            if name_pointer == 0 {
                count_refused();
                stop("input-layout-name");
            }
            // SAFETY: the name is a C string in the engine's own data.
            let name = unsafe { std::ffi::CStr::from_ptr(name_pointer as usize as *const _) };
            let Ok(name) = name.to_str() else {
                count_refused();
                stop("input-layout-name");
            };
            names.push(std::ffi::CString::new(name).expect("no NUL in a C string"));
            let word = |at: usize| u32::from_le_bytes(raw[base + at..base + at + 4].try_into().expect("4 bytes"));
            rows.push([
                word(8),
                word(12),
                word(16),
                word(20),
                word(24),
                word(28),
                0,
            ]);
        }
    }
    let elements: Vec<crate::pipeline::InputElement<'_>> = names
        .iter()
        .zip(rows.iter())
        .map(|(name, row)| crate::pipeline::InputElement {
            semantic_name: name.to_str().expect("utf-8 name"),
            semantic_index: row[0],
            format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(row[1] as i32),
            input_slot: row[2],
            aligned_byte_offset: row[3],
            input_slot_class:
                windows::Win32::Graphics::Direct3D12::D3D12_INPUT_CLASSIFICATION(row[4] as i32),
            instance_data_step_rate: row[5],
        })
        .collect();

    // The decoder reads every value-side field at its own offset and proves
    // the stage sizes and layout count against the stream's own words.
    let decoded = match pipeline_stream::decode_graphics_stream(stream, stages, &elements) {
        Ok(decoded) => decoded,
        Err(refusal) => {
            count_refused();
            if let pipeline_stream::PipelineRefusal::Subobject(kind) = refusal {
                stop_with(refusal.shape(), &[("subobject", Value::U(u64::from(kind)))]);
            }
            stop(refusal.shape());
        }
    };
    let plain = decoded.plan_stages();
    let blend = match crate::pipeline::blend_from_bytes(decoded.blend_payload) {
        Ok(blend) => blend,
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this))]);
        }
    };
    let mut rasterizer = match crate::pipeline::rasterizer_from_bytes(decoded.rasterizer) {
        Ok(rasterizer) => rasterizer,
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this))]);
        }
    };
    cable_raster::settle(&mut rasterizer, &plain, device.device());
    // Where the list sets the depth bias, the title's three values are the
    // object's and the pipeline is its shape's (`pipeline/make/depth_bias`).
    let mut flags = windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAGS(0);
    let bias = crate::pipeline::make::depth_bias::settle(&mut rasterizer, &mut flags, crate::pipeline::make::depth_bias::in_list());
    let (depth, depth_bounds) = match crate::pipeline::depth_stencil_from_bytes(decoded.depth_stencil) {
        Ok(depth) => depth,
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this))]);
        }
    };
    let (formats, dsv) = match decoded.host_formats() {
        Ok(mapped) => mapped,
        Err(refusal) => {
            count_refused();
            stop(refusal.shape());
        }
    };
    // DSV format 0 is the stream's "no depth target": with no depth-stencil
    // view the depth and stencil tests do nothing (D3D functional spec: no
    // bound depth buffer = tests pass, nothing written), so the inert state is
    // decoded as disabled once here, the PC form of the same pipeline.
    let mut depth = depth;
    let mut depth_bounds = depth_bounds;
    if dsv == 0 {
        depth.DepthEnable = false.into();
        depth.StencilEnable = false.into();
        depth_bounds = false;
    }
    let mut render_targets = [windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN; 8];
    for (slot, format) in formats.iter().enumerate() {
        render_targets[slot] = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(*format as i32);
    }
    let mut blend = blend;
    crate::pipeline::integer_targets_unblended(&mut blend, &render_targets[..formats.len()]);
    let plan = crate::pipeline::GraphicsPipelinePlan {
        root_signature: &root,
        stages: &plain,
        input_layout: &elements,
        blend_state: blend,
        sample_mask: decoded.sample_mask,
        rasterizer_state: rasterizer,
        depth_stencil_state: depth,
        strip_cut_value: windows::Win32::Graphics::Direct3D12::D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(
            0,
        ),
        topology: windows::Win32::Graphics::Direct3D12::D3D12_PRIMITIVE_TOPOLOGY_TYPE(
            decoded.topology as i32,
        ),
        num_render_targets: decoded.num_render_targets,
        render_target_formats: render_targets,
        dsv_format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(dsv as i32),
        sample_desc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
            Count: decoded.sample_count,
            Quality: decoded.sample_quality,
        },
        node_mask: 0,
        flags,
        stream_output: None,
        cached_pso: None,
        pixel: crate::pipeline::PixelForm { force_z_order, ..Default::default() },
        rect_list: decoded.rect_list,
        depth_bounds,
    };
    pipeline_probe::removed_before(device.device(), 0x2b0);
    let _running = enginehook_telemetry::creates::began(crate::pipeline::in_play());
    let since = std::time::Instant::now();
    let pipeline = match enginehook_telemetry::timed!(PSO_GRAPHICS_CREATE, crate::pipeline::Pipeline::create_asked(device.device(), &plan)) {
        Ok(Some(pipeline)) => pipeline,
        // The title keeps its entry without a pipeline and leaves out the draws
        // with it, until one asks.
        Ok(None) => return crate::pipeline::prepare::deferred::NOT_YET,
        Err(error) => {
            count_refused();
            let stage_ids = pipeline_probe::stage_ids(&plan.stages);
            let formats = format!("{:?}", &plan.render_target_formats[..plan.num_render_targets as usize].iter().map(|f| f.0).collect::<Vec<_>>());
            stop_error(
                &error,
                &[
                    ("this", ptr(this)),
                    ("slot", Value::Hex(0x2b0)),
                    ("stages", Value::U(plan.stages.len() as u64)),
                    ("stage_ids", Value::Show(&stage_ids)),
                    ("inputs", Value::U(plan.input_layout.len() as u64)),
                    ("topology", Value::U(plan.topology.0 as u64)),
                    ("rect_list", Value::Bool(plan.rect_list)),
                    ("rts", Value::U(u64::from(plan.num_render_targets))),
                    ("rt_formats", Value::Show(&formats)),
                    ("dsv", Value::U(plan.dsv_format.0 as u64)),
                    ("samples", Value::U(u64::from(plan.sample_desc.Count))),
                    ("sample_mask", Value::Hex(u64::from(plan.sample_mask))),
                    ("force_z_order", Value::Bool(force_z_order)),
                ],
            );
        }
    };
    // The engine stores the returned pointer at its pipeline record `+0x38`
    // and copies the object's `+0x10..+0x2F` shadow into the list. Any 1x
    // pipeline can meet a partial quad mask (draw-context state the scene
    // code sets per entity, `pipeline/variant/masked.rs`), so its masked variant is
    // built here, before this create returns, or left to the
    // driver's cache until it is needed (`pipeline/variant/masked_job.rs`): the title draws with the
    // pipeline only after that, so no draw waits for a compile. A variant that
    // fails to build stops under this slot's refusal ([`masked_failed`]).
    let inputs = pipeline.inputs();
    let masked = crate::pipeline::MaskedVariant::spawn(device.device(), &plan, inputs, masked_failed);
    // A mesh pipeline's limited variants, for small batch-cull ring records
    // (`pipeline/variant/limited.rs`): decided here, made when a draw asks.
    let param = root_object.mesh_limit_param() != crate::pipeline::NO_MESH_LIMIT_PARAM;
    let limited = crate::pipeline::LimitedVariant::spawn(device.device(), &plan, param, inputs, limited_failed);
    crate::pipeline::title_create_answered(since);
    let object = PipelineObject::graphics(pipeline, force_z_order, masked)
        .with_limited(limited)
        .with_bias(bias)
        .with_programs(pipeline_probe::programs(plan.stages));
    #[cfg(feature = "telemetry")]
    let object = match crate::pipeline::measure::tuned_twin::of_graphics(device.device(), &plan) {
        Ok(twin) => object.with_twin(twin),
        Err(error) => stop_error(&error, &[("this", ptr(this)), ("slot", Value::Hex(0x2b0)), ("trial", Value::Show(&"the second form of a tuned program"))]),
    };
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    let object = object.with_reads(crate::pipeline::Reads::of(plan.stages, plan.pixel, pipeline_probe::stage_name));
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    let object = object.with_change_key(&plan);
    #[cfg(feature = "diagnostics")]
    crate::present::probe::note_pipeline(
        windows::core::Interface::as_raw(object.host()) as usize,
        &plan.stages.iter().map(|s| (format!("{:?}", s.stage), s.bytes)).collect::<Vec<_>>(),
    );
    #[cfg(feature = "telemetry")]
    {
        let name = plan.stages.iter().map(|s| format!("{:?}:{:016x}", s.stage, pipeline_probe::stage_id(s.bytes))).collect::<Vec<_>>().join(" ");
        // The masked variant is named after its base at its first bind
        // (`PipelineObject::name_masked`): asking for it here would load it.
        crate::measure::gpu_time::pass_on::note_pipeline(windows::core::Interface::as_raw(object.host()) as usize, name);
        crate::pipeline::measure::first_use::created(&object, Some(&plan), inputs);
    }
    let published = object.publish(iid, out);
    if published >= 0 {
        count_applied();
    } else {
        // The publish hands nothing out, so the object and its host PSO are
        // dropped here and the refusal is the answer.
        count_refused();
    }
    published
}

/// The `0x2B0` create's stop for a masked variant whose build failed after
/// the create returned (on the thread that built it).
fn masked_failed(error: &crate::error::Error, plan: &crate::pipeline::GraphicsPipelinePlan<'_>) -> ! {
    variant_failed("masked", error, plan)
}

/// [`masked_failed`] for a limited mesh variant.
fn limited_failed(error: &crate::error::Error, plan: &crate::pipeline::GraphicsPipelinePlan<'_>) -> ! {
    variant_failed("mesh-limited", error, plan)
}

fn variant_failed(variant: &'static str, error: &crate::error::Error, plan: &crate::pipeline::GraphicsPipelinePlan<'_>) -> ! {
    count_refused();
    let stage_ids = pipeline_probe::stage_ids(plan.stages);
    stop_error(
        error,
        &[
            ("slot", Value::Hex(0x2b0)),
            ("variant", Value::Show(&variant)),
            ("stage_ids", Value::Show(&stage_ids)),
            ("rect_list", Value::Bool(plan.rect_list)),
            ("samples", Value::U(u64::from(plan.sample_desc.Count))),
        ],
    )
}

/// The input-layout byte cap: a console stream's element array is small
/// (32 bytes an element), and a larger count than this is not a layout.
const MAX_INPUT_LAYOUT: usize = 64 * 1024;

/// The stage bytecode cap: a console shader container is far below this, and a
/// larger length is not one the stream's own builder stored.
const MAX_STAGE_BYTECODE: u64 = 16 * 1024 * 1024;

/// The record names a base PSO object and the states to override.
/// D3D12 has no derive-from-PSO create: a host PSO
/// is built from a complete description, which the record does not carry, so
/// the slot stops and names the missing field:
/// `derived-base-description-missing`.
pub(super) extern "system" fn create_derived_graphics(
    _this: This,
    _base: This,
    _count: u32,
    _descs: *const u8,
    _iid: *const Iid,
    _out: *mut This,
) -> HRESULT {
    count_refused();
    stop("derived-base-description-missing")
}

/// The descriptor is the desktop `D3D12_COMPUTE_PIPELINE_STATE_DESC` the book's
/// create work fills: `+0x00` the root signature the
/// engine record holds at `+0x118` — the object slot `0x80` published —,
/// `+0x08/+0x10` the compute stage's bytecode and length from the stage blob
/// builder, `+0x18` the node mask (`1` from the engine, `0` from the BVH
/// builder), `+0x20/+0x28` an unused cached blob and `+0x30` flags `0`. The stage is the console container, translated once at
/// the create; the engine stores the returned object at its record `+0x120`.
///
/// A field outside those is a named stop: a cached blob or non-zero flags is a
/// shape this seam does not create, never a silently dropped argument.
pub(super) extern "system" fn create_compute_pipeline_x(
    this: This,
    desc: *const ComputeDesc,
    _count: u32,
    _null: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        count_refused();
        stop("compute-desc");
    };
    // The engine's own creates pass node mask 1; the title's BVH builder
    // (`XboxBvhBuilder.dll`) passes 0. Both mean node 0 on a single-adapter PC; anything else is a stop.
    if desc.node_mask > 1 {
        count_refused();
        stop("compute-node-mask");
    }
    if !desc.cached_pso.is_null() || desc.cached_pso_len != 0 {
        count_refused();
        stop("compute-cached-pso");
    }
    if desc.flags != 0 {
        count_refused();
        stop("compute-flags");
    }
    if !object::is(iid, &[PIPELINE_IID]) {
        count_refused();
        stop("pipeline-iid");
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("compute-device");
    };
    // The root signature: the object the record's `+0x118` names, resolved to
    // the host signature it owns.
    let root_pointer = desc.root_signature as usize as u64;
    let Some(root_object) = RootSignatureObject::from_console_pointer(root_pointer) else {
        count_refused();
        stop("compute-root-signature-shape");
    };
    let root = RootSignature::borrowed(root_object.host());
    if desc.bytecode.is_null() {
        count_refused();
        stop("compute-bytecode-missing");
    }
    if desc.bytecode_len == 0 || desc.bytecode_len > MAX_COMPUTE_BYTECODE {
        count_refused();
        stop("compute-bytecode-shape");
    }
    // SAFETY: the descriptor names the stage blob the book's builder produced,
    // at the length it stored beside the pointer.
    let bytecode: &[u8] =
        unsafe { std::slice::from_raw_parts(desc.bytecode, desc.bytecode_len as usize) };
    let stage = crate::pipeline::ShaderBytecode {
        stage: ShaderStage::Compute,
        bytes: bytecode,
        // The book's stage blob is the console container the translator takes.
        container: crate::pipeline::ShaderContainer::Console,
    };
    let plan = crate::pipeline::ComputePipelinePlan {
        root_signature: &root,
        stage,
        node_mask: desc.node_mask,
        flags: windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAGS(0),
        cached_pso: None,
    };
    pipeline_probe::removed_before(device.device(), 0x1f0);
    let _running = enginehook_telemetry::creates::began(crate::pipeline::in_play());
    let pipeline = match enginehook_telemetry::timed!(PSO_COMPUTE_CREATE, crate::pipeline::Pipeline::create_compute(device.device(), &plan)) {
        Ok(pipeline) => pipeline,
        Err(error) => {
            count_refused();
            let stage_ids = pipeline_probe::stage_ids(std::slice::from_ref(&plan.stage));
            let root_key = format!("{:032x}", crate::pipeline::root_key(root_object.host()));
            stop_error(
                &error,
                &[
                    ("this", ptr(this)),
                    ("slot", Value::Hex(0x1f0)),
                    ("stage_ids", Value::Show(&stage_ids)),
                    ("root_key", Value::Show(&root_key)),
                ],
            );
        }
    };
    #[cfg(feature = "telemetry")]
    let inputs = pipeline.inputs();
    let object = PipelineObject::new(pipeline)
        .with_programs(crate::measure::gpu_trail::Programs::compute(pipeline_probe::stage_name(plan.stage.bytes)));
    #[cfg(feature = "telemetry")]
    let object = match crate::pipeline::measure::tuned_twin::of(device.device(), &plan) {
        Ok(twin) => object.with_twin(twin),
        Err(error) => stop_error(&error, &[("this", ptr(this)), ("slot", Value::Hex(0x1f0)), ("trial", Value::Show(&"the second form of a tuned program"))]),
    };
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    let object = object.with_reads(crate::pipeline::Reads::of(
        std::slice::from_ref(&plan.stage),
        crate::pipeline::PixelForm::default(),
        pipeline_probe::stage_name,
    ));
    #[cfg(feature = "telemetry")]
    crate::measure::gpu_time::pass_on::note_pipeline(
        windows::core::Interface::as_raw(object.host()) as usize,
        format!("Compute:{:016x}", pipeline_probe::stage_id(plan.stage.bytes)),
    );
    #[cfg(feature = "telemetry")]
    crate::pipeline::measure::first_use::created(&object, None, inputs);
    let published = object.publish(iid, out);
    if published >= 0 {
        count_applied();
    } else {
        count_refused();
    }
    published
}

/// The compute stage blob cap: the book's stage blobs are shader-container
/// sized, and a larger length is not one.
const MAX_COMPUTE_BYTECODE: u64 = 16 * 1024 * 1024;
