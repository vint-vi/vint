//! What the calling thread is asking the graphics driver for, so that the
//! memory build can put the driver's own allocations under a name (the driver
//! tells nobody what a block of its is for).
//!
//! Only the `memory` feature keeps the word; without it [`enter`] is empty.
//! The word lives in a slot of the thread's own block that Windows makes with
//! the thread: the reader is the OS heap's hook, which also runs before a new
//! thread has its ordinary thread-local storage.

/// The work a driver allocation is put under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Doing {
    /// None of the calls below: a recorded command, or a thread of the driver's.
    Other = 0,
    PipelineGraphics,
    PipelineMesh,
    PipelineCompute,
    /// Allocators and lists: create, reset, close.
    CommandTitle,
    CommandUpload,
    CommandTimers,
    CommandOther,
    DescriptorHeap,
    Submit,
    Heap,
    Resource,
    Storage,
    Upscaler,
    Present,
    DeviceOpen,
    /// Memory heaps the CPU writes and the card reads.
    HeapUpload,
    /// Memory heaps the CPU reads.
    HeapReadback,
    StagingRing,
    DescriptorArena,
    VideoPlanes,
    /// The title's own readback buffers.
    TitleReadback,
    /// Committed buffers of ours that no other work names.
    Buffer,
    StorageOpen,
    /// Queues, fences and root signatures.
    Queue,
    /// What only a measuring build makes.
    Measuring,
}

/// Every name, by the enum's value.
pub const NAMES: [&str; 26] = [
    "other calls",
    "pipelines, vertex",
    "pipelines, mesh",
    "pipelines, compute",
    "command memory: title lists",
    "command memory: upload lists",
    "command memory: timers",
    "command memory: other lists",
    "descriptor heap",
    "submit",
    "memory heap",
    "resource",
    "DirectStorage",
    "upscaler",
    "present and swap chain",
    "device open",
    "memory heap: upload",
    "memory heap: readback",
    "staging ring",
    "descriptor arena",
    "video planes",
    "title readback buffers",
    "small buffers of ours",
    "DirectStorage open",
    "queues, fences and root signatures",
    "measuring",
];

/// Every work, in the order of [`NAMES`].
pub const ALL: [Doing; NAMES.len()] = [
    Doing::Other,
    Doing::PipelineGraphics,
    Doing::PipelineMesh,
    Doing::PipelineCompute,
    Doing::CommandTitle,
    Doing::CommandUpload,
    Doing::CommandTimers,
    Doing::CommandOther,
    Doing::DescriptorHeap,
    Doing::Submit,
    Doing::Heap,
    Doing::Resource,
    Doing::Storage,
    Doing::Upscaler,
    Doing::Present,
    Doing::DeviceOpen,
    Doing::HeapUpload,
    Doing::HeapReadback,
    Doing::StagingRing,
    Doing::DescriptorArena,
    Doing::VideoPlanes,
    Doing::TitleReadback,
    Doing::Buffer,
    Doing::StorageOpen,
    Doing::Queue,
    Doing::Measuring,
];

impl Doing {
    /// The pipeline kind a create names itself by.
    pub fn pipeline(kind: &str) -> Self {
        match kind {
            "compute" => Self::PipelineCompute,
            "graphics" | "bounds" => Self::PipelineGraphics,
            _ => Self::PipelineMesh,
        }
    }
}

/// Runs `call` with this thread marked as doing `what`.
#[inline(always)]
pub fn during<R>(what: Doing, call: impl FnOnce() -> R) -> R {
    let _doing = enter(what);
    call()
}

/// Marks an allocator's or a list's call: whose it is, the title's unless the
/// caller said otherwise.
#[inline(always)]
pub fn command() -> Guard {
    enter(whose((get() & DOING) as u8))
}

/// Marks a call as `what` unless its caller said already what it is for.
#[inline(always)]
pub fn otherwise(what: Doing) -> Guard {
    enter(ALL.get(get() & DOING).copied().filter(|&said| said != Doing::Other).unwrap_or(what))
}

fn whose(now: u8) -> Doing {
    [Doing::CommandUpload, Doing::CommandTimers, Doing::CommandOther].into_iter().find(|&d| d as u8 == now).unwrap_or(Doing::CommandTitle)
}

/// The byte of the thread's word that holds the [`Doing`]; the rest is the hook's.
pub const DOING: usize = 0xFF;

#[cfg(not(all(feature = "memory", windows)))]
mod word {
    /// Nothing in a build that does not name the driver's memory.
    pub struct Guard(());

    #[inline(always)]
    pub fn enter(_: super::Doing) -> Guard {
        Guard(())
    }

    /// No slot is taken.
    pub fn start() -> bool {
        false
    }

    pub fn get() -> usize {
        0
    }

    pub fn set(_: usize) {}

    /// Nobody measures it.
    pub fn card(_: super::Doing) -> (u64, u64) {
        (0, 0)
    }

    pub fn card_moved(_: usize, _: i64, _: i64) {}
}

#[cfg(all(feature = "memory", windows))]
mod word {
    use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

    use super::{DOING, Doing, NAMES};

    /// What the graphics kernel gave for each work and still holds: blocks, bytes.
    static CARD: [[AtomicI64; 2]; NAMES.len()] = [const { [const { AtomicI64::new(0) }; 2] }; NAMES.len()];

    /// Books a change of the graphics kernel's memory under the work `what`.
    pub fn card_moved(what: usize, blocks: i64, bytes: i64) {
        let row = &CARD[if what < NAMES.len() { what } else { 0 }];
        row[0].fetch_add(blocks, Ordering::Relaxed);
        row[1].fetch_add(bytes, Ordering::Relaxed);
    }

    /// The graphics kernel's live blocks and bytes for `what`.
    pub fn card(what: Doing) -> (u64, u64) {
        let [blocks, bytes] = CARD[what as usize].each_ref().map(|n| n.load(Ordering::Relaxed).max(0) as u64);
        (blocks, bytes)
    }

    /// The slot's number; `NONE` until [`start`].
    static SLOT: AtomicU32 = AtomicU32::new(NONE);
    const NONE: u32 = u32::MAX;
    /// Slots that lie in the thread block itself (`TEB.TlsSlots`).
    const IN_BLOCK: u32 = 64;
    const SLOTS_AT: usize = 0x1480;

    /// Takes the slot. False when Windows has none in the thread block left.
    pub fn start() -> bool {
        // SAFETY: takes one slot for the life of the process.
        let slot = unsafe { windows_sys::Win32::System::Threading::TlsAlloc() };
        if slot >= IN_BLOCK {
            return false;
        }
        SLOT.store(slot, Ordering::Release);
        true
    }

    /// This thread's word: 0 in a new thread and before [`start`].
    #[inline]
    pub fn get() -> usize {
        let slot = SLOT.load(Ordering::Acquire);
        if slot == NONE {
            return 0;
        }
        let value: usize;
        // SAFETY: reads this thread's own slot, which the process holds.
        unsafe { std::arch::asm!("mov {}, gs:[{}]", out(reg) value, in(reg) SLOTS_AT + slot as usize * 8, options(nostack, readonly, preserves_flags)) };
        value
    }

    /// Sets this thread's word.
    #[inline]
    pub fn set(value: usize) {
        let slot = SLOT.load(Ordering::Acquire);
        if slot == NONE {
            return;
        }
        // SAFETY: writes this thread's own slot, which the process holds.
        unsafe { std::arch::asm!("mov gs:[{}], {}", in(reg) SLOTS_AT + slot as usize * 8, in(reg) value, options(nostack, preserves_flags)) };
    }

    /// Puts back what the thread did before.
    pub struct Guard {
        before: usize,
        /// A guard ends on the thread it began on.
        _here: std::marker::PhantomData<*const ()>,
    }

    #[inline]
    pub fn enter(what: Doing) -> Guard {
        let word = get();
        set(word & !DOING | what as usize);
        Guard { before: word & DOING, _here: std::marker::PhantomData }
    }

    impl Drop for Guard {
        #[inline]
        fn drop(&mut self) {
            set(get() & !DOING | self.before);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_thread_says_what_it_does_and_nests() {
            assert!(start());
            assert_eq!(get(), 0);
            set(0x100);
            {
                let _outer = enter(Doing::Submit);
                assert_eq!(get(), 0x100 | Doing::Submit as usize);
                super::super::during(Doing::PipelineMesh, || assert_eq!(get() & DOING, Doing::PipelineMesh as usize));
                assert_eq!(get() & DOING, Doing::Submit as usize);
                assert_eq!(std::thread::spawn(get).join().unwrap(), 0);
            }
            assert_eq!(get(), 0x100);
            {
                let _upload = enter(Doing::CommandUpload);
                let _list = super::super::command();
                assert_eq!(get() & DOING, Doing::CommandUpload as usize, "the caller said whose list it is");
            }
            let _list = super::super::command();
            assert_eq!(get() & DOING, Doing::CommandTitle as usize);
            {
                let _said = super::super::otherwise(Doing::Buffer);
                assert_eq!(get() & DOING, Doing::CommandTitle as usize, "the caller said what it is for");
            }
            card_moved(Doing::CommandTitle as usize, 2, 2 << 20);
            card_moved(Doing::CommandTitle as usize, -1, -(1 << 20));
            assert_eq!(card(Doing::CommandTitle), (1, 1 << 20));
            assert!(super::super::ALL.iter().enumerate().all(|(at, what)| *what as usize == at));
        }
    }
}

pub use word::*;
