//! What is on screen at a stall: a 64x36 RGBA8 sample of the presented image,
//! its statistics and class (`black`, `flat`, `content`, `animating`), and a
//! PNG of it. Platform-free: the backend takes the sample (the present lane
//! records it on request, never every frame) and registers the two calls
//! with [`set_source`]; the stall watchdog ([`crate::watchdog`]) asks for one
//! every [`EVERY_SECONDS`] while the boot has no menu yet and once at a stall.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Sample width and height in pixels.
pub const WIDTH: usize = 64;
pub const HEIGHT: usize = 36;
/// Bytes of one sample (tight RGBA8 rows).
pub const BYTES: usize = WIDTH * HEIGHT * 4;
/// Seconds between two samples while the boot has no menu yet.
pub const EVERY_SECONDS: u64 = 5;

/// Asks the next present to take a sample (one atomic store).
pub type Request = fn();
/// The finished sample, if one completed since the last call (no wait).
pub type Take = fn() -> Option<Box<[u8; BYTES]>>;

static SOURCE: OnceLock<(Request, Take)> = OnceLock::new();
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Registers the backend's sample calls. The first registration wins.
pub fn set_source(request: Request, take: Take) {
    let _ = SOURCE.set((request, take));
}

/// Registers the run's log directory, where the stall PNG goes.
pub fn set_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

pub(crate) fn request() {
    if let Some((request, _)) = SOURCE.get() {
        request();
    }
}

pub(crate) fn take() -> Option<Box<[u8; BYTES]>> {
    SOURCE.get().and_then(|(_, take)| take())
}

pub(crate) fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

/// What a sample shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Under 1% of the pixels brighter than luma 8/255.
    Black,
    /// At most two colours (4 bits per channel).
    Flat,
    /// An image that did not change since the previous sample.
    Content,
    /// Over 1% mean change from the previous sample.
    Animating,
}

impl Class {
    pub const fn name(self) -> &'static str {
        match self {
            Class::Black => "black",
            Class::Flat => "flat",
            Class::Content => "content",
            Class::Animating => "animating",
        }
    }
}

/// A sample's statistics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    /// Mean luma, 0..=255.
    pub luma: u8,
    /// Pixels brighter than luma 8, per mille.
    pub lit: u16,
    /// Distinct colours at 4 bits per channel.
    pub colours: u16,
    /// Mean absolute channel change from the previous sample, per mille of
    /// full scale (0 without one).
    pub change: u16,
    pub class: Class,
}

fn luma(p: &[u8]) -> u32 {
    (54 * u32::from(p[0]) + 183 * u32::from(p[1]) + 19 * u32::from(p[2])) >> 8
}

/// The statistics of `now`, compared with `before` when there is one.
pub fn stats(now: &[u8; BYTES], before: Option<&[u8; BYTES]>) -> Stats {
    let pixels = (WIDTH * HEIGHT) as u64;
    let (mut sum, mut lit) = (0u64, 0u64);
    let mut seen = [0u64; 64];
    for p in now.chunks_exact(4) {
        let l = luma(p);
        sum += u64::from(l);
        lit += u64::from(l > 8);
        let key = (usize::from(p[0] >> 4) << 8) | (usize::from(p[1] >> 4) << 4) | usize::from(p[2] >> 4);
        seen[key / 64] |= 1 << (key % 64);
    }
    let colours = seen.iter().map(|w| w.count_ones()).sum::<u32>() as u16;
    let change = before.map_or(0, |b| {
        let diff: u64 = now
            .chunks_exact(4)
            .zip(b.chunks_exact(4))
            .map(|(x, y)| (0..3).map(|c| u64::from(x[c].abs_diff(y[c]))).sum::<u64>())
            .sum();
        (diff * 1000 / (pixels * 3 * 255)) as u16
    });
    let lit = (lit * 1000 / pixels) as u16;
    let class = if lit < 10 {
        Class::Black
    } else if change > 10 {
        Class::Animating
    } else if colours <= 2 {
        Class::Flat
    } else {
        Class::Content
    };
    Stats { luma: (sum / pixels) as u8, lit, colours, change, class }
}

impl std::fmt::Display for Stats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "screen={} luma={} lit={}.{}% colours={} change={}.{}%",
            self.class.name(),
            self.luma,
            self.lit / 10,
            self.lit % 10,
            self.colours,
            self.change / 10,
            self.change % 10
        )
    }
}

fn crc32(chunks: &[&[u8]]) -> u32 {
    let mut crc = !0u32;
    for b in chunks.iter().flat_map(|c| c.iter()) {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
}

/// A PNG of an RGBA8 image with tight rows: stored (uncompressed) deflate
/// blocks, no dependency.
pub fn png(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let row = width as usize * 4;
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for line in rgba.chunks_exact(row).take(height as usize) {
        raw.push(0); // filter: none
        raw.extend_from_slice(line);
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(0xFFFF).collect();
    for (i, block) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        let n = block.len() as u16;
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
        z.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for x in &raw {
        a = (a + u32::from(*x)) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The watchdog's view of the screen: the last sample and when it came.
#[derive(Default)]
pub struct Watcher {
    last: Option<(Box<[u8; BYTES]>, Stats, u64)>,
    requested_ms: Option<u64>,
}

impl Watcher {
    /// One watchdog wake at `now_ms`: picks up a finished sample (one
    /// `[present]` line when the class changes) and, while `booted` is false,
    /// asks for the next one every [`EVERY_SECONDS`].
    pub fn tick(&mut self, now_ms: u64, booted: bool) {
        if let Some(sample) = take() {
            self.keep(sample, now_ms);
        }
        let due = self.requested_ms.is_none_or(|at| now_ms.saturating_sub(at) >= EVERY_SECONDS * 1000);
        if !booted && due {
            self.requested_ms = Some(now_ms);
            request();
        }
    }

    fn keep(&mut self, sample: Box<[u8; BYTES]>, now_ms: u64) {
        let before = self.last.as_ref().map(|(px, s, _)| (&**px, s.class));
        let s = stats(&sample, before.map(|(px, _)| px));
        if before.map(|(_, class)| class) != Some(s.class) {
            crate::elog!(present, info, "{s}");
        }
        self.last = Some((sample, s, now_ms));
    }

    /// At a stall: asks for a fresh sample and waits for it up to `wait_ms`
    /// when frames are still presented, then writes the PNG of the newest one
    /// beside the log. Answers its stats and age.
    #[cold]
    pub fn at_stall(&mut self, now_ms: u64, presenting: bool, wait_ms: u64) -> Option<(Stats, u64)> {
        if presenting {
            request();
            let start = std::time::Instant::now();
            while start.elapsed().as_millis() < u128::from(wait_ms) {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if let Some(sample) = take() {
                    self.keep(sample, crate::progress::now_ms());
                    break;
                }
            }
        }
        let (px, s, at) = self.last.as_ref()?;
        if let Some(dir) = dir() {
            let path = dir.join("stall-screen.png");
            match std::fs::write(&path, png(&px[..], WIDTH as u32, HEIGHT as u32)) {
                Ok(()) => crate::elog!(hang, error, path = %path.display(), "stall screen written"),
                Err(error) => crate::elog!(hang, error, %error, "stall screen not written"),
            }
        }
        Some((*s, now_ms.saturating_sub(*at)))
    }
}

#[cfg(test)]
#[path = "screen_tests.rs"]
mod tests;
