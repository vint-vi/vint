//! Xbox Series shaders to host shaders.
//!
//! An Xbox Series shader is a standard DXBC container ([`dxbc`]). Its `DXIL`
//! part ([`dxil`]) may carry Xbox additions around the LLVM bitcode: an
//! `XDAT` table before it indexing blobs after it, among them `xbop`
//! (compiler options) and the zlib-compressed GFX10 code. The bitcode may use
//! console-only intrinsics, so the GFX10 code is translated in general.

pub mod bvh;
pub mod dxbc;
pub mod dxil;
pub mod emit;
pub mod gfx10;
pub mod io;
pub mod ir;
mod key_sources;
pub mod native;
pub mod resource;
pub mod spill;
pub mod structure;

pub use emit::runtime_v9_counts;
pub use dxbc::{Container, FourCC, Part};
pub use dxil::{DxilProgram, ShaderKind, XboxExtras};
pub use native::{
    HwStage, NativeProgram, ResourceType, RootParam, RootType, UsedResource, native_programs,
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShaderError {
    #[error("not a DXBC container")]
    NotDxbc,
    #[error("malformed shader: {0}")]
    Malformed(&'static str),
    #[error("GFX10 code at {offset:#x}: {reason}")]
    Isa { offset: usize, reason: &'static str },
    /// Valid code the translator cannot handle yet: an opcode name or a construct.
    #[error("GFX10 code at {offset:#x}: {what} is not supported")]
    Unsupported { offset: usize, what: &'static str },
}

/// The translator's own sources, by which translations kept on disk tell
/// whether this translator made them (`vint-gpu` `shader_cache`): a
/// rebuild that changed no file here keeps them. Every source file of
/// the crate contributes except the data files of the
/// rules by hash (`emit/by_hash/*.rs` and `emit/sites/table.rs`, the
/// tables read by the code of `emit::by_hash` and `emit::sites`): each
/// translation is kept by what of them applies to its program instead
/// ([`emit::rules_for`]).
///
/// Reconstruct the pre-rename bytes only for verified, name-only changes.
/// Stream the key once, dropping temporary strings as each file is hashed.
pub fn sources() -> impl Iterator<Item = std::borrow::Cow<'static, str>> {
    OWN_SOURCES
        .iter()
        .map(|&(path, text)| key_sources::keyed(path, text))
}

/// The translator's own sources ([`sources`]), by path.
const OWN_SOURCES: &[(&str, &str)] = &[
    ("bvh.rs", include_str!("bvh.rs")),
    ("dxbc.rs", include_str!("dxbc.rs")),
    ("dxil.rs", include_str!("dxil.rs")),
    ("emit/alike.rs", include_str!("emit/alike.rs")),
    ("emit/bitcode.rs", include_str!("emit/bitcode.rs")),
    ("emit/bitcode/opt.rs", include_str!("emit/bitcode/opt.rs")),
    (
        "emit/bitcode/opt/exits.rs",
        include_str!("emit/bitcode/opt/exits.rs"),
    ),
    (
        "emit/bitcode/opt/mesh_guards.rs",
        include_str!("emit/bitcode/opt/mesh_guards.rs"),
    ),
    (
        "emit/bitcode/opt/offsets.rs",
        include_str!("emit/bitcode/opt/offsets.rs"),
    ),
    (
        "emit/bitcode/pairs.rs",
        include_str!("emit/bitcode/pairs.rs"),
    ),
    (
        "emit/bitcode/uniform.rs",
        include_str!("emit/bitcode/uniform.rs"),
    ),
    ("emit/by_hash.rs", include_str!("emit/by_hash.rs")),
    ("emit/compact.rs", include_str!("emit/compact.rs")),
    (
        "emit/descriptor_uses.rs",
        include_str!("emit/descriptor_uses.rs"),
    ),
    ("emit/table_words.rs", include_str!("emit/table_words.rs")),
    ("emit/tuning.rs", include_str!("emit/tuning.rs")),
    ("emit/container.rs", include_str!("emit/container.rs")),
    ("emit/counted.rs", include_str!("emit/counted.rs")),
    ("emit/halves.rs", include_str!("emit/halves.rs")),
    ("emit/host.rs", include_str!("emit/host.rs")),
    ("emit/intersect.rs", include_str!("emit/intersect.rs")),
    ("emit/lower.rs", include_str!("emit/lower.rs")),
    ("emit/made.rs", include_str!("emit/made.rs")),
    ("emit/mesh_link.rs", include_str!("emit/mesh_link.rs")),
    ("emit/mod.rs", include_str!("emit/mod.rs")),
    ("emit/own_bits.rs", include_str!("emit/own_bits.rs")),
    ("emit/rect.rs", include_str!("emit/rect.rs")),
    ("emit/rayquery.rs", include_str!("emit/rayquery.rs")),
    ("emit/sampler.rs", include_str!("emit/sampler.rs")),
    ("emit/shader.rs", include_str!("emit/shader.rs")),
    ("emit/sites.rs", include_str!("emit/sites.rs")),
    ("emit/threading.rs", include_str!("emit/threading.rs")),
    ("emit/validator.rs", include_str!("emit/validator.rs")),
    ("emit/wave.rs", include_str!("emit/wave.rs")),
    ("gfx10/fields.rs", include_str!("gfx10/fields.rs")),
    ("gfx10/mod.rs", include_str!("gfx10/mod.rs")),
    ("gfx10/opcodes.rs", include_str!("gfx10/opcodes.rs")),
    ("gfx10/sp3.rs", include_str!("gfx10/sp3.rs")),
    ("io.rs", include_str!("io.rs")),
    ("ir.rs", include_str!("ir.rs")),
    ("lib.rs", include_str!("lib.rs")),
    ("native.rs", include_str!("native.rs")),
    ("resource.rs", include_str!("resource.rs")),
    ("spill.rs", include_str!("spill.rs")),
    ("structure.rs", include_str!("structure.rs")),
];

/// The switches the translation of a shader reads (`VINT_...`): part of
/// what a kept translation was made with.
/// VINT_SHADER_TUNE is keyed by effective per-program bits in emit::rules_for.
pub const SWITCHES: &[&str] = &[
    "VINT_BVH_FENCES",
    "VINT_HEAP_FIRST_LANE",
    "VINT_HEAP_NONUNIFORM",
    "VINT_HOST_WAVE",
    "VINT_JOIN_EDGES",
    "VINT_REPEATED_TESTS",
    "VINT_LOOP_FOLD",
    "VINT_LOOP_REPORT",
    "VINT_MESH_COUNTS",
    "VINT_MESH_EDGE_FLAGS",
    "VINT_MESH_WAVE32",
    "VINT_NO_LIVE_QUADS",
    "VINT_SHADER_LOOP_LIMIT",
    "VINT_SHADER_OPT",
    "VINT_COHERENT_VIEWS",
    "VINT_RDNA_FLOAT",
    "VINT_UNIFORM_LOADS",
    "VINT_KILLS_GO_ON",
];
