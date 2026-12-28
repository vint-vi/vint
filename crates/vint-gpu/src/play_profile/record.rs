//! Versioned JSON Lines. Only the writer thread formats rows. Frame values
//! have a named schema in the header so long sessions stay small.
use super::{CONTROL, Event, Frame, Stream, begin, flags, notice, stop, sync_channel};
use crate::host::play;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) const LIMIT: u64 = 256 << 20;
const FLUSH: Duration = Duration::from_millis(250);
const CHECK: Duration = Duration::from_millis(100);
const STALL: Duration = Duration::from_millis(500);
const BATCH: usize = 64 << 10;

fn name() -> String {
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: fills the caller's structure.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    format!(
        "play-{:04}{:02}{:02}-{:02}{:02}{:02}-{}",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        std::process::id()
    )
}

pub(super) fn create(dir: &Path, stem: &str) -> io::Result<(File, PathBuf)> {
    let check =
        |path: &Path| vint_core::policy::ensure_outside_repo(path).map_err(io::Error::other);
    check(dir)?;
    std::fs::create_dir_all(dir)?;
    let dir = dir.canonicalize()?;
    check(&dir)?;
    for n in 0..1000 {
        let file = if n == 0 {
            format!("{stem}.jsonl")
        } else {
            format!("{stem}-{n}.jsonl")
        };
        let path = dir.join(file);
        match File::create_new(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "profile filename unavailable",
    ))
}

/// Dynamic strings accepted by the JSON writer are numeric versions only.
/// Every other text field is a static label, a fixed enum or a hex digest.
pub(super) fn version(s: &str) -> &str {
    let s = s.trim();
    if s.len() <= 32 && s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        s
    } else {
        ""
    }
}

fn header(file: &mut File) -> io::Result<()> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let release = std::env::var("VINT_RELEASE").unwrap_or_default();
    let release = version(&release);
    let pci = play::ADAPTER.load(Relaxed);
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    let fields = Frame::FIELDS;
    let pools = crate::hostmem::POOLS.map(|p| format!("{p:?}"));
    let runtime_v7 = crate::runtime_v7::switches();
    let runtime_v9 = crate::runtime_v9::switches();
    let rewrites = vint_shader::runtime_v9_counts();
    let runtime_v8 = crate::runtime_v8::switches();
    let runtime_v6 = crate::runtime_v6::switches();
    let runtime_v5 = crate::runtime_v5::switches();
    let mode = crate::runtime_v5::mode();
    let runtime_v4 = crate::runtime_v4::switches();
    let runtime_v3 = crate::runtime_v3::switches();
    let runtime_v2 = crate::runtime_v2::switches();
    let runtime_v1 = crate::runtime_v1::enabled();
    let fast = crate::host::late();
    let model = crate::console::current();
    let overlay = crate::overlay::perf::state();
    let bench = cfg!(feature = "bench");
    let diagnostics = cfg!(feature = "diagnostics");
    let tracy = vint_tracy::ON;
    let [known, made, loaded, _, _] = crate::pipeline::host_counts();
    let (vendor, device) = (pci >> 32, pci as u32);
    writeln!(
        file,
        "{{\"type\":\"profile\",\"version\":1,\"release\":\"{release}\",\"unix_ms\":{time},\
        \"vendor\":{vendor},\"device\":{device},\"threads\":{threads},\"console\":\"{model:?}\",\
        \"runtime_v7\":{runtime_v7:?},\"runtime_v9\":{runtime_v9:?},\"v9_rewrites\":{rewrites:?},\"runtime_v8\":{runtime_v8:?},\"runtime_v6\":{runtime_v6:?},\"runtime_v5\":{runtime_v5:?},\"v5_mode\":\"{mode}\",\"runtime_v4\":{runtime_v4:?},\"runtime_v3\":{runtime_v3:?},\"runtime_v2\":{runtime_v2:?},\"runtime_v1\":{runtime_v1},\"send_ahead\":{fast},\"hud\":{overlay},\"bench\":{bench},\"diagnostics\":{diagnostics},\"tracy\":{tracy},\
        \"known\":{known},\"made\":{made},\"loaded\":{loaded},\"vram_pool_names\":{pools:?},\"fields\":{fields:?}}}"
    )?;
    file.flush()
}

pub(super) struct Log<W> {
    pub(super) out: W,
    start: Instant,
    last_frame: Instant,
    last_swap: Instant,
    last_stall: Option<Instant>,
    frames: u64,
    swaps: u64,
    marks: u64,
    foliage: super::foliage::History,
}

impl<W: Write> Log<W> {
    pub(super) fn new(out: W, start: Instant) -> Self {
        Self {
            out,
            start,
            last_frame: start,
            last_swap: start,
            last_stall: None,
            frames: 0,
            swaps: 0,
            marks: 0,
            foliage: Default::default(),
        }
    }

    fn us(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.start).as_micros() as u64
    }

    pub(super) fn event(&mut self, event: Event) -> io::Result<()> {
        match event {
            Event::Group(at,number,queue,g) => {
                let t = self.us(at);
                let times = g.times.map(|s| if s == 0 { 0 } else { t.saturating_sub(g.times[7].saturating_sub(s)) });
                writeln!(self.out, "{{\"type\":\"group\",\"t_us\":{t},\"id\":{number},\"queue\":{queue},\"token\":{},\"lists\":{},\"stages_us\":{times:?}}}",g.token,g.lists)
            }
            Event::GpuGap(at,token,idle,busy,ready,waiting) => {
                let t = self.us(at);
                writeln!(self.out, "{{\"type\":\"gpu_gap\",\"t_us\":{t},\"token\":{token},\"idle_us\":{idle},\"busy_us\":{busy},\"ready\":{ready},\"waiting\":{waiting}}}")
            }
            Event::Foliage(row) => self.foliage.push(row, self.start, &mut self.out),
            Event::Rejected(at, token, kind, key, state, why) => {
                let t = self.us(at);
                writeln!(self.out, "{{\"type\":\"rejected\",\"t_us\":{t},\"token\":{token},\"kind\":{kind},\"key\":\"{key:032x}\",\"state\":{state},\"reason\":\"{why}\"}}")
            }
            Event::Frame(at, frame) => {
                self.frames += 1;
                self.last_frame = at;
                self.last_stall = None;
                let t = self.us(at);
                let values = frame.values();
                writeln!(
                    self.out,
                    "{{\"type\":\"frame\",\"t_us\":{t},\"v\":{values:?}}}"
                )
            }
            Event::Swap {
                at,
                seq,
                cost_us,
                generated,
                proxy_generated,
                result,
                flags,
            } => {
                self.swaps += 1;
                self.last_swap = at;
                let t = self.us(at);
                writeln!(
                    self.out,
                    "{{\"type\":\"swap\",\"t_us\":{t},\"seq\":{seq},\"call_us\":{cost_us},\
                    \"generated\":{generated},\"proxy_generated\":{proxy_generated},\"result\":{result},\"flags\":{flags}}}"
                )
            }
            Event::Mark(at, n) => {
                self.marks += 1;
                self.foliage.mark(at, self.start, &mut self.out)?;
                let t = self.us(at);
                writeln!(self.out, "{{\"type\":\"mark\",\"t_us\":{t},\"id\":{n}}}")
            }
            Event::Pipeline {
                at,
                cost_us,
                kind,
                key,
            } => {
                let t = self.us(at);
                writeln!(
                    self.out,
                    "{{\"type\":\"pipeline\",\"t_us\":{t},\"wait_us\":{cost_us},\
                    \"kind\":\"{kind}\",\"key\":\"{key:032x}\"}}"
                )
            }
            Event::Menu(at, open) => {
                let t = self.us(at);
                writeln!(
                    self.out,
                    "{{\"type\":\"menu\",\"t_us\":{t},\"open\":{open}}}"
                )
            }
            Event::Device(at) => {
                let t = self.us(at);
                writeln!(self.out, "{{\"type\":\"gpu_watchdog\",\"t_us\":{t}}}")
            }
        }
    }

    /// Called even when neither the title nor the swap chain is advancing.
    /// Read atomic counters and stall slots, never a D3D device or queue lock.
    pub(super) fn tick(&mut self, now: Instant, lost: u64) -> io::Result<bool> {
        let gap = now.saturating_duration_since(self.last_frame);
        if gap < STALL
            || self
                .last_stall
                .is_some_and(|t| now.saturating_duration_since(t) < STALL)
        {
            return Ok(false);
        }
        self.last_stall = Some(now);
        let t = self.us(now);
        let gap = gap.as_micros();
        let swap_gap = now.saturating_duration_since(self.last_swap).as_micros();
        let (started, finished) = crate::host::submissions();
        let token = crate::frame::current();
        let present = crate::queue::presented();
        let flags = flags();
        let [_, made, loaded, making, pending] = crate::pipeline::host_counts();
        let jobs = super::timing::active_jobs();
        let io_done = super::counts()[3];
        write!(
            self.out,
            "{{\"type\":\"stall\",\"t_us\":{t},\"gap_us\":{gap},\"swap_gap_us\":{swap_gap},\
            \"token\":{token},\"present\":{present},\"submitted\":{started},\"finished\":{finished},\
            \"made\":{made},\"loaded\":{loaded},\"making\":{making},\"pending\":{pending},\
            \"io_active\":{jobs},\"io_done\":{io_done},\"flags\":{flags},\"lost\":{lost},\"waits\":["
        )?;
        for (i, (what, age)) in crate::stall::profile().into_iter().enumerate() {
            let comma = if i == 0 { "" } else { "," };
            write!(self.out, "{comma}[\"{what:?}\",{age}]")?;
        }
        writeln!(self.out, "]}}")?;
        Ok(true)
    }

    fn sample(&mut self, now: Instant, lost: u64) -> io::Result<()> {
        let t = self.us(now);
        let [budget, used, shared] = play::MEMORY.each_ref().map(|v| v.load(Relaxed));
        let memory_token = play::MEMORY_FRAME.load(Relaxed);
        let token = crate::frame::current();
        let free = crate::perflog::pc_free();
        let commit = crate::perflog::commit_bytes();
        let resident = crate::host::private_resident();
        let cpu = crate::overlay::threads::figures(super::active);
        let pct = |v: Option<f32>| {
            v.filter(|p| p.is_finite())
                .map_or_else(|| "null".into(), |v| format!("{v:.2}"))
        };
        let process = pct(cpu.as_ref().map(|c| c.process));
        let hottest = pct(cpu.as_ref().and_then(|c| c.top.first()).map(|b| b.percent));
        let submitter = pct(cpu
            .as_ref()
            .and_then(|c| c.submitter.as_ref())
            .map(|b| b.percent));
        let sizes = crate::dlss::sizes();
        let up = match crate::dlss::upscaler() {
            crate::dlss::FSR => "FSR",
            crate::dlss::DLSS => "DLSS",
            crate::dlss::XESS => "XeSS",
            _ => "title",
        };
        let running = crate::fsr::running_version().unwrap_or_default();
        let fsr = version(&running);
        let fg = match crate::dlssfg::running() {
            Some(crate::dlssfg::Generator::Fsr) => "FSR",
            Some(crate::dlssfg::Generator::Dlss) => "DLSS",
            _ if crate::xefg::presents() => "XeSS",
            _ => "off",
        };
        let multiplier =
            crate::xefg::status().map_or_else(|| 1 + crate::dlssfg::generated_each(), |(_, n)| n);
        use crate::picture::{Effect::*, active};
        let [dof, vignette, taa, haze] = [DepthOfField, Vignette, TemporalAa, HeatHaze].map(active);
        let rr = crate::ray_regeneration::enabled();
        let hud = crate::overlay::perf::state();
        let flags = flags();
        let account = crate::hostmem::now();
        let pools = account.pools.map(|p| p[crate::hostmem::Place::Card as usize]);
        let heap_free = account.free[crate::hostmem::Place::Card as usize];
        let stream_free = account.streamed_free;
        let evicted = crate::mips::EVICTED_BYTES.load(Relaxed);
        let groups = crate::mips::COLD_GROUPS.load(Relaxed);
        let pack = crate::texheap::packing();
        let hot = crate::runtime_v4::snapshot();
        writeln!(
            self.out,
            "{{\"type\":\"sample\",\"t_us\":{t},\"token\":{token},\"flags\":{flags},\
            \"hud\":{hud},\"process_pct\":{process},\"top_pct\":{hottest},\"submit_pct\":{submitter},\
            \"free\":{free},\"commit\":{commit},\"resident\":{resident},\"vram_token\":{memory_token},\
            \"vram_pack\":{pack},\"vram_pools\":{pools:?},\"heap_free\":{heap_free},\"stream_free\":{stream_free},\
            \"mip_evicted_bytes\":{evicted},\"cold_groups\":{groups},\"vram_budget\":{budget},\"vram_used\":{used},\"shared\":{shared},\"sizes\":{sizes:?},\
            \"upscaler\":\"{up}\",\"fsr\":\"{fsr}\",\"fg\":\"{fg}\",\"multiplier\":{multiplier},\
            \"dof\":{dof},\"vignette\":{vignette},\"taa\":{taa},\"haze\":{haze},\"rr_requested\":{rr}{hot},\"lost\":{lost}}}"
        )
    }

    fn end(&mut self, reason: &str, lost: u64) -> io::Result<()> {
        let t = self.us(Instant::now());
        let (frames, swaps, marks) = (self.frames, self.swaps, self.marks);
        writeln!(
            self.out,
            "{{\"type\":\"end\",\"t_us\":{t},\"reason\":\"{reason}\",\"frames\":{frames},\
            \"swaps\":{swaps},\"marks\":{marks},\"lost\":{lost}}}"
        )
    }
}

pub(super) fn run(id: u64, folder: &Path, limit: u64) -> io::Result<()> {
    let (mut file, path) = create(folder, &name())?;
    header(&mut file)?;
    let mut bytes = file.metadata()?.len();
    // Leave headroom while the writer serializes a marker’s pre-roll.
    let (tx, rx) = sync_channel(4096);
    let stream = Stream::new(id, tx);
    let lost = stream.lost.clone();
    let start = Instant::now();
    let mut log = Log::new(Vec::with_capacity(BATCH + 1024), start);
    let filename = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    #[cfg(vint_pgo_train)]
    let mut training = false;
    if begin(id, filename, start, stream) {
        #[cfg(vint_pgo_train)]
        {
            training = crate::pgo::start_capture();
        }
        tracing::info!(path = %path.display(), "VINT profile started");
        notice(vint_core::i18n::text("profile.started").to_owned());
        log.sample(start, 0)?;
        file.write_all(&log.out)?;
        log.out.clear();
    }
    let mut check = start;
    let mut flush = start;
    let mut sample = start;
    loop {
        let mut force = false;
        match rx.recv_timeout(CHECK) {
            Ok(event) => {
                force = matches!(event, Event::Mark(..) | Event::Device(_));
                log.event(event)?;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let now = Instant::now();
        if now.duration_since(check) >= CHECK {
            check = now;
            force |= log.tick(now, lost.load(Relaxed))?;
            if now.duration_since(sample) >= Duration::from_secs(1) {
                sample = now;
                log.sample(now, lost.load(Relaxed))?;
            }
        }
        if force || log.out.len() >= BATCH || now.duration_since(flush) >= FLUSH {
            file.write_all(&log.out)?;
            file.flush()?;
            bytes += log.out.len() as u64;
            log.out.clear();
            flush = now;
            if bytes >= limit {
                let mut c = CONTROL.write().unwrap_or_else(|e| e.into_inner());
                if c.stream.is_some() {
                    stop(&mut c, "limit");
                }
                // Drain the bounded tail before writing the footer.
            }
        }
    }
    let reason = CONTROL.read().unwrap_or_else(|e| e.into_inner()).reason;
    #[cfg(vint_pgo_train)]
    if training && reason == "stop" && log.frames > 0 {
        crate::pgo::finish_capture(log.frames)?;
    }
    log.end(reason, lost.load(Relaxed))?;
    file.write_all(&log.out)?;
    file.flush()?;
    tracing::info!(path = %path.display(), reason, frames = log.frames, lost = lost.load(Relaxed), "VINT profile saved");
    Ok(())
}
