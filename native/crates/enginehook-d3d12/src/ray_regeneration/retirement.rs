// VINT, 2026-12-30. Adapted from the VINT renderer for EngineHook.
//! Each recorded list owns its private descriptors and SDK work until
//! its actual direct-queue fence completes. Neither a present nor an
//! upscaler dispatch is evidence of GPU retirement.
use super::*;
use crate::descriptor::{identity, view_word};
use crate::fence::FenceTimeline;
use std::collections::HashMap;
use std::sync::LazyLock;

pub(super) const WIDTH: u32 = 1024;
const TABLES: u32 = 32;

fn capacity(original: u32, limit: u32) -> u32 {
    ((limit.saturating_sub(original) / WIDTH).min(TABLES)) * WIDTH
}

pub(crate) fn extra_slots(original: u32) -> u32 {
    if !enabled() || crate::gpu_build::VIEW_SLOTS != u32::MAX {
        return 0;
    }
    let extra = capacity(
        original,
        crate::gpu_build::view_slots().min(view_word::VISIBLE_WORDS),
    );
    if extra == 0 {
        tracing::warn!("Ray Regeneration kept title lighting because the view heap is full");
    }
    extra
}

static CLOCK: OnceLock<Arc<dyn FenceTimeline>> = OnceLock::new();

pub(crate) fn timeline(clock: Arc<dyn FenceTimeline>) {
    if enabled() {
        let _ = CLOCK.set(clock);
    }
}

#[derive(Clone)]
pub(super) struct Published {
    pub frame: u64,
    pub source: usize,
    pub channel: Surface,
    pub work: Arc<Work>,
}

struct Shadow {
    frame: u64,
    channel: Surface,
    base: u32,
    target: u32,
    source: usize,
}

enum Event {
    Draw(Shadow),
    Produced(Published),
}

#[derive(Default)]
struct Held {
    objects: Vec<Box<dyn Send>>,
    events: Vec<Event>,
    fence: Option<u64>,
    slots: u32,
    started: u32,
    prepared: bool,
}

#[derive(Default)]
struct Queue {
    lists: HashMap<Recording, Held>,
    current: [Option<Published>; 3],
}

static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(Mutex::default);
fn queue() -> std::sync::MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner())
}

impl Queue {
    fn reclaim(&mut self, completed: u64) {
        self.lists
            .retain(|_, held| held.fence.is_none_or(|f| f > completed));
    }

    fn free(&self, count: u32) -> Option<u32> {
        let used = self.lists.values().fold(0, |mask, held| mask | held.slots);
        let slot = used.trailing_ones();
        (slot < count).then_some(slot)
    }
}

pub(super) fn hold(id: Recording, object: impl Send + 'static) {
    queue()
        .lists
        .entry(id)
        .or_default()
        .objects
        .push(Box::new(object));
}

pub(super) fn available(channel: Surface, id: Recording) -> bool {
    let Some(completed) = CLOCK.get().and_then(|clock| clock.completed().ok()) else {
        return false;
    };
    let mut q = queue();
    q.reclaim(completed);
    let bit = 1 << channel.index();
    // The previous use of this SDK context must already have an ordered
    // place on the direct queue. Parallel recordings cannot assume order.
    if q.lists
        .values()
        .any(|held| held.fence.is_none() && held.started & bit != 0)
    {
        return false;
    }
    q.lists.entry(id).or_default().started |= bit;
    true
}

pub(super) fn publish(id: Recording, output: Published) {
    queue()
        .lists
        .entry(id)
        .or_default()
        .events
        .push(Event::Produced(output));
}

pub(crate) fn shadow(id: Recording, base: u32, channel: Surface) -> Option<u32> {
    CLOCK.get()?;
    let info = *FRAME.lock().unwrap_or_else(|e| e.into_inner());
    if info.sizes == [0; 4] {
        return None;
    }
    let heap = identity::get()?;
    let first = heap.plan().made();
    let count = heap.private_slots() / WIDTH;
    if count == 0 {
        return None;
    }
    let mut q = queue();
    if let Some(held) = q.lists.get(&id) {
        for event in held.events.iter().rev() {
            match event {
                Event::Produced(p) if p.channel == channel => break,
                Event::Draw(d) if d.channel == channel && d.frame == info.id && d.base == base => {
                    return Some(d.target * 32);
                }
                _ => {}
            }
        }
    }
    // Only glass has a known earlier-recorded consumer. For the other
    // channels avoid overriding even the base word absent a real producer.
    if channel != Surface::Glass {
        let ready = |p: &Published| p.channel == channel && p.frame == info.id;
        if !q.current[channel.index()].as_ref().is_some_and(ready)
            && !q.lists.values().any(|held| {
                held.events
                    .iter()
                    .any(|event| matches!(event, Event::Produced(p) if ready(p)))
            })
        {
            return None;
        }
    }
    let slot = q.free(count)?;
    let target = first + slot * WIDTH;
    let source = views::snapshot(base, target, channel)?;
    let held = q.lists.entry(id).or_default();
    held.slots |= 1 << slot;
    held.events.push(Event::Draw(Shadow {
        frame: info.id,
        channel,
        base,
        target,
        source,
    }));
    Some(target * 32)
}

fn matches(frame: u64, source: usize, produced: u64, output: usize) -> bool {
    source != 0 && source == output && frame == produced
}

// Lists can be recorded in a different order to submission, especially
// for glass. Start with a private snapshot of the title lighting, replacing
// just its reflection SRV when an earlier producer actually reached the queue.
pub(crate) fn submitting(id: Recording) {
    if !enabled() {
        return;
    }
    let Some(heap) = identity::get() else { return };
    let mut q = queue();
    let Queue { lists, current } = &mut *q;
    let Some(held) = lists.get_mut(&id) else {
        return;
    };
    if held.prepared {
        return;
    }
    held.prepared = true;
    for event in &held.events {
        match event {
            Event::Produced(output) => current[output.channel.index()] = Some(output.clone()),
            Event::Draw(d) => {
                let Some(output) = &current[d.channel.index()] else {
                    continue;
                };
                if !matches(d.frame, d.source, output.frame, output.source) {
                    continue;
                }
                let slot = d.target + d.channel.entry() as u32;
                // SAFETY: still before this recording's first Execute. Only
                // this list owns the slot, with the work kept until its fence.
                unsafe {
                    heap.device().CreateShaderResourceView(
                        &output.work.images.colour,
                        None,
                        heap.visible_cpu(slot),
                    );
                }
                held.objects.push(Box::new(output.work.clone()));
                ACTIVITY[d.channel.index()].mark(BOUND);
                static LOG: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
                if !LOG[d.channel.index()].swap(true, Ordering::Relaxed) {
                    tracing::info!(channel=?d.channel, frame=d.frame, "Ray Regeneration lighting bound");
                }
            }
        }
    }
}

pub(crate) fn submitted(id: Recording, value: u64) {
    if enabled() && value != 0 {
        if let Some(held) = queue().lists.get_mut(&id) {
            held.fence = Some(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_slots_only_return_after_the_recording_fence() {
        let mut q = Queue::default();
        q.lists.entry((1, 1)).or_default().slots = 1;
        q.lists.insert(
            (1, 2),
            Held {
                slots: 2,
                fence: Some(9),
                ..Default::default()
            },
        );
        q.reclaim(8);
        assert_eq!(q.free(2), None);
        q.reclaim(9);
        assert_eq!(q.free(2), Some(1));
        assert!(q.lists.contains_key(&(1, 1)));
    }

    #[test]
    fn insufficient_heap_or_wrong_producer_declines_lighting() {
        assert_eq!(capacity(1024, 2047), 0);
        assert_eq!(capacity(1024, 2048), WIDTH);
        assert!(matches(7, 12, 7, 12));
        assert!(!matches(7, 12, 8, 12));
        assert!(!matches(7, 12, 7, 10));
        assert!(!matches(7, 0, 7, 0));
    }
}
