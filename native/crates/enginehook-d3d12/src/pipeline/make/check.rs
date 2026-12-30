use super::super::*;

/// A named refusal at the pipeline step.
pub(in crate::pipeline) fn refusal(shape: &'static str) -> Error {
    Error::Unsupported {
        step: Step::Pipeline,
        shape,
    }
}

/// Whether a mesh container declares an empty input signature (`ISG1` with no
/// element). The engine's stream builder copies the request's vertex
/// declaration for any stage-1 program; such a program reads none of it, so
/// the mesh create, which names no input layout, loses nothing.
fn takes_no_vertices(container: &[u8]) -> bool {
    Container::parse(container)
        .and_then(|c| c.part(FourCC::ISG1).map(|p| p.data.starts_with(&[0; 4])))
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::pipeline) fn check_graphics(
    stages: &[ShaderBytecode<'_>],
    input_layout: &[InputElement<'_>],
    sample_desc: DXGI_SAMPLE_DESC,
    stream_output: Option<StreamOutputPlan<'_>>,
    cached_pso: Option<&[u8]>,
    num_render_targets: u32,
    render_target_formats: &[DXGI_FORMAT; 8],
    dsv_format: DXGI_FORMAT,
    depth_stencil_state: D3D12_DEPTH_STENCIL_DESC,
) -> Result<()> {
    if stream_output.is_some() {
        return Err(refusal("stream-output-unported"));
    }
    if cached_pso.is_some() {
        return Err(refusal("cached-pso-unported"));
    }
    let mut seen = [false; 7];
    let mut has_vertex = false;
    let mut has_geometry = false;
    let mut has_mesh = false;
    for shader in stages {
        if shader.bytes.is_empty() {
            return Err(refusal("shader-bytecode-empty"));
        }
        if shader.container == ShaderContainer::Unknown {
            // The seam that read the stage did not record which kind of
            // container it is; a payload sniff would be a guess.
            return Err(refusal("shader-container-unknown"));
        }
        let slot = stage_slot(shader.stage);
        if seen[slot] {
            return Err(refusal("shader-stage-duplicate"));
        }
        seen[slot] = true;
        match shader.stage {
            ShaderStage::Vertex => has_vertex = true,
            ShaderStage::Pixel => {}
            ShaderStage::Geometry => has_geometry = true,
            ShaderStage::Hull | ShaderStage::Domain => {
                return Err(refusal("shader-stage-unported"));
            }
            ShaderStage::Compute => return Err(refusal("stage-not-in-pipeline")),
            // A mesh pipeline is a supported shape: it is created through the
            // host pipeline-state stream, because the older description has no
            // mesh field.
            ShaderStage::Mesh => has_mesh = true,
        }
    }
    // A D3D12 graphics PSO needs a vertex or mesh stage. A pixel stage is
    // optional: D3D12 accepts a pipeline with no pixel shader, render target
    // formats named or not (a depth pass that keeps the title's formats).
    if has_mesh && has_vertex {
        // One stream stage slot holds either the vertex or the mesh stage; a
        // plan naming both cannot be built.
        return Err(refusal("mesh-with-vertex"));
    }
    if has_mesh && has_geometry {
        // D3D12 has no pipeline with both a mesh and a geometry stage.
        return Err(refusal("mesh-with-geometry"));
    }
    if !input_layout.is_empty() && stages.iter().any(|s| s.stage == ShaderStage::Mesh && !takes_no_vertices(s.bytes)) {
        // D3D12 has no input assembler for a mesh pipeline: elements a mesh
        // program declares would have no source.
        return Err(refusal("mesh-input-layout"));
    }
    if !has_vertex && !has_mesh {
        return Err(refusal("graphics-stage-missing"));
    }
    for element in input_layout {
        if element.semantic_name.as_bytes().contains(&0) {
            return Err(refusal("semantic-name-nul"));
        }
    }
    if sample_desc.Count == 0 {
        return Err(refusal("sample-count-zero"));
    }
    if !matches!(sample_desc.Count, 1 | 2 | 4 | 8 | 16) {
        return Err(refusal("sample-count-unsupported"));
    }
    if sample_desc.Quality != 0 {
        return Err(refusal("sample-quality-nonzero"));
    }
    if num_render_targets > 8 {
        return Err(refusal("render-targets-out-of-range"));
    }
    for format in &render_target_formats[num_render_targets as usize..] {
        if *format != DXGI_FORMAT_UNKNOWN {
            return Err(refusal("render-target-padding"));
        }
    }
    let depth_or_stencil = depth_stencil_state.DepthEnable.as_bool()
        || depth_stencil_state.StencilEnable.as_bool();
    if depth_or_stencil && dsv_format == DXGI_FORMAT_UNKNOWN {
        return Err(refusal("depth-without-dsv"));
    }
    Ok(())
}

pub(in crate::pipeline) fn check_compute(stage: ShaderBytecode<'_>, cached_pso: Option<&[u8]>) -> Result<()> {
    if cached_pso.is_some() {
        return Err(refusal("cached-pso-unported"));
    }
    if stage.bytes.is_empty() {
        return Err(refusal("shader-bytecode-empty"));
    }
    if stage.container == ShaderContainer::Unknown {
        return Err(refusal("shader-container-unknown"));
    }
    match stage.stage {
        ShaderStage::Compute => Ok(()),
        ShaderStage::Mesh => Err(refusal("mesh-shader-unported")),
        ShaderStage::Vertex
        | ShaderStage::Pixel
        | ShaderStage::Geometry
        | ShaderStage::Hull
        | ShaderStage::Domain => Err(refusal("stage-not-in-pipeline")),
    }
}

pub(in crate::pipeline) const fn stage_slot(stage: ShaderStage) -> usize {
    match stage {
        ShaderStage::Vertex => 0,
        ShaderStage::Pixel => 1,
        ShaderStage::Geometry => 2,
        ShaderStage::Hull => 3,
        ShaderStage::Domain => 4,
        ShaderStage::Compute => 5,
        ShaderStage::Mesh => 6,
    }
}
