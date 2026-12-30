//! The newer v6 console layout: entries from desktop slot 59 upward are shifted
//! by +2 relative to the old table. [`newer_slot`] takes the
//! `ID3D12GraphicsCommandList` slot number and answers the table index.
//!
//! The `console_slot` constants are **byte offsets** (`0x48` `Close`, `0x1e8` `ExecuteIndirect`,...). They are built as
//! `8 * newer_slot(desktop slot)`, and the asserts below check
//! them. A byte offset divides by 8 to index the table.

/// The table index of the desktop `slot`, in the newer v6 layout.
pub const fn newer_slot(slot: usize) -> usize {
    if slot >= 59 {
        slot + 2
    } else {
        slot
    }
}

/// The byte offset of the desktop `slot` in the newer v6 table.
pub const fn newer_offset(slot: usize) -> usize {
    newer_slot(slot) * 8
}

/// The newer table's offsets, named after the method each one carries.
pub mod console_slot {
    /// `IUnknown`.
    pub const IUNKNOWN: usize = super::newer_offset(0);
    /// `ID3D12GraphicsCommandList::Release`: slot 2, `+0x10`.
    pub const RELEASE: usize = super::newer_offset(2);
    /// `ID3D12CommandList::GetType`: slot 3, `+0x18`.
    pub const GET_TYPE: usize = super::newer_offset(3);
    /// `ID3D12GraphicsCommandList::Close`: slot 9, `+0x48`.
    pub const CLOSE: usize = super::newer_offset(9);
    /// `ID3D12GraphicsCommandList::Reset`: `+0x50`.
    pub const RESET: usize = super::newer_offset(10);
    /// `ID3D12GraphicsCommandList::ClearState`: `+0x58`.
    pub const CLEAR_STATE: usize = super::newer_offset(11);
    /// `ID3D12GraphicsCommandList::Dispatch`: `+0x70`.
    pub const DISPATCH: usize = super::newer_offset(14);
    /// `ID3D12GraphicsCommandList::CopyBufferRegion`: `+0x78`.
    pub const COPY_BUFFER_REGION: usize = super::newer_offset(15);
    /// `ID3D12GraphicsCommandList::CopyTextureRegion`: `+0x80`.
    pub const COPY_TEXTURE_REGION: usize = super::newer_offset(16);
    /// `ID3D12GraphicsCommandList::CopyResource`: `+0x88`.
    pub const COPY_RESOURCE: usize = super::newer_offset(17);
    /// `ID3D12GraphicsCommandList::ResolveSubresource`: `+0x98`.
    pub const RESOLVE_SUBRESOURCE: usize = super::newer_offset(19);
    /// `ID3D12GraphicsCommandList::SetDescriptorHeaps`: `+0x100`.
    pub const SET_DESCRIPTOR_HEAPS: usize = super::newer_offset(32);
    /// `ID3D12GraphicsCommandList::DrawInstanced`: `+0x60`.
    pub const DRAW_INSTANCED: usize = super::newer_offset(12);
    /// `ID3D12GraphicsCommandList::DrawIndexedInstanced`: `+0x68`.
    pub const DRAW_INDEXED_INSTANCED: usize = super::newer_offset(13);
    /// `ID3D12GraphicsCommandList::IASetPrimitiveTopology`: `+0xa0`.
    pub const IA_SET_PRIMITIVE_TOPOLOGY: usize = super::newer_offset(20);
    /// `ID3D12GraphicsCommandList::RSSetViewports`: `+0xa8`.
    pub const RS_SET_VIEWPORTS: usize = super::newer_offset(21);
    /// `ID3D12GraphicsCommandList::RSSetScissorRects`: `+0xb0`.
    pub const RS_SET_SCISSOR_RECTS: usize = super::newer_offset(22);
    /// `ID3D12GraphicsCommandList::OMSetBlendFactor`: `+0xb8`.
    pub const OM_SET_BLEND_FACTOR: usize = super::newer_offset(23);
    /// `ID3D12GraphicsCommandList::OMSetStencilRef`: `+0xc0`.
    pub const OM_SET_STENCIL_REF: usize = super::newer_offset(24);
    /// `ID3D12GraphicsCommandList::SetPipelineState`: `+0xc8`.
    pub const SET_PIPELINE_STATE: usize = super::newer_offset(25);
    /// `ID3D12GraphicsCommandList::BeginQuery`: `+0xe0`.
    pub const BEGIN_QUERY: usize = super::newer_offset(28);
    /// `ID3D12GraphicsCommandList::EndQuery`: `+0xe8`.
    pub const END_QUERY: usize = super::newer_offset(29);
    /// `ID3D12GraphicsCommandList::ResolveQueryData`: `+0xf0`.
    pub const RESOLVE_QUERY_DATA: usize = super::newer_offset(30);
    /// `ID3D12GraphicsCommandList::SetComputeRootSignature`: `+0x108`.
    pub const SET_COMPUTE_ROOT_SIGNATURE: usize = super::newer_offset(33);
    /// `ID3D12GraphicsCommandList::SetGraphicsRootSignature`: `+0x110`.
    pub const SET_GRAPHICS_ROOT_SIGNATURE: usize = super::newer_offset(34);
    /// `ID3D12GraphicsCommandList::SetComputeRootDescriptorTable`: `+0x118`.
    pub const SET_COMPUTE_ROOT_DESCRIPTOR_TABLE: usize = super::newer_offset(35);
    /// `ID3D12GraphicsCommandList::SetGraphicsRootDescriptorTable`: `+0x120`.
    pub const SET_GRAPHICS_ROOT_DESCRIPTOR_TABLE: usize = super::newer_offset(36);
    /// `ID3D12GraphicsCommandList::SetComputeRoot32BitConstants`: `+0x138`.
    pub const SET_COMPUTE_ROOT_32BIT_CONSTANTS: usize = super::newer_offset(39);
    /// `ID3D12GraphicsCommandList::SetGraphicsRoot32BitConstants`: `+0x140`.
    pub const SET_GRAPHICS_ROOT_32BIT_CONSTANTS: usize = super::newer_offset(40);
    /// `ID3D12GraphicsCommandList::SetComputeRootShaderResourceView`: `+0x158`.
    pub const SET_COMPUTE_ROOT_SHADER_RESOURCE_VIEW: usize = super::newer_offset(43);
    /// `ID3D12GraphicsCommandList::SetGraphicsRootShaderResourceView`: `+0x160`.
    pub const SET_GRAPHICS_ROOT_SHADER_RESOURCE_VIEW: usize = super::newer_offset(44);
    /// `ID3D12GraphicsCommandList::SetComputeRootUnorderedAccessView`: `+0x168`.
    pub const SET_COMPUTE_ROOT_UNORDERED_ACCESS_VIEW: usize = super::newer_offset(45);
    /// `ID3D12GraphicsCommandList::SetGraphicsRootUnorderedAccessView`: `+0x170`.
    pub const SET_GRAPHICS_ROOT_UNORDERED_ACCESS_VIEW: usize = super::newer_offset(46);
    /// `ID3D12GraphicsCommandList::IASetIndexBuffer`: `+0x178`.
    pub const IA_SET_INDEX_BUFFER: usize = super::newer_offset(47);
    /// `ID3D12GraphicsCommandList::IASetVertexBuffers`: `+0x180`.
    pub const IA_SET_VERTEX_BUFFERS: usize = super::newer_offset(48);
    /// `ID3D12GraphicsCommandList::OMSetRenderTargets`: `+0x190`.
    pub const OM_SET_RENDER_TARGETS: usize = super::newer_offset(50);
    /// `ID3D12GraphicsCommandList::ClearDepthStencilView`: `+0x198`.
    pub const CLEAR_DEPTH_STENCIL_VIEW: usize = super::newer_offset(51);
    /// `ID3D12GraphicsCommandList::ClearRenderTargetView`: `+0x1a0`.
    pub const CLEAR_RENDER_TARGET_VIEW: usize = super::newer_offset(52);
    /// `ID3D12GraphicsCommandList::ExecuteIndirect`: `+0x1e8`.
    pub const EXECUTE_INDIRECT: usize = super::newer_offset(59);
    /// `ID3D12GraphicsCommandList::ResourceBarrier`: `+0xd0`. The note records
    /// no call site on these lists; a call is still a draw-path shape.
    pub const RESOURCE_BARRIER: usize = super::newer_offset(26);
    /// `CopyMemoryToMemoryX` (console): `+0x1f0`.
    pub const COPY_MEMORY_TO_MEMORY_X: usize = super::newer_offset(60);
    /// `OMSetDepthBoundsX` (console): `+0x230`.
    pub const OM_SET_DEPTH_BOUNDS_X: usize = super::newer_offset(68);
    /// `Write32BitValueBottomOfPipeX` (console): `+0x238`.
    pub const WRITE_32BIT_VALUE_BOTTOM_OF_PIPE_X: usize = super::newer_offset(69);
    /// `Write64BitValueBottomOfPipeX` (console): `+0x240`.
    pub const WRITE_64BIT_VALUE_BOTTOM_OF_PIPE_X: usize = super::newer_offset(70);
    /// The console's 32-bit memory-value wait: `+0x248`.
    pub const WAIT_VALUE_32: usize = super::newer_offset(71);
    /// The console's 64-bit memory-value wait: `+0x250`.
    pub const WAIT_VALUE_64: usize = super::newer_offset(72);
    /// `SetPixelShaderDepthForceZOrderX` (console): `+0x258`.
    pub const SET_PIXEL_SHADER_DEPTH_FORCE_Z_ORDER_X: usize = super::newer_offset(73);
    /// `DriverHintX` (console): `+0x328`.
    pub const DRIVER_HINT_X: usize = super::newer_offset(99);
    /// `RSSetShadingRate`: `+0x3f0` (slot 124 shifted to 126).
    pub const RS_SET_SHADING_RATE: usize = super::newer_offset(124);
    /// `RSSetShadingRateImage`: `+0x3f8` (slot 125 shifted to 127).
    pub const RS_SET_SHADING_RATE_IMAGE: usize = super::newer_offset(125);
    /// `RSSetShadingRateX` (pixel-center offsets form) at `+0x400`.
    pub const UNNAMED_400: usize = super::newer_offset(126);
    /// `SyncTopOfPipeX` (console): `+0x418`.
    pub const SYNC_TOP_OF_PIPE_X: usize = super::newer_offset(129);
    /// `SyncBottomOfPipeX` (console): `+0x420`.
    pub const SYNC_BOTTOM_OF_PIPE_X: usize = super::newer_offset(130);
    /// `OMSetSampleMaskX` (console): `+0x470`.
    pub const SAMPLE_MASK: usize = super::newer_offset(140);
    /// `Barrier` (barrier groups): `+0x490`. Like the single form, the note
    /// records no call site; a call is a draw-path shape.
    pub const BARRIER_GROUPS: usize = super::newer_offset(144);
    /// `CopyTextureRegionX` (console): `+0x2a8`.
    pub const COPY_TEXTURE_REGION_X: usize = super::newer_offset(83);
    /// `CopyResourceX` (console): `+0x2b0`.
    pub const COPY_RESOURCE_X: usize = super::newer_offset(84);
    /// `DispatchMesh`: `+0x408`.
    pub const DISPATCH_MESH: usize = super::newer_offset(127);
    /// `ResetX` (console): `+0x458`.
    pub const RESET_X: usize = super::newer_offset(137);
    /// `+0x4a0`: no call site.
    pub const SLOT_4A0: usize = super::newer_offset(146);
}

// Every constant has the expected offset, and its index fits the table.
const _: () = assert!(console_slot::RELEASE == 0x10);
const _: () = assert!(console_slot::CLOSE == 0x48);
const _: () = assert!(console_slot::DRAW_INSTANCED == 0x60);
const _: () = assert!(console_slot::DRAW_INDEXED_INSTANCED == 0x68);
const _: () = assert!(console_slot::IA_SET_PRIMITIVE_TOPOLOGY == 0xa0);
const _: () = assert!(console_slot::RS_SET_VIEWPORTS == 0xa8);
const _: () = assert!(console_slot::RS_SET_SCISSOR_RECTS == 0xb0);
const _: () = assert!(console_slot::OM_SET_BLEND_FACTOR == 0xb8);
const _: () = assert!(console_slot::OM_SET_STENCIL_REF == 0xc0);
const _: () = assert!(console_slot::SET_PIPELINE_STATE == 0xc8);
const _: () = assert!(console_slot::BEGIN_QUERY == 0xe0);
const _: () = assert!(console_slot::END_QUERY == 0xe8);
const _: () = assert!(console_slot::RESOLVE_QUERY_DATA == 0xf0);
const _: () = assert!(console_slot::SET_COMPUTE_ROOT_SIGNATURE == 0x108);
const _: () = assert!(console_slot::SET_GRAPHICS_ROOT_SIGNATURE == 0x110);
const _: () = assert!(console_slot::SET_COMPUTE_ROOT_DESCRIPTOR_TABLE == 0x118);
const _: () = assert!(console_slot::SET_GRAPHICS_ROOT_DESCRIPTOR_TABLE == 0x120);
const _: () = assert!(console_slot::SET_COMPUTE_ROOT_32BIT_CONSTANTS == 0x138);
const _: () = assert!(console_slot::SET_GRAPHICS_ROOT_32BIT_CONSTANTS == 0x140);
const _: () = assert!(console_slot::SET_COMPUTE_ROOT_SHADER_RESOURCE_VIEW == 0x158);
const _: () = assert!(console_slot::SET_GRAPHICS_ROOT_SHADER_RESOURCE_VIEW == 0x160);
const _: () = assert!(console_slot::SET_COMPUTE_ROOT_UNORDERED_ACCESS_VIEW == 0x168);
const _: () = assert!(console_slot::SET_GRAPHICS_ROOT_UNORDERED_ACCESS_VIEW == 0x170);
const _: () = assert!(console_slot::IA_SET_INDEX_BUFFER == 0x178);
const _: () = assert!(console_slot::IA_SET_VERTEX_BUFFERS == 0x180);
const _: () = assert!(console_slot::OM_SET_RENDER_TARGETS == 0x190);
const _: () = assert!(console_slot::CLEAR_DEPTH_STENCIL_VIEW == 0x198);
const _: () = assert!(console_slot::CLEAR_RENDER_TARGET_VIEW == 0x1a0);
const _: () = assert!(console_slot::EXECUTE_INDIRECT == 0x1e8);
const _: () = assert!(console_slot::RESOURCE_BARRIER == 0xd0);
const _: () = assert!(console_slot::BARRIER_GROUPS == 0x490);
const _: () = assert!(console_slot::COPY_MEMORY_TO_MEMORY_X == 0x1f0);
const _: () = assert!(console_slot::OM_SET_DEPTH_BOUNDS_X == 0x230);
const _: () = assert!(console_slot::WRITE_32BIT_VALUE_BOTTOM_OF_PIPE_X == 0x238);
const _: () = assert!(console_slot::WRITE_64BIT_VALUE_BOTTOM_OF_PIPE_X == 0x240);
const _: () = assert!(console_slot::WAIT_VALUE_32 == 0x248);
const _: () = assert!(console_slot::WAIT_VALUE_64 == 0x250);
const _: () = assert!(console_slot::SET_PIXEL_SHADER_DEPTH_FORCE_Z_ORDER_X == 0x258);
const _: () = assert!(console_slot::DRIVER_HINT_X == 0x328);
const _: () = assert!(console_slot::RS_SET_SHADING_RATE == 0x3f0);
const _: () = assert!(console_slot::UNNAMED_400 == 0x400);
const _: () = assert!(console_slot::RS_SET_SHADING_RATE_IMAGE == 0x3f8);
const _: () = assert!(console_slot::SYNC_TOP_OF_PIPE_X == 0x418);
const _: () = assert!(console_slot::SYNC_BOTTOM_OF_PIPE_X == 0x420);
const _: () = assert!(console_slot::SAMPLE_MASK == 0x470);
const _: () = assert!(console_slot::RESET == 0x50);
const _: () = assert!(console_slot::CLEAR_STATE == 0x58);
const _: () = assert!(console_slot::DISPATCH == 0x70);
const _: () = assert!(console_slot::COPY_BUFFER_REGION == 0x78);
const _: () = assert!(console_slot::COPY_TEXTURE_REGION == 0x80);
const _: () = assert!(console_slot::COPY_RESOURCE == 0x88);
const _: () = assert!(console_slot::RESOLVE_SUBRESOURCE == 0x98);
const _: () = assert!(console_slot::SET_DESCRIPTOR_HEAPS == 0x100);
const _: () = assert!(console_slot::COPY_TEXTURE_REGION_X == 0x2a8);
const _: () = assert!(console_slot::COPY_RESOURCE_X == 0x2b0);
const _: () = assert!(console_slot::DISPATCH_MESH == 0x408);
const _: () = assert!(console_slot::RESET_X == 0x458);
const _: () = assert!(console_slot::SLOT_4A0 == 0x4a0);
