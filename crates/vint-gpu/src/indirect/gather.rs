//! A single ExecuteIndirect for the original eight ordered parts of a
//! gather. Each record updates only USER_GROUP_BASE in the existing root.

use super::{HostList, SPLIT};
use windows::Win32::Graphics::Direct3D12::*;

pub(super) const STRIDE: u32 = size_of::<[u32; 4]>() as u32;

pub(crate) struct GatherBatch {
    signature: ID3D12CommandSignature,
    base: (u32, u32),
}

impl GatherBatch {
    #[cfg(feature = "bench")]
    pub(crate) const STRIDE_BYTES: u32 = STRIDE;

    /// Build once with the compute PSO. The caller has located the exact
    /// constant in its root signature. A refusal leaves ordinary splits usable.
    pub(crate) fn prepare(
        device: &ID3D12Device,
        root: &ID3D12RootSignature,
        base: (u32, u32),
    ) -> Option<Self> {
        let arguments = [
            D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
                Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                    Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 {
                        RootParameterIndex: base.0,
                        DestOffsetIn32BitValues: base.1,
                        Num32BitValuesToSet: 1,
                    },
                },
            },
            D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
                ..Default::default()
            },
        ];
        let desc = D3D12_COMMAND_SIGNATURE_DESC {
            ByteStride: STRIDE,
            NumArgumentDescs: arguments.len() as u32,
            pArgumentDescs: arguments.as_ptr(),
            NodeMask: 0,
        };
        let mut signature = None;
        // SAFETY: the two descriptors and matching root live for creation.
        if let Err(error) = unsafe { device.CreateCommandSignature(&desc, root, &mut signature) } {
            tracing::warn!(%error, ?base, "gather command signature refused");
            return None;
        }
        let signature = signature?;
        #[cfg(feature = "diagnostics")]
        crate::passes::signature(&signature, 2);
        Some(Self { signature, base })
    }

    pub(crate) fn matches(&self, base: (u32, u32)) -> bool {
        self.base == base
    }

    /// On failure no split dispatch was charged or recorded. The caller
    /// can still try the ordinary scratch layout and command signature.
    pub(crate) fn bound_split(
        &self,
        list: &HostList,
        src: (&ID3D12Resource, u64),
    ) -> Option<(ID3D12Resource, u64)> {
        super::split_into(list, src, true)
    }

    /// After the normal bind, consume the records from Self::bound_split.
    /// The caller resets the base and invalidates its root constant cache.
    pub(crate) fn execute(&self, list: &HostList, buffer: &ID3D12Resource, offset: u64) {
        list.keep(&self.signature);
        // SAFETY: the list owns the scratch slot for all SPLIT records.
        // Its clamp barrier precedes the fetch and the matching root is bound.
        unsafe {
            list.list
                .ExecuteIndirect(&self.signature, SPLIT, buffer, offset, None, 0);
        }
    }
}
