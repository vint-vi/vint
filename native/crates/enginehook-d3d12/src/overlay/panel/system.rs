// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! What the panel asks the system, once a second and only on its worker:
//! processor times, the GPU's load, and memory.

use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, GetSystemTimes, GetThreadId, GetThreadTimes,
    THREAD_QUERY_LIMITED_INFORMATION,
};

use super::figures::{Held, Load, Memory};
use crate::measure::gpu_load::{GpuLoad, busiest_engine};
use crate::residency::Budget;
use crate::resource::alloc::HeapCategory;
use crate::machine::card::card_clocks;
use crate::machine::idle_looks;
use crate::machine::memory::{held, memory_watch};

#[link(name = "ntdll")]
unsafe extern "system" {
    /// The thread of `process` after `thread` (null: the first), opened.
    fn NtGetNextThread(process: HANDLE, thread: HANDLE, access: u32, attributes: u32, flags: u32, next: *mut HANDLE) -> i32;
}

fn ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

/// Running processor times, in 100 ns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Times {
    /// This process, over all its threads.
    pub program: u64,
    /// The whole PC: without and with its idle time.
    pub busy: u64,
    pub all: u64,
}

fn times() -> Option<Times> {
    let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    let [mut idle, mut all_kernel, mut all_user] = [FILETIME::default(); 3];
    // SAFETY: the pseudo handle of this process and live out values.
    unsafe {
        GetProcessTimes(GetCurrentProcess(), &mut made, &mut ended, &mut kernel, &mut user).ok()?;
        GetSystemTimes(Some(&mut idle), Some(&mut all_kernel), Some(&mut all_user)).ok()?;
    }
    // The system's kernel time holds its idle time.
    let all = ticks(all_kernel) + ticks(all_user);
    Some(Times { program: ticks(kernel) + ticks(user), busy: all.saturating_sub(ticks(idle)), all })
}

/// This program's and the whole PC's share of all processors, in percent.
pub fn shares(before: Times, now: Times) -> Option<(f32, f32)> {
    let all = now.all.saturating_sub(before.all);
    let percent = |part: u64| (part as f64 * 100.0 / all as f64).min(100.0) as f32;
    (all > 0).then(|| (percent(now.program.saturating_sub(before.program)), percent(now.busy.saturating_sub(before.busy))))
}

/// The processor time and id of every thread of this process, without the time
/// it only looked for work ([`idle_looks`]), and the name of the one that ran
/// the most since `before` with its time.
fn busiest(before: &[(u32, u64)], now: &mut Vec<(u32, u64)>) -> Option<(u64, String)> {
    now.clear();
    let mut most: Option<(u64, HANDLE)> = None;
    let mut at = HANDLE::default();
    loop {
        let mut next = HANDLE::default();
        // SAFETY: the pseudo handle of this process, null or a live thread
        // handle, and a live out value.
        let status = unsafe {
            NtGetNextThread(GetCurrentProcess(), at, THREAD_QUERY_LIMITED_INFORMATION.0, 0, 0, &mut next)
        };
        if !at.is_invalid() && most.is_none_or(|(_, kept)| kept != at) {
            // SAFETY: a handle this loop opened and nothing keeps.
            let _ = unsafe { CloseHandle(at) };
        }
        if status < 0 {
            break;
        }
        at = next;
        let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: a live thread handle with query access; live out values.
        let read = unsafe { GetThreadTimes(at, &mut made, &mut ended, &mut kernel, &mut user) };
        if read.is_err() {
            continue;
        }
        // SAFETY: as above.
        let id = unsafe { GetThreadId(at) };
        let total = (ticks(kernel) + ticks(user)).saturating_sub(idle_looks::of(id));
        now.push((id, total));
        let Some(&(_, old)) = before.iter().find(|(known, _)| *known == id) else { continue };
        let ran = total.saturating_sub(old);
        if most.is_none_or(|(best, _)| ran > best)
            && let Some((_, kept)) = most.replace((ran, at))
        {
            // SAFETY: the handle kept until now, not the one in hand.
            let _ = unsafe { CloseHandle(kept) };
        }
    }
    let (ran, thread) = most?;
    let name = crate::thread_name::of(thread);
    // SAFETY: the handle kept above, closed once.
    let _ = unsafe { CloseHandle(thread) };
    Some((ran, name))
}

/// The GPU's load in percent: the busiest engine, as Task Manager's one figure.
/// Where Windows does not count this program's GPU time, the driver's own count
/// for the whole `card`, which the game all but fills. Its 0 is no figure then:
/// the reading is only refused while frames are presented.
fn gpu_share(counted: Option<[f64; 3]>, card: Option<f64>) -> Option<f32> {
    counted.map(busiest_engine).or_else(|| card.filter(|busy| *busy > 0.0)).map(|busy| busy as f32)
}

/// The reader's memory between two seconds.
pub struct System {
    budget: Option<Budget>,
    gpu: Option<GpuLoad>,
    at: Instant,
    times: Option<Times>,
    threads: Vec<(u32, u64)>,
    spare: Vec<(u32, u64)>,
}

impl System {
    /// Opens the readers. One the system refuses is said once; its figures
    /// stay blank.
    pub fn open(device: &ID3D12Device) -> System {
        let gpu = GpuLoad::open(Some(device)).inspect_err(|why| tracing::warn!(why, "performance panel: GPU load not read")).ok();
        let budget = Budget::for_device(device)
            .inspect_err(|why| tracing::warn!(%why, "performance panel: video memory not read"))
            .ok();
        System { budget, gpu, at: Instant::now(), times: None, threads: Vec::new(), spare: Vec::new() }
    }

    /// The names of the PC's parts, for a game in `folder`.
    pub fn parts(&self, folder: &[u16]) -> super::parts::Parts {
        super::parts::read(self.budget.as_ref().and_then(Budget::card_name), folder)
    }

    /// The shares since the last call; blank at the first one after
    /// [`System::forget`].
    pub fn load(&mut self) -> Load {
        idle_looks::set_read(true);
        let mut out = Load::default();
        let gpu = self.gpu.as_mut().and_then(GpuLoad::read);
        let now = times();
        let wall = self.at.elapsed().as_nanos() as f64 / 100.0;
        self.at = Instant::now();
        let busiest = busiest(&self.threads, &mut self.spare);
        std::mem::swap(&mut self.threads, &mut self.spare);
        let before = std::mem::replace(&mut self.times, now);
        let Some((program, pc)) = before.zip(now).and_then(|(before, now)| shares(before, now)) else { return out };
        (out.program, out.pc) = (Some(program), Some(pc));
        out.gpu = gpu_share(gpu, card_clocks::busy());
        if let Some((ran, name)) = busiest {
            (out.thread, out.thread_name) = (Some((ran as f64 * 100.0 / wall).min(100.0) as f32), name);
        }
        out
    }

    /// Shown again after a pause: no share over the time between.
    pub fn forget(&mut self) {
        idle_looks::set_read(false);
        self.times = None;
        self.threads.clear();
    }

    pub fn memory(&self) -> Memory {
        let system = memory_watch::system();
        let video = self.budget.as_ref().and_then(|budget| budget.read().ok()).unwrap_or_default();
        let held = Held {
            textures: held::bytes(HeapCategory::Textures),
            buffers: held::bytes(HeapCategory::Buffers),
            ray_tracing: held::bytes(HeapCategory::Accel) + held::bytes(HeapCategory::Build),
            targets: held::bytes(HeapCategory::Written) + held::bytes(HeapCategory::RtDs) + held::bytes(HeapCategory::Msaa),
        };
        Memory {
            vram: video.local.usage,
            vram_budget: video.local.budget,
            vram_card: self.budget.as_ref().and_then(Budget::card_bytes).unwrap_or_default(),
            held,
            shared: video.shared.usage,
            ram: system.working_set,
            ram_free: system.ram_free,
            ram_total: system.ram,
            commit: system.private,
            commit_left: system.commit_left,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::gpu_share;

    #[test]
    fn the_drivers_load_stands_in_only_where_windows_counts_none() {
        assert_eq!(gpu_share(Some([72.0, 5.0, 1.0]), Some(90.0)), Some(72.0));
        assert_eq!(gpu_share(Some([0.0; 3]), Some(90.0)), Some(0.0), "an idle program is counted");
        assert_eq!(gpu_share(None, Some(90.0)), Some(90.0));
        assert_eq!(gpu_share(None, Some(0.0)), None);
        assert_eq!(gpu_share(None, None), None);
    }
}
