//! The host geometry stage of a rectangle-list pipeline.
//!
//! The console's `D3D12XBOX_PRIMITIVE_TOPOLOGY_TYPE_RECT` pipelines draw three
//! corners per rectangle and the hardware adds the fourth. The plan carries
//! that fact (`rect_list`, decoded once from the stream's topology word); the
//! create puts the host triangle type in the description and this stage in
//! the geometry slot. The stage is emitted from the final vertex and pixel
//! stages' signatures only ([`super::super::stage::translator::rectangle_list`]): no
//! resources, no root parameters, deterministic bytes, so the pipeline
//! has the same key on every run.

use enginehook_telemetry::{count, counters};

use crate::error::{Error, Result, Step};

counters! {
    pub RECT_STAGES = "pipeline/rect-list-stage";
}

/// The geometry stage for vertex stage `vs` and pixel stage `ps` (host DXIL).
/// A signature the emitter cannot complete is `rect-list-stage-unported`, with
/// the emitter's reason in the log.
pub(in crate::pipeline) fn geometry_stage(vs: &[u8], ps: Option<&[u8]>) -> Result<Vec<u8>> {
    match super::super::stage::translator::rectangle_list(vs, ps) {
        Ok(gs) => {
            count!(RECT_STAGES);
            Ok(gs)
        }
        Err(error) => Err(unported(&error)),
    }
}

#[cold]
fn unported(error: &super::super::stage::translator::Stopped) -> Error {
    tracing::error!(
        seam = "console/device",
        shape = "rect-list-stage-unported",
        reason = %error,
        "console pipeline: rectangle list has no host geometry stage"
    );
    Error::Unsupported { step: Step::Pipeline, shape: "rect-list-stage-unported" }
}
