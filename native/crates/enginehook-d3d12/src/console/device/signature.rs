//! The decode of `0x148` `CreateCommandSignature`: the console's argument
//! descriptors mapped once onto the host's `D3D12_INDIRECT_ARGUMENT_DESC`.
//!
//! The console enum (`D3D12_INDIRECT_ARGUMENT_TYPE`)
//! keeps the PC numbering `0..=10` (draw, draw indexed, dispatch, VBV, IBV,
//! constant, CBV, SRV, UAV, dispatch rays, dispatch mesh) and adds the
//! `D3D12XBOX_*` types from `100`. The descriptor is the same 16 bytes on both
//! sides (type, then a union of at most three `UINT`s), so the PC types pass
//! field for field and the argument buffer layout the title writes is the PC
//! layout.
//!
//! Of the console types only `DISPATCH_L2` (alias `DISPATCH_SINGLE`, `105`) with
//! `Flags = NONE` has a PC equivalent: its record is the 12-byte
//! `D3D12_DISPATCH_ARGUMENTS` and no flag changes what runs, so it is the host's
//! `DISPATCH`. The title's create-device builds exactly that signature (stride
//! `0xC`, beside the draw, draw-indexed, dispatch and dispatch-mesh signatures).
//! Any other type stops as `command-signature-arg-type` and shows its number;
//! `DISPATCH_L2` with a flag stops by name.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDIRECT_ARGUMENT_DESC, D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
};

/// The console `D3D12_COMMAND_SIGNATURE_DESC` `{ByteStride, NumArgumentDescs,
/// pArgumentDescs, NodeMask}`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CommandSignatureDesc {
    pub byte_stride: u32,
    pub arg_count: u32,
    pub args: *const ConsoleArgumentDesc,
    pub node_mask: u32,
}

const _: () = assert!(std::mem::offset_of!(CommandSignatureDesc, args) == 8);
const _: () = assert!(std::mem::offset_of!(CommandSignatureDesc, node_mask) == 16);

/// The console `D3D12_INDIRECT_ARGUMENT_DESC`: the type and its union of up
/// to three `UINT`s (`Constant` is the widest).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConsoleArgumentDesc {
    pub kind: i32,
    pub fields: [u32; 3],
}

const _: () = assert!(std::mem::size_of::<ConsoleArgumentDesc>() == 16);
const _: () = assert!(std::mem::size_of::<D3D12_INDIRECT_ARGUMENT_DESC>() == 16);

/// The highest type the PC and console enums share (`DISPATCH_MESH`).
const LAST_SHARED_TYPE: i32 = 10;

/// `D3D12XBOX_INDIRECT_ARGUMENT_TYPE_*`.
pub mod console_type {
    /// Alias `DISPATCH_SINGLE`; `DispatchL2.Flags` is `D3D12XBOX_DISPATCH_FLAGS`.
    pub const DISPATCH_L2: i32 = 105;
}

/// Whether records of argument type `kind` hold a GPU virtual address the GPU
/// follows (`VERTEX_BUFFER_VIEW` 4, `INDEX_BUFFER_VIEW` 5,
/// `CONSTANT_BUFFER_VIEW` 7, `SHADER_RESOURCE_VIEW` 8, `UNORDERED_ACCESS_VIEW`
/// 9). The address is written into the argument buffer by the title's CPU or
/// by a shader, so no list call carries it and the port translates none (on
/// the console a CPU pointer was a valid one). The title's five signatures
/// (draw indexed, dispatch L2, dispatch, dispatch mesh) have none:
/// `command-signature-arg-gpu-address`.
pub const fn carries_gpu_address(kind: i32) -> bool {
    matches!(kind, 4 | 5 | 7 | 8 | 9)
}

/// One console argument descriptor as the host's, or the named refusal.
pub fn native_argument(arg: &ConsoleArgumentDesc) -> Result<D3D12_INDIRECT_ARGUMENT_DESC, &'static str> {
    use console_type::*;
    let host = match arg.kind {
        kind if carries_gpu_address(kind) => return Err("command-signature-arg-gpu-address"),
        // Same value, same union fields at the same offsets (`VertexBuffer.Slot`,
        // `Constant`, `*View.RootParameterIndex`), same record layout.
        0..=LAST_SHARED_TYPE => *arg,
        // The record is `D3D12_DISPATCH_ARGUMENTS`; no flag is set.
        DISPATCH_L2 if arg.fields[0] == 0 => {
            ConsoleArgumentDesc { kind: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH.0, fields: [0; 3] }
        }
        DISPATCH_L2 => return Err("command-signature-arg-dispatch-l2-flags"),
        _ => return Err("command-signature-arg-type"),
    };
    // SAFETY: both are 16-byte `repr(C)` records: an `i32` type then a union
    // of at most three `u32`s at offset 4 (sizes asserted above); every bit
    // pattern of the union is a valid `u32` view.
    Ok(unsafe { std::mem::transmute::<ConsoleArgumentDesc, D3D12_INDIRECT_ARGUMENT_DESC>(host) })
}

/// The first argument type of `desc` [`native_argument`] refuses: what the stop shows.
pub fn refused_kind(desc: &CommandSignatureDesc) -> Option<i32> {
    if desc.args.is_null() {
        return None;
    }
    // SAFETY: as in [`command_signature_shape`].
    let args = unsafe { std::slice::from_raw_parts(desc.args, desc.arg_count as usize) };
    args.iter().find(|arg| native_argument(arg).is_err()).map(|arg| arg.kind)
}

/// The decode of `0x148`: the host argument descriptors, or the named
/// refusal. Whether the signature needs the root signature is the host's own
/// validation of the arguments, so the root is passed through as the engine
/// gave it.
pub fn command_signature_shape(
    desc: &CommandSignatureDesc,
) -> Result<Vec<D3D12_INDIRECT_ARGUMENT_DESC>, &'static str> {
    if desc.node_mask > 1 {
        return Err("command-signature-node-mask");
    }
    if desc.arg_count == 0 || desc.args.is_null() {
        return Err("command-signature-args");
    }
    // SAFETY: the title's descriptor names `arg_count` contiguous argument
    // descriptors at `args`; the read is the decode of that one record.
    let args = unsafe { std::slice::from_raw_parts(desc.args, desc.arg_count as usize) };
    args.iter().map(native_argument).collect()
}

#[cfg(test)]
#[path = "tests_signature.rs"]
mod tests;
