use super::*;

/// The title's list type, as `D3D12XBOX_COMMAND_LIST_DESC.Type` carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListKind {
    /// The direct list: type 0.
    Direct,
    /// The compute list: type 2.
    Compute,
}

impl ListKind {
    /// Reads the kind from the descriptor's `Type` field. `0` is direct, `2` is
    /// compute; every other value is `None`, so an unknown type is a refusal
    /// at the caller, never a default.
    pub const fn from_console(type_field: u32) -> Option<Self> {
        match type_field {
            0 => Some(ListKind::Direct),
            2 => Some(ListKind::Compute),
            _ => None,
        }
    }

    /// The console `Type` value the kind was read from.
    pub const fn console_type(self) -> u32 {
        match self {
            ListKind::Direct => 0,
            ListKind::Compute => 2,
        }
    }

    /// The kind's stable name, lowercase with hyphens.
    pub const fn name(self) -> &'static str {
        match self {
            ListKind::Direct => "direct",
            ListKind::Compute => "compute",
        }
    }
}

/// The native list behind a console list, one arm per kind.
///
/// The console list is one object for both kinds; the handle keeps the kind in
/// the type, so `create_on`/`reset_on`/`close` are the same call on either arm
/// and the recording accessor is the one place that decides whether a slot may
/// record into this list. A direct list stays a [`DirectList`]; a compute list
/// is a real host `ID3D12GraphicsCommandList` of type COMPUTE.
pub enum ListHandle {
    /// The title's direct list (graphics and compute recording).
    Direct(DirectList),
    /// The title's async compute list (dispatch and compute-root recording).
    Compute(ComputeList),
}

impl ListHandle {
    /// Creates a closed host list of `kind` on `device`, recording into the
    /// title's borrowed allocator.
    ///
    /// The allocator's type is the kind's: the device refuses a list whose
    /// descriptor names a different type before this call, so the host never
    /// sees a mismatched pair.
    pub fn create_on(
        device: &ID3D12Device,
        kind: ListKind,
        allocator: &AllocatorRef,
    ) -> Result<Self> {
        Ok(match kind {
            ListKind::Direct => ListHandle::Direct(DirectList::create_on(device, allocator)?),
            ListKind::Compute => ListHandle::Compute(ComputeList::create_on(device, allocator)?),
        })
    }

    /// Creates a closed host list of `kind` on `device` with no allocator
    /// (`CreateCommandList1`); the allocator is bound at the first
    /// [`ListHandle::reset_on`].
    pub fn create_closed(device: &ID3D12Device, kind: ListKind) -> Result<Self> {
        Ok(match kind {
            ListKind::Direct => ListHandle::Direct(DirectList::create_closed(device)?),
            ListKind::Compute => ListHandle::Compute(ComputeList::create_closed(device)?),
        })
    }

    /// The list's kind.
    pub const fn kind(&self) -> QueueKind {
        match self {
            ListHandle::Direct(_) => QueueKind::Direct,
            ListHandle::Compute(_) => QueueKind::Compute,
        }
    }

    /// The host list, for the close and for the queue's execute slice.
    pub fn raw(&self) -> &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList {
        match self {
            ListHandle::Direct(list) => list.raw(),
            ListHandle::Compute(list) => list.raw(),
        }
    }

    /// Up to three immediate marker writes (`List::write_marks`): legal on
    /// both kinds.
    pub(super) fn write_marks(&self, marks: [Option<crate::measure::gpu_trail::Write>; 3]) {
        match self {
            ListHandle::Direct(list) => list.write_marks(&marks),
            ListHandle::Compute(list) => list.write_marks(&marks),
        }
    }

    /// Closes the host list.
    pub fn close(&mut self) -> Result<()> {
        match self {
            ListHandle::Direct(list) => list.close(),
            ListHandle::Compute(list) => list.close(),
        }
    }

    /// Reopens the host list onto the title's borrowed allocator.
    pub fn reset_on(&mut self, allocator: &AllocatorRef) -> Result<()> {
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::list_reset(crate::measure::capture::registry::identity(self.raw()));
        match self {
            ListHandle::Direct(list) => list.reset_on(allocator),
            ListHandle::Compute(list) => list.reset_on(allocator),
        }
    }

    /// Binds a compute root descriptor table: legal on both kinds.
    pub fn set_compute_root_descriptor_table(
        &self,
        root: u32,
        table: D3D12_GPU_DESCRIPTOR_HANDLE,
    ) {
        match self {
            ListHandle::Direct(list) => list.set_compute_root_descriptor_table(root, table),
            ListHandle::Compute(list) => list.set_compute_root_descriptor_table(root, table),
        }
    }

    /// Binds a compute root 32-bit constant range: legal on both kinds.
    pub fn set_compute_root_32bit_constants(
        &self,
        root: u32,
        values: &[u32],
        offset: u32,
    ) -> Result<()> {
        match self {
            ListHandle::Direct(list) => list.set_compute_root_32bit_constants(root, values, offset),
            ListHandle::Compute(list) => {
                list.set_compute_root_32bit_constants(root, values, offset)
            }
        }
    }

    /// Binds a compute root shader resource view: legal on both kinds.
    pub fn set_compute_root_shader_resource_view(
        &self,
        root: u32,
        address: D3D12_GPU_VIRTUAL_ADDRESS,
    ) -> Result<()> {
        match self {
            ListHandle::Direct(list) => list.set_compute_root_shader_resource_view(root, address),
            ListHandle::Compute(list) => list.set_compute_root_shader_resource_view(root, address),
        }
    }

    /// Binds a compute root unordered access view: legal on both kinds.
    pub fn set_compute_root_unordered_access_view(
        &self,
        root: u32,
        address: D3D12_GPU_VIRTUAL_ADDRESS,
    ) -> Result<()> {
        match self {
            ListHandle::Direct(list) => list.set_compute_root_unordered_access_view(root, address),
            ListHandle::Compute(list) => list.set_compute_root_unordered_access_view(root, address),
        }
    }
}
