//! Smooth+'s own queue to the screen. A present runs behind everything sent
//! to its swap chain's queue before it. On the graphics queue a held picture
//! therefore waits for work of the next frame too, by a time that varies. So
//! where Smooth+ is on as the swap chain is made, the chain belongs to this
//! queue: the picture is composed on the graphics queue into a texture of
//! ours, copied to the back buffer here, and its flip waits for nothing else.
use std::sync::{Arc, Mutex, MutexGuard};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use crate::host::transition;

struct Slot {
    picture: ID3D12Resource,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    /// The value behind this slot's last copy.
    sent: u64,
}

#[derive(Default)]
struct Slots {
    slots: Vec<Slot>,
    /// The slot being composed.
    open: Option<usize>,
    sent: u64,
}

pub(crate) struct PresentQueue {
    pub(crate) queue: ID3D12CommandQueue,
    graphics: ID3D12CommandQueue,
    /// Signalled by the graphics queue behind a composition.
    composed: ID3D12Fence,
    /// Signalled here behind a copy, or behind a present.
    done: ID3D12Fence,
    slots: Mutex<Slots>,
}

static CURRENT: Mutex<Option<Arc<PresentQueue>>> = Mutex::new(None);

/// The queue the swap chain belongs to, if it is not the graphics queue.
pub(crate) fn current() -> Option<Arc<PresentQueue>> {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// For the swap chain about to be made. None: it goes on the graphics queue.
pub(crate) fn choose(
    device: &ID3D12Device,
    graphics: &ID3D12CommandQueue,
) -> Option<Arc<PresentQueue>> {
    let made = crate::pacing::plus_asked()
        .then(|| PresentQueue::new(device, graphics))
        .and_then(|made| {
            made.inspect_err(|error| {
                tracing::warn!(%error, "Smooth+: no queue of its own, presenting on the graphics queue");
            })
            .ok()
        })
        .map(Arc::new);
    CURRENT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone_from(&made);
    made
}

/// Before the swap chain's buffers are made again.
pub(crate) fn idle() {
    if let Some(queue) = current() {
        queue.drain();
    }
}

impl PresentQueue {
    fn new(device: &ID3D12Device, graphics: &ID3D12CommandQueue) -> windows::core::Result<Self> {
        // SAFETY: plain object creation. High priority lets the short copy
        // and the generation run while the next frame is being drawn.
        unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0,
                    ..Default::default()
                })?;
            crate::host::name(&queue, || "VINT present queue".into());
            tracing::info!("Smooth+: the swap chain has a queue of its own");
            Ok(Self {
                queue,
                graphics: graphics.clone(),
                composed: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                done: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                slots: Mutex::default(),
            })
        }
    }

    fn slots(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A texture like `back`, in the state of a presented buffer, for the
    /// graphics queue to compose into. [`Self::send`] must follow.
    pub(crate) fn picture(
        &self,
        device: &ID3D12Device,
        back: &ID3D12Resource,
    ) -> windows::core::Result<ID3D12Resource> {
        // SAFETY: queries and object creation on live objects.
        unsafe {
            let desc = back.GetDesc();
            let finished = self.done.GetCompletedValue();
            let mut slots = self.slots();
            slots.slots.retain(|slot| {
                let old = slot.picture.GetDesc();
                slot.sent > finished
                    || (old.Width, old.Height, old.Format) == (desc.Width, desc.Height, desc.Format)
            });
            let like = |slot: &Slot| {
                let old = slot.picture.GetDesc();
                (old.Width, old.Height, old.Format) == (desc.Width, desc.Height, desc.Format)
            };
            let free = (slots.slots.iter()).position(|s| s.sent <= finished && like(s));
            let index = match free {
                Some(index) => index,
                None => {
                    let mut picture: Option<ID3D12Resource> = None;
                    device.CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES {
                            Type: D3D12_HEAP_TYPE_DEFAULT,
                            ..Default::default()
                        },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                            Width: desc.Width,
                            Height: desc.Height,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            Format: desc.Format,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                            ..Default::default()
                        },
                        D3D12_RESOURCE_STATE_PRESENT,
                        None,
                        &mut picture,
                    )?;
                    let allocator: ID3D12CommandAllocator =
                        device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                    let list: ID3D12GraphicsCommandList = device.CreateCommandList(
                        0,
                        D3D12_COMMAND_LIST_TYPE_DIRECT,
                        &allocator,
                        None,
                    )?;
                    list.Close()?;
                    slots.slots.push(Slot {
                        picture: picture.expect("a created texture"),
                        allocator,
                        list,
                        sent: 0,
                    });
                    slots.slots.len() - 1
                }
            };
            slots.open = Some(index);
            Ok(slots.slots[index].picture.clone())
        }
    }

    /// The composition is on the graphics queue: copies it to `back` here
    /// once it has run. The value [`Self::wait`] takes for that copy.
    pub(crate) fn send(&self, back: &ID3D12Resource) -> windows::core::Result<u64> {
        let mut slots = self.slots();
        let value = slots.sent + 1;
        let index = slots.open.take().expect("a picture was composed");
        let slot = &mut slots.slots[index];
        // SAFETY: the slot's last run has finished, and both textures are in
        // the state of a presented buffer between lists.
        unsafe {
            slot.allocator.Reset()?;
            slot.list.Reset(&slot.allocator, None)?;
            let rest = D3D12_RESOURCE_STATE_PRESENT;
            let (from, to) = (
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            slot.list.ResourceBarrier(&[
                transition(&slot.picture, rest, from),
                transition(back, rest, to),
            ]);
            slot.list.CopyResource(back, &slot.picture);
            slot.list.ResourceBarrier(&[
                transition(&slot.picture, from, rest),
                transition(back, to, rest),
            ]);
            slot.list.Close()?;
            self.graphics.Signal(&self.composed, value)?;
            self.queue.Wait(&self.composed, value)?;
            self.queue
                .ExecuteCommandLists(&[Some(windows::core::Interface::cast(&slot.list)?)]);
            self.queue.Signal(&self.done, value)?;
        }
        slot.sent = value;
        slots.sent = value;
        Ok(value)
    }

    /// Until the copy of `value` has run: the picture is ready to flip.
    pub(crate) fn wait(&self, value: u64) {
        // SAFETY: our fence. Without an event the call returns once the
        // value is reached, or the device is gone.
        unsafe {
            if self.done.GetCompletedValue() < value {
                let _ = self.done.SetEventOnCompletion(value, HANDLE::default());
            }
        }
    }

    /// What a present sent to this queue goes before the graphics queue's
    /// next work: generation there reads what the next preparation writes.
    pub(crate) fn before_graphics(&self) -> windows::core::Result<()> {
        let mut slots = self.slots();
        slots.sent += 1;
        // SAFETY: our queues and fence.
        unsafe {
            self.queue.Signal(&self.done, slots.sent)?;
            self.graphics.Wait(&self.done, slots.sent)
        }
    }

    fn drain(&self) {
        let mut slots = self.slots();
        slots.sent += 1;
        let value = slots.sent;
        slots.open = None;
        // SAFETY: our queue and fence.
        let sent = unsafe { self.queue.Signal(&self.done, value) };
        drop(slots);
        match sent {
            Ok(()) => self.wait(value),
            Err(error) => tracing::warn!(%error, "Smooth+: the present queue did not drain"),
        }
    }
}
