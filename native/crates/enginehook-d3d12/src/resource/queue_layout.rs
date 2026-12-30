//! Which queue each role runs on:
//! data fixed at device open. A role is named by the queue it has when
//! every role has its own ([`QueueId`]). The uploads a copy list cannot hold
//! are no role: they are direct lists on the direct queue
//! (`super::upload_queues`).
//!
//! Under vkd3d-proton D3D12 queues share a few `VkQueue`s. Where the copy
//! queue lands in the compute family it shares one with a compute queue of
//! the title (four of them fill the family), and a wait of one then holds
//! the other. There the copy role runs on the direct queue instead. The
//! family is asked from the layer, never guessed from a system or a card.

use std::ffi::c_void;
use std::sync::OnceLock;

use enginehook_core::point::QueueId;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Device};
use windows::core::{IUnknown, Interface};
use windows_core::HRESULT;

use crate::error::Result;
use crate::queue::ComputeQueue;

/// Each role and the queue it runs on.
type Rows = [(QueueId, QueueId)];

/// Every role on a queue of its own: Windows.
const OWN: &Rows = &[
    (QueueId::Direct, QueueId::Direct),
    (QueueId::Compute(0), QueueId::Compute(0)),
    (QueueId::Compute(1), QueueId::Compute(1)),
    (QueueId::Compute(2), QueueId::Compute(2)),
    (QueueId::Compute(3), QueueId::Compute(3)),
    (QueueId::Copy, QueueId::Copy),
];

/// The copy role on the direct queue.
const COPY_ON_DIRECT: &Rows = &[
    (QueueId::Direct, QueueId::Direct),
    (QueueId::Compute(0), QueueId::Compute(0)),
    (QueueId::Compute(1), QueueId::Compute(1)),
    (QueueId::Compute(2), QueueId::Compute(2)),
    (QueueId::Compute(3), QueueId::Compute(3)),
    (QueueId::Copy, QueueId::Direct),
];

/// The layout of one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QueueLayout(&'static Rows);

impl QueueLayout {
    /// The queue `role` runs on.
    pub(crate) fn queue_of(self, role: QueueId) -> QueueId {
        self.0.iter().find(|row| row.0 == role).map_or(role, |row| row.1)
    }

    /// Whether the copy role has a queue of its own.
    pub(crate) fn copy_has_own_queue(self) -> bool {
        self.queue_of(QueueId::Copy) == QueueId::Copy
    }
}

/// What the settings ask (`copy_queue`), for a comparison.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CopyQueueAsked {
    /// Own queue unless the layer says it is shared with compute.
    #[default]
    Auto,
    /// Its own queue.
    Own,
    /// The title's direct queue.
    Direct,
}

static ASKED: OnceLock<CopyQueueAsked> = OnceLock::new();

#[cfg(test)]
thread_local! {
    /// A test's own answer for the uploaders its thread makes.
    pub(crate) static FORCED: std::cell::Cell<Option<CopyQueueAsked>> = const { std::cell::Cell::new(None) };
}

/// Says what the settings ask, before the device's upload queues are made.
/// Unsaid (tests, tools) is [`CopyQueueAsked::Auto`].
pub fn ask_copy_queue(asked: CopyQueueAsked) {
    let _ = ASKED.set(asked);
}

/// The `VkQueue` families the layer gives the two queue kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Families {
    copy: u32,
    compute: u32,
}

/// The layout for `asked` and what the layer answered (`None`: no layer
/// that shares queues, which is Windows).
fn choose(asked: CopyQueueAsked, families: Option<Families>) -> QueueLayout {
    let shared = match asked {
        CopyQueueAsked::Own => false,
        CopyQueueAsked::Direct => true,
        CopyQueueAsked::Auto => families.is_some_and(|f| f.copy == f.compute),
    };
    QueueLayout(if shared { COPY_ON_DIRECT } else { OWN })
}

/// vkd3d-proton's interop interface (`vkd3d_device_vkd3d_ext.idl`), up to
/// the one method called; the others keep its slot in the table.
#[windows::core::interface("39da4e09-bd1c-4198-9fae-86bbe3be41fd")]
unsafe trait IDxvkInteropDevice: IUnknown {
    unsafe fn adapter(&self, iid: *const c_void, object: *mut *mut c_void) -> HRESULT;
    unsafe fn instance_extensions(&self, count: *mut u32, names: *mut *const u8) -> HRESULT;
    unsafe fn device_extensions(&self, count: *mut u32, names: *mut *const u8) -> HRESULT;
    unsafe fn device_features(&self, features: *mut *const c_void) -> HRESULT;
    unsafe fn vulkan_handles(&self, instance: *mut *mut c_void, physical: *mut *mut c_void, device: *mut *mut c_void) -> HRESULT;
    unsafe fn queue_info(&self, queue: *mut c_void, vk_queue: *mut *mut c_void, family: *mut u32) -> HRESULT;
}

/// The families of `copy` and of a compute queue made for the question.
/// `None` without the interface: nothing more is created then.
fn families(device: &ID3D12Device, copy: &ID3D12CommandQueue) -> Result<Option<Families>> {
    let Ok(interop) = device.cast::<IDxvkInteropDevice>() else { return Ok(None) };
    let compute = ComputeQueue::create(device)?;
    let family = |queue: &ID3D12CommandQueue| {
        let (mut vk_queue, mut family) = (std::ptr::null_mut(), u32::MAX);
        // SAFETY: a live queue of this device and two places for the answer.
        let answer = unsafe { interop.queue_info(queue.as_raw(), &mut vk_queue, &mut family) };
        answer.is_ok().then_some(family)
    };
    Ok(family(copy).zip(family(compute.raw())).map(|(copy, compute)| Families { copy, compute }))
}

/// Fixes the layout of `device`, whose copy queue is `copy`, and says it.
pub(crate) fn of_device(device: &ID3D12Device, copy: &ID3D12CommandQueue) -> Result<QueueLayout> {
    let asked = ASKED.get().copied().unwrap_or_default();
    #[cfg(test)]
    let asked = FORCED.get().unwrap_or(asked);
    let families = families(device, copy)?;
    let layout = choose(asked, families);
    let said = format!(
        "copy={} asked={asked:?} families={}",
        layout.queue_of(QueueId::Copy),
        families.map_or_else(|| "not-asked".to_owned(), |f| format!("copy:{},compute:{}", f.copy, f.compute)),
    );
    tracing::info!("queue layout: {said}");
    enginehook_contract::sink::add_start_fact("queues", said);
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_role_has_one_row_and_runs_on_a_role_that_keeps_its_queue() {
        for rows in [OWN, COPY_ON_DIRECT] {
            let layout = QueueLayout(rows);
            for (role, _) in OWN {
                assert_eq!(rows.iter().filter(|row| row.0 == *role).count(), 1, "{role}");
                let queue = layout.queue_of(*role);
                assert_eq!(layout.queue_of(queue), queue, "{role}");
            }
            assert_eq!(rows.len(), OWN.len());
        }
        assert!(OWN.iter().all(|(role, queue)| role == queue));
        let moved: Vec<_> = COPY_ON_DIRECT.iter().filter(|(role, queue)| role != queue).collect();
        assert_eq!(moved, [&(QueueId::Copy, QueueId::Direct)]);
    }

    #[test]
    fn the_copy_role_moves_only_when_it_shares_the_compute_family_or_is_told_to() {
        let same = Some(Families { copy: 1, compute: 1 });
        let apart = Some(Families { copy: 2, compute: 1 });
        for (asked, families, own) in [
            (CopyQueueAsked::Auto, None, true),
            (CopyQueueAsked::Auto, apart, true),
            (CopyQueueAsked::Auto, same, false),
            (CopyQueueAsked::Own, same, true),
            (CopyQueueAsked::Direct, None, false),
            (CopyQueueAsked::Direct, apart, false),
        ] {
            assert_eq!(choose(asked, families).copy_has_own_queue(), own, "{asked:?} {families:?}");
        }
    }

    /// Windows' runtime has no interop interface: nothing is asked and every
    /// role keeps its own queue.
    #[test]
    fn a_device_without_the_interface_keeps_every_queue() {
        let device = crate::texture::gpu_detile::tests::warp_device();
        let copy = crate::queue::CopyQueue::create(&device).unwrap();
        assert_eq!(families(&device, copy.raw()).unwrap(), None);
    }
}
