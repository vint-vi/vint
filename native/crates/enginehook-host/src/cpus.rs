//! The host's processor topology and where our own long-lived threads go.
//!
//! One source for both sides: the HLE kernel hook renumbers the title's
//! processor masks with [`Placement::mask`], and our threads (graphics
//! streaming and HLE audio alike) take their ideal processor from the tail of
//! the same order, which no pinned title thread asks for: on a host with fast
//! and slow cores from the fast ones' tail if the title waits for them
//! ([`Work`]), else from the slow ones'.
//!
//! The place of our own threads is a hint only: an ideal processor, never a hard mask or a CPU
//! set, so the OS still runs a placed thread on any idle processor when its
//! ideal one is busy.

/// One logical processor as the OS reports it in its CPU set information.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cpu {
    pub logical: u8,
    /// Physical core: SMT siblings share it (CPU set `CoreIndex`, the same
    /// grouping as `RelationProcessorCore` in GetLogicalProcessorInformationEx).
    pub core: u8,
    /// Last level cache, i.e. the CCD/CCX on AMD parts.
    pub cache: u8,
    /// Higher is faster (P cores over E cores on hybrid parts).
    pub class: u8,
}

/// Title processors the title pins threads to: 0..7 the job workers, 8..12
/// the Subrender workers and the main thread, 13 the title's audio worker
/// (time-critical, and pinned to that one processor: mask `0x2000`).
/// No title mask names
/// a processor past 13 except the default all-processors one.
pub const TITLE_PINNED_PROCESSORS: usize = 14;

/// The first of the title's processors that carry the frame: 8..12 main thread
/// and recording threads, 13 the audio worker. Below it are the job workers,
/// which share a queue and take a job each as they come free.
const FRAME_FROM: usize = 8;
/// How many of the title's processors carry the frame.
const FRAME_SEATS: usize = TITLE_PINNED_PROCESSORS - FRAME_FROM;

/// Spare processors kept even on a host too small to have any past the
/// title's pinned processors: the last ones of the order.
pub const MIN_SPARE: usize = 2;

/// The host's processors, best first: every thread of a faster efficiency class
/// before any of a slower one; within a class one thread per physical core (the
/// shared cache holding most fast cores first, then the rest), then their SMT
/// siblings; low-power cores last. With how many are of the fastest class, and
/// how many are not low-power cores.
///
/// Low-power cores are slow ones that share a cache with no fast core while
/// other slow ones do: made for a PC at rest.
fn by_speed(cpus: &[Cpu]) -> (Vec<u8>, usize, usize) {
    let top = cpus.iter().map(|c| c.class).max().unwrap_or(0);
    let cores_in = |cache: u8| {
        let mut cores: Vec<u8> = cpus
            .iter()
            .filter(|c| c.class == top && c.cache == cache)
            .map(|c| c.core)
            .collect();
        cores.sort_unstable();
        cores.dedup();
        cores.len()
    };
    let home = cpus
        .iter()
        .filter(|c| c.class == top)
        .map(|c| c.cache)
        .max_by(|&a, &b| cores_in(a).cmp(&cores_in(b)).then(b.cmp(&a)))
        .unwrap_or(0);
    let sibling = |c: &Cpu| {
        cpus.iter()
            .filter(|o| o.core == c.core && o.logical < c.logical)
            .count()
    };
    let beside_fast = |c: &Cpu| cores_in(c.cache) > 0;
    let apart = cpus.iter().any(|c| c.class < top && beside_fast(c));
    let low_power = |c: &Cpu| apart && c.class < top && !beside_fast(c);
    let mut order: Vec<_> = cpus
        .iter()
        .map(|c| ((low_power(c), std::cmp::Reverse(c.class), sibling(c), c.cache != home, c.logical), c.logical))
        .collect();
    order.sort_unstable();
    let fast = cpus.iter().filter(|c| c.class == top).count();
    let working = cpus.iter().filter(|c| !low_power(c)).count();
    (order.into_iter().map(|(_, logical)| logical).collect(), fast, working)
}

/// Where the title's threads and ours go on one host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    /// The host's processors, best first ([`by_speed`]).
    order: Vec<u8>,
    /// How many of them, from the first, are of the fastest class.
    fast: usize,
    /// How many of them, from the first, are not low-power cores.
    working: usize,
    /// Ideal processors of our threads the title waits for ([`Work::Waited`]).
    waited: Vec<u8>,
    /// Ideal processors of our other threads ([`Work::Background`]).
    background: Vec<u8>,
}

/// What a thread of ours does, for its place on a host with fast and slow
/// cores. On a host of like cores both kinds share one list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    /// A title thread waits for it, or for a lock it takes: a fast core.
    Waited,
    /// Work with threads to spare: the slow cores.
    Background,
}

/// The placement on a host with these processors (pure).
pub fn placement(cpus: &[Cpu]) -> Placement {
    let (order, fast, working) = by_speed(cpus);
    let mut background = spare_of(&order[..working]);
    let mut waited = background.clone();
    if fast < order.len() {
        background.truncate(working - fast);
        waited = spare_of(&order[..fast]);
    }
    Placement { order, fast, working, waited, background }
}

impl Placement {
    /// The host's mask for a mask of the title's processors (pure).
    ///
    /// The console title was tuned for eight equal cores and numbers its
    /// threads' processors from zero; its low processors carry the hot
    /// threads. Handing processors out in plain index order puts two of those
    /// on one core's SMT siblings on most PCs. On a host of like cores title
    /// processor `i` is entry `i` of the order instead. A mask that names a
    /// processor the host has not got is every processor: Windows refuses such
    /// a mask, which left the thread free to run on all of them.
    ///
    /// With fast and slow cores one processor each is no gift: a frame thread
    /// waits for its own while another fast core idles, and few fast cores
    /// leave some with a slow one for good. There a mask chooses a class. One
    /// that names a frame processor ([`FRAME_FROM`]) is every fast processor,
    /// if there is one for each of those; a job worker's is that too if there
    /// is one for each processor the title pins, else every processor but the
    /// low-power ones. A mask of all the processors the title sees asks for
    /// nothing and stays that.
    pub fn mask(&self, asked: usize) -> usize {
        let every = u32::try_from(self.order.len()).ok().and_then(|n| 1usize.checked_shl(n)).map_or(usize::MAX, |bit| bit - 1);
        if asked == 0 {
            // Windows reads it as every processor.
            return 0;
        }
        if self.fast == self.order.len() {
            if asked & !every != 0 {
                return bits(&self.order);
            }
            return self.order.iter().enumerate().filter(|(i, _)| asked & 1 << i != 0).fold(0, |mask, (_, p)| mask | bits(&[*p]));
        }
        if asked & every == every {
            return bits(&self.order);
        }
        bits(self.room(if asked >> FRAME_FROM != 0 { FRAME_SEATS } else { TITLE_PINNED_PROCESSORS }))
    }

    /// The fast processors if there are `seats` of them, else all but the
    /// low-power ones.
    fn room(&self, seats: usize) -> &[u8] {
        &self.order[..if self.fast >= seats { self.fast } else { self.working }]
    }

    /// How many processors the title's frame threads can run on: what a job
    /// worker that waits without sleeping may take from them.
    pub fn frame_processors(&self) -> usize {
        self.room(FRAME_SEATS).len()
    }
}

/// The mask of these processors; a mask names the first 64 only.
fn bits(processors: &[u8]) -> usize {
    processors.iter().filter_map(|&p| 1usize.checked_shl(p.into())).fold(0, |mask, bit| mask | bit)
}

/// How many physical cores the fastest class has.
fn fastest(cpus: &[Cpu]) -> usize {
    let top = cpus.iter().map(|c| c.class).max();
    let mut cores: Vec<u8> = cpus
        .iter()
        .filter(|c| Some(c.class) == top)
        .map(|c| c.core)
        .collect();
    cores.sort_unstable();
    cores.dedup();
    cores.len()
}

/// Whether every processor is as good as any other for a title thread: one
/// speed class, one last level cache, and a second hardware thread for each of
/// the title's eight cores at least.
pub fn uniform(cpus: &[Cpu]) -> bool {
    cpus.len() >= 16 && cpus.windows(2).all(|pair| (pair[0].class, pair[0].cache) == (pair[1].class, pair[1].cache))
}

/// The processors of `order` our own threads prefer: the entries past the
/// title's [`TITLE_PINNED_PROCESSORS`], last first; at least [`MIN_SPARE`] of them, at most the whole order.
fn spare_of(order: &[u8]) -> Vec<u8> {
    let count = order
        .len()
        .saturating_sub(TITLE_PINNED_PROCESSORS)
        .max(MIN_SPARE)
        .min(order.len());
    order.iter().rev().take(count).copied().collect()
}

// VINT, 2026-12-30. Rank decoder hints by physical neighbours. Preserve
// hybrid placement, including low-power exclusions. Keep the title masks
// and the placement of unrelated workers exactly as they were.
fn decoder_order(cpus: &[Cpu], free: bool) -> Vec<u8> {
    let p = placement(cpus);
    if p.fast < cpus.len() || cpus.is_empty() {
        return p.background;
    }
    let cpu = |logical: &u8| cpus.iter().find(|c| c.logical == *logical).unwrap();
    let pinned = &p.order[..p.order.len().min(TITLE_PINNED_PROCESSORS)];
    let mut candidates = p.background;
    candidates.sort_by_key(|id| {
        let core = cpu(id).core;
        let seat = pinned.iter().rposition(|other| cpu(other).core == core);
        let rank = match seat {
            None => 0,                                      // both siblings free
            Some(13) => 1,                                  // audio sibling
            Some(i) if i < FRAME_FROM => 2,                 // shared job queue
            _ => 3,                                         // recorders last
        };
        (rank, p.order.iter().position(|logical| logical == id))
    });
    if free && let Some(frame) = p.order.get(FRAME_FROM).map(|id| cpu(id).cache)
        && cpus.iter().any(|c| c.cache != frame)
    {
        // Windows can migrate every title thread. Give at most two workers
        // a hint in the usual recording cache. No thread gets a hard mask.
        let mut given = 0;
        candidates.retain(|id| {
            if cpu(id).cache != frame { return true; }
            given += 1;
            given <= 2
        });
    }
    candidates
}

#[cfg(windows)]
static DECODE_HINTS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();

/// Counts available logical and physical processors before sizing the pool.
#[cfg(windows)]
pub fn decode_capacity() -> (usize, usize) {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};
    let logical = std::thread::available_parallelism().map_or(1, usize::from);
    let mut cpus = host_cpus().unwrap_or_default();
    let (mut allowed, mut system) = (0usize, 0usize);
    // SAFETY: the calling process and two writable masks.
    if unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut allowed, &mut system) } != 0 && allowed != 0 {
        cpus.retain(|c| allowed & bits(&[c.logical]) != 0);
    }
    let mut cores: Vec<_> = cpus.iter().map(|c| c.core).collect();
    cores.sort_unstable();
    cores.dedup();
    let physical = if cores.is_empty() { logical.div_ceil(2) } else { cores.len().min(logical) };
    let free = match std::env::var("ENGINEHOOK_TITLE_AFFINITY").as_deref().map(str::trim) {
        Ok("free") => true,
        Ok("fast" | "keep") => false,
        _ => host_uniform(),
    };
    let hints = DECODE_HINTS.get_or_init(|| decoder_order(&cpus, free));
    tracing::info!(logical, physical, free, ?hints, "direct: decode worker topology");
    (logical, physical)
}

#[cfg(windows)]
pub fn place_decode(index: usize) -> Option<u8> {
    let list = DECODE_HINTS.get()?;
    let cpu = list.get(index)?;
    hint(*cpu)
}

/// The [`placement`] on this host, read once. `None` when the OS gives no CPU
/// set information.
#[cfg(windows)]
pub fn host_placement() -> Option<&'static Placement> {
    static PLACEMENT: std::sync::OnceLock<Option<Placement>> = std::sync::OnceLock::new();
    PLACEMENT
        .get_or_init(|| {
            let cpus = host_cpus()?;
            let placement = placement(&cpus);
            tracing::info!(
                order = ?placement.order,
                fast = placement.fast,
                working = placement.working,
                fast_cores = fastest(&cpus),
                waited = ?placement.waited,
                background = ?placement.background,
                processors = cpus.len(),
                "processors placed: best first, the fastest class, one per physical core and its shared cache; ours on the tail, waited work on fast cores"
            );
            Some(placement)
        })
        .as_ref()
}

/// How many processors of this host the title's frame threads can run on
/// ([`Placement::frame_processors`]). `None` without topology.
#[cfg(windows)]
pub fn frame_processors() -> Option<usize> {
    host_placement().map(Placement::frame_processors)
}

/// [`uniform`] of this host, read once; false without topology.
#[cfg(windows)]
pub fn host_uniform() -> bool {
    static UNIFORM: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *UNIFORM.get_or_init(|| host_cpus().is_some_and(|cpus| uniform(&cpus)))
}

/// Gives the calling thread its ideal processor by what it does. Every placed
/// thread takes the next processor of its list in turn, so they spread evenly
/// over it. Answers the processor chosen, `None` when the host has no topology
/// or the OS refused the hint (the thread then keeps the ideal processor the
/// OS gave it).
#[cfg(windows)]
pub fn place_current(work: Work) -> Option<u8> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
    let Placement { waited, background, .. } = host_placement()?;
    // One list for both kinds has one turn for both.
    let (list, turn) = if work == Work::Waited || waited == background { (waited, 0) } else { (background, 1) };
    if list.is_empty() {
        return None;
    }
    let logical = list[NEXT[turn].fetch_add(1, Ordering::Relaxed) % list.len()];
    hint(logical)
}

#[cfg(windows)]
fn hint(logical: u8) -> Option<u8> {
    use windows_sys::Win32::System::Kernel::PROCESSOR_NUMBER;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadIdealProcessorEx};
    let ideal = PROCESSOR_NUMBER { Group: 0, Number: logical, Reserved: 0 };
    // SAFETY: the calling thread's pseudo handle and a filled processor
    // number; a refusal leaves the OS's own ideal processor (a hint only).
    let ok = unsafe { SetThreadIdealProcessorEx(GetCurrentThread(), &ideal, std::ptr::null_mut()) };
    if ok == 0 {
        tracing::warn!(
            logical,
            error = %std::io::Error::last_os_error(),
            "SetThreadIdealProcessorEx failed: the thread keeps the OS's ideal processor"
        );
        return None;
    }
    Some(logical)
}

#[cfg(windows)]
fn host_cpus() -> Option<Vec<Cpu>> {
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut bytes = 0u32;
    // The size query fails by design (insufficient buffer) and fills `bytes`.
    unsafe {
        GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut bytes, GetCurrentProcess(), 0)
    };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    let ok = unsafe {
        GetSystemCpuSetInformation(
            buffer.as_mut_ptr().cast(),
            bytes,
            &mut bytes,
            GetCurrentProcess(),
            0,
        )
    };
    if ok == 0 {
        tracing::warn!(
            error = %std::io::Error::last_os_error(),
            "GetSystemCpuSetInformation failed: title masks pass through unchanged and our threads are not placed"
        );
        return None;
    }
    let mut cpus = Vec::new();
    let mut at = 0usize;
    while at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= bytes as usize {
        let info = unsafe {
            &*(buffer
                .as_ptr()
                .cast::<u8>()
                .add(at)
                .cast::<SYSTEM_CPU_SET_INFORMATION>())
        };
        if info.Size == 0 {
            break;
        }
        let set = unsafe { &info.Anonymous.CpuSet };
        // The title's masks are single-group (64 processors at most), so only
        // group 0 can be named by them.
        if set.Group == 0 {
            cpus.push(Cpu {
                logical: set.LogicalProcessorIndex,
                core: set.CoreIndex,
                cache: set.LastLevelCacheIndex,
                class: set.EfficiencyClass,
            });
        }
        at += info.Size as usize;
    }
    Some(cpus)
}

#[cfg(test)]
#[path = "cpus_tests.rs"]
mod tests;
