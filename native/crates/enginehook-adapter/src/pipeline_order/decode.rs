//! The force flag of the PSO decision's pixel shader object, decoded once.

/// The shader set's pixel shader object: `[set+0x10]` (the PS bytecode source
/// of stream `+0x28/+0x30`).
pub const SET_PIXEL_SHADER: usize = 0x10;
/// The pipeline record's shader set: `[pipeline+8]`.
pub const PIPELINE_SHADER_SET: usize = 0x08;
/// The shader object's stage-record byte `0x0D` (record copied to `+0x48`).
pub const SHADER_FORCE_BYTE: usize = 0x55;
/// `FORCE_SHADER_Z_ORDER` request bit of that byte.
pub const SHADER_FORCE_BIT: u8 = 0x40;

/// The pixel shader's force flag from the shader object's byte, or `false`
/// for a pipeline with no pixel shader (depth-only: no pixel order to keep).
pub fn force_of(shader_byte: Option<u8>) -> bool {
    shader_byte.is_some_and(|byte| byte & SHADER_FORCE_BIT != 0)
}
