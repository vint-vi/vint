//! The timeline over real queues of the software adapter.

use enginehook_contract::plan::LoadLane;
use enginehook_core::timeline::{Item, LABEL_REGRESS, ROOM, Timeline};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::*;
use crate::queue::{ComputeQueue, DirectQueue};
use crate::fence::wait_raw;
use crate::resource::buffer::committed_buffer;

/// Large enough that a copy started too early is seen in the words.
const BYTES: u64 = 1 << 20;
const FRAMES: u64 = 24;

struct Queued {
    device: ID3D12Device,
    clocks: Clocks,
    waited_uploads: [AtomicU64; ENGINE_QUEUES],
    /// The lists and their allocators, for as long as the queues may run them.
    lists: Vec<(ID3D12CommandAllocator, ID3D12CommandList)>,
}

impl Queued {
    fn new() -> Self {
        let device = crate::texture::gpu_detile::tests::warp_device();
        let queue = Arc::new(DirectQueue::create(&device).unwrap());
        let clock = QueueClock::new(queue.create_fence(&device).unwrap(), QueueId::Direct);
        let mut clocks: Clocks = std::array::from_fn(|index| {
            let queue = Arc::new(ComputeQueue::create(&device).unwrap());
            let clock = QueueClock::new(queue.create_fence(&device).unwrap(), QueueId::Compute((index as u8).max(1) - 1));
            Some(Arc::new(EngineQueue { queue, clock }) as Arc<dyn Clock>)
        });
        clocks[0] = Some(Arc::new(EngineQueue { queue, clock }));
        Self { clocks, waited_uploads: Default::default(), lists: Vec::new(), device }
    }

    fn host<'a>(&'a self, spare: &'a mut Vec<Vec<Option<ID3D12CommandList>>>) -> Queues<'a> {
        Queues { clocks: &self.clocks, uploads: None, riders: None, waited_uploads: &self.waited_uploads, spare, open: None, aboard: None }
    }

    /// A closed list for `queue` that copies one buffer into another.
    fn copy(&mut self, queue: QueueId, from: &ID3D12Resource, to: &ID3D12Resource) -> Work {
        let kind = if queue == QueueId::Direct { D3D12_COMMAND_LIST_TYPE_DIRECT } else { D3D12_COMMAND_LIST_TYPE_COMPUTE };
        // SAFETY: a live device; the copy lies in both buffers; the allocator
        // is kept in `lists`.
        unsafe {
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(kind).unwrap();
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, kind, &allocator, None).unwrap();
            list.CopyBufferRegion(to, 0, from, 0, BYTES);
            list.Close().unwrap();
            let list: ID3D12CommandList = list.cast().unwrap();
            self.lists.push((allocator, list.clone()));
            Work::Lists(vec![Some(list)])
        }
    }

    fn pump(&self, timeline: &mut Timeline<Work>) {
        assert!(timeline.pump(&mut self.host(&mut Vec::new())).unwrap().is_none());
    }
}

fn item(work: Option<Work>, waits: &[(u8, u64)], writes: &[(u8, u64)], ends: bool) -> Item<Work> {
    let gpu = matches!(work, Some(Work::Lists(_)));
    Item { waits: waits.to_vec(), update: 0, work, gpu, writes: writes.to_vec(), ends, outside: false }
}

/// Frames of the title's shape, the waiting queue submitted before the
/// writing one: the direct queue writes a buffer, two compute queues taken in
/// turn copy it on, the direct queue reads the end of the chain. Every word
/// read back is that frame's, and the direct queue's clock covers the held work.
#[test]
fn held_work_runs_in_label_order_on_real_queues() {
    let mut queues = Queued::new();
    let device = queues.device.clone();
    let buffer = |heap, state| committed_buffer(&device, heap, state, BYTES, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let chain: Vec<ID3D12Resource> = (0..3).map(|_| buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON)).collect();
    let mut timeline = Timeline::new();
    let mut read = Vec::new();
    for frame in 1..=FRAMES {
        let source = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
        let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
        let mut words = std::ptr::null_mut();
        // SAFETY: a mapped upload buffer of `BYTES` bytes.
        unsafe {
            source.Map(0, None, Some(&mut words)).unwrap();
            std::slice::from_raw_parts_mut(words.cast::<u64>(), BYTES as usize / 8).fill(frame);
        }
        let first = QueueId::Compute((frame % 4) as u8);
        let second = QueueId::Compute(((frame + 1) % 4) as u8);
        let works = [
            queues.copy(second, &chain[1], &chain[2]),
            queues.copy(first, &chain[0], &chain[1]),
            queues.copy(QueueId::Direct, &source, &chain[0]),
            queues.copy(QueueId::Direct, &chain[2], &back),
        ];
        let [last, middle, start, end] = works.map(Some);
        let mut push = |queue, item| {
            let value = timeline.push(queue, item).unwrap();
            queues.pump(&mut timeline);
            (timeline.holds(queue).unwrap(), value)
        };
        assert!(push(second, item(last, &[(1, frame)], &[(2, frame)], true)).0);
        assert!(push(first, item(middle, &[(0, frame)], &[(1, frame)], true)).0);
        assert!(!push(QueueId::Direct, item(start, &[], &[(0, frame)], false)).0);
        assert_eq!(push(QueueId::Direct, item(end, &[(2, frame)], &[], true)), (false, Some(frame * ROOM)));
        assert!(timeline.held_text().is_empty());
        read.push((back, source));
    }
    wait_raw(queues.clocks[0].as_ref().unwrap().fence(), FRAMES * ROOM, FRAMES * ROOM, 30_000).unwrap();
    for (frame, (back, _)) in (1..).zip(&read) {
        let mut words = std::ptr::null_mut();
        // SAFETY: a mapped readback buffer of `BYTES` bytes, written before
        // the clock's value.
        let words = unsafe {
            back.Map(0, None, Some(&mut words)).unwrap();
            std::slice::from_raw_parts(words.cast::<u64>(), BYTES as usize / 8)
        };
        assert!(words.iter().all(|&word| word == frame), "frame {frame} read another frame's words");
    }
    // SAFETY: a live device.
    unsafe { device.GetDeviceRemovedReason() }.unwrap();
}

/// A queue that notes how many lists each execute has.
struct Noted {
    of: Arc<dyn Clock>,
    executes: Arc<std::sync::Mutex<Vec<usize>>>,
}

impl Clock for Noted {
    fn owner(&self) -> &ID3D12CommandQueue {
        self.of.owner()
    }

    fn fence(&self) -> &ID3D12Fence {
        self.of.fence()
    }

    fn execute(&self, lists: &[Option<ID3D12CommandList>]) -> Result<()> {
        self.executes.lock().unwrap().push(lists.len());
        self.of.execute(lists)
    }

    fn signal(&self, value: u64) -> Result<()> {
        self.of.signal(value)
    }
}

/// A batch cut before a wait nobody had met yet, held for its first label:
/// when both labels come with one signal the cut is for nothing and the batch
/// is one execute again. With the second label from another queue it is two.
#[test]
fn a_held_batch_whose_second_wait_is_met_too_is_one_execute() {
    for (apart, wanted) in [(false, vec![2]), (true, vec![1, 1])] {
        let mut queues = Queued::new();
        let device = queues.device.clone();
        let buffer = |heap, state| committed_buffer(&device, heap, state, BYTES, D3D12_RESOURCE_FLAG_NONE).unwrap();
        let source = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
        let to: Vec<ID3D12Resource> = (0..4).map(|_| buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON)).collect();
        let executes = Arc::new(std::sync::Mutex::new(Vec::new()));
        queues.clocks[0] = Some(Arc::new(Noted { of: queues.clocks[0].take().unwrap(), executes: Arc::clone(&executes) }));
        let [first, second] = [0, 1].map(|at| Some(queues.copy(QueueId::Direct, &source, &to[at])));
        let mut timeline = Timeline::new();
        timeline.push(QueueId::Direct, item(first, &[(0, 1)], &[], false)).unwrap();
        timeline.push(QueueId::Direct, item(second, &[(1, 1)], &[], true)).unwrap();
        queues.pump(&mut timeline);
        assert!(executes.lock().unwrap().is_empty());
        // The writers' lists stand still, so neither label is over on the GPU.
        // SAFETY: a live device and queues; the gate is raised below.
        let gate: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let mut release = crate::test_gpu_release::GpuWaitRelease::new(&device).wait(&gate, 1);
        for clock in queues.clocks[1..3].iter().flatten() {
            release = release.queue(clock.owner());
            // SAFETY: as above.
            unsafe { clock.owner().Wait(&gate, 1) }.unwrap();
        }
        let works = [0, 1].map(|at| Some(queues.copy(QueueId::Compute(at), &source, &to[2 + usize::from(at)])));
        let [one, other] = works;
        if apart {
            timeline.push(QueueId::Compute(0), item(one, &[], &[(0, 1)], true)).unwrap();
            timeline.push(QueueId::Compute(1), item(other, &[], &[(1, 1)], true)).unwrap();
        } else {
            timeline.push(QueueId::Compute(0), item(one, &[], &[(0, 1), (1, 1)], true)).unwrap();
        }
        queues.pump(&mut timeline);
        assert_eq!(*executes.lock().unwrap(), wanted, "apart: {apart}");
        // SAFETY: a live fence, raised from the CPU.
        unsafe { gate.Signal(1) }.unwrap();
        wait_raw(queues.clocks[0].as_ref().unwrap().fence(), ROOM, ROOM, 5_000).unwrap();
        drop(release);
    }
}

/// Two queues that wait for each other: neither gets a call, the report names
/// them, and the process ends with nothing waiting in the driver.
#[test]
fn a_cycle_of_the_title_hands_the_queues_nothing() {
    let queues = Queued::new();
    let mut timeline: Timeline<Work> = Timeline::new();
    for (queue, wait, write) in [(QueueId::Direct, 0, 1), (QueueId::Compute(0), 1, 0)] {
        timeline.push(queue, item(None, &[(wait, 1)], &[(write, 1)], true)).unwrap();
        queues.pump(&mut timeline);
    }
    assert_eq!((timeline.issued(QueueId::Direct).unwrap(), timeline.issued(QueueId::Compute(0)).unwrap()), (0, 0));
    assert!(timeline.held_text().contains("the title's queues wait for one another"));
}

/// A refusal of the timeline comes through with the host's own names beside
/// it.
#[test]
fn refusals_come_through() {
    let mut queues = Queued::new();
    queues.clocks[4] = None;
    let mut timeline: Timeline<Work> = Timeline::new();
    timeline.push(QueueId::Direct, item(None, &[], &[(0, 2)], false)).unwrap();
    timeline.push(QueueId::Direct, item(None, &[], &[(0, 1)], false)).unwrap();
    let mut spare = Vec::new();
    let mut host = queues.host(&mut spare);
    assert_eq!(timeline.pump(&mut host).err().unwrap().name, LABEL_REGRESS);
    let missing = host.wait(QueueId::Compute(3), Point::Queue(QueueId::Direct, 1)).unwrap_err();
    assert_eq!(missing.name, NO_CLOCK);
    let lane = host.completed(Point::Storage(LoadLane::Buffers, 1)).unwrap_err();
    assert_eq!(lane.name, NO_CLOCK);
    let uploads = host.completed(Point::Queue(QueueId::Copy, 1)).unwrap_err();
    assert_eq!(uploads.name, NO_CLOCK, "no uploader is bound");
}

/// The direct lists of an upload go in front of the title's in one call, and
/// in a call of their own when the next native call is another.
#[test]
fn uploads_aboard_leave_in_front_of_the_titles_lists_or_alone() {
    use crate::resource::upload::{Class, Engine, Region, Uploader};
    let mut queues = Queued::new();
    let device = queues.device.clone();
    let queue = Arc::new(DirectQueue::create(&device).unwrap());
    let up = Uploader::new(&device, &queue).unwrap();
    let clock = QueueClock::new(queue.create_fence(&device).unwrap(), QueueId::Direct);
    let executes = Arc::new(std::sync::Mutex::new(Vec::new()));
    queues.clocks[0] = Some(Arc::new(Noted { of: Arc::new(EngineQueue { queue, clock }), executes: Arc::clone(&executes) }));
    let buffer = |heap, state| committed_buffer(&device, heap, state, BYTES, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let source = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
    let to = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
    let aboard = || {
        let value = up.record(up.lease_for(&to, Region::WHOLE, Class::Visible).on(Engine::Direct), |_| Ok(None)).unwrap();
        up.timeline().visible_for(true).unwrap();
        value
    };
    let [first, second] = [0, 1].map(|_| Some(queues.copy(QueueId::Direct, &source, &to)));
    let mut timeline = Timeline::new();
    let mut pump = |queue, item| {
        timeline.push(queue, item).unwrap();
        let mut spare = Vec::new();
        let mut host = queues.host(&mut spare);
        (host.riders, host.uploads) = (Some(&**up.timeline()), Some(Engine::ALL.map(|engine| up.timeline().fence(engine))));
        assert!(timeline.pump(&mut host).unwrap().is_none());
    };
    let rode = aboard();
    pump(QueueId::Direct, item(first, &[], &[], true));
    assert_eq!(*executes.lock().unwrap(), [2], "one call: the upload's list, then the title's");
    up.wait_copy(rode, 5_000).unwrap();
    let alone = aboard();
    pump(QueueId::Compute(0), item(None, &[], &[], true));
    up.wait_copy(alone, 5_000).unwrap();
    pump(QueueId::Direct, item(second, &[], &[], true));
    assert_eq!(*executes.lock().unwrap(), [2, 1], "nothing was aboard for the second");
    wait_raw(queues.clocks[0].as_ref().unwrap().fence(), 2 * ROOM, 2 * ROOM, 5_000).unwrap();
}
