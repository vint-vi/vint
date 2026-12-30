//! One captured call as data: everything its programs read, what its
//! writable memory held before and after, and the call itself. The capture
//! writes it, the replay reads it; the file is game data and lives outside
//! the repository.
//!
//! `capture.bin` is one little-endian stream; page-sized runs of zeros are
//! left out. `capture.txt` beside it is a summary for people, never read back.

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::Path;

use super::registry::DESC_BYTES;

const MAGIC: &[u8; 8] = b"EHCAP\0\0\x01";
/// The file is not a capture of this version, or is cut short.
pub const CAPTURE_FILE: &str = "replay-capture-file-unreadable";
const PAGE: usize = 4096;

/// A raw D3D12 description, zero padded.
pub type Desc = [u8; DESC_BYTES];

/// One program stage of the pipeline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stage {
    /// `cs`, `vs`, `ps`, `gs` or `ms`.
    pub kind: String,
    /// FNV-1a 64 of the title's container; 0 for a stage the host added.
    pub id: u64,
    /// The title's container (empty for a host stage).
    pub console: Vec<u8>,
    /// The DXIL the pipeline was created with.
    pub dxil: Vec<u8>,
}

/// One root argument of the captured signature.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Constants { param: u32, offset: u32, words: Vec<u32> },
    /// A root view into buffer `buffer`. `class`: 0 SRV, 1 UAV, 2 CBV.
    View { param: u32, class: u32, buffer: u32, offset: u64 },
    /// A descriptor table at view slot `slot`.
    Table { param: u32, slot: u32 },
}

/// What an indirect record starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Work {
    Draw = 0,
    DrawIndexed = 1,
    Dispatch = 2,
    DispatchMesh = 10,
}

impl Work {
    /// The kind of a `D3D12_INDIRECT_ARGUMENT_TYPE` value.
    pub fn of(kind: i32) -> Option<Self> {
        [Self::Draw, Self::DrawIndexed, Self::Dispatch, Self::DispatchMesh].into_iter().find(|w| *w as u32 as i32 == kind)
    }

    /// The 32-bit words one record holds.
    pub fn words(self) -> usize {
        match self {
            Self::Draw => 4,
            Self::DrawIndexed => 5,
            Self::Dispatch | Self::DispatchMesh => 3,
        }
    }
}

/// The call.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    Dispatch([u32; 3]),
    DispatchMesh([u32; 3]),
    /// Vertices, instances, first vertex, first instance.
    Draw([u32; 4]),
    /// Indices, instances, first index, base vertex, first instance.
    DrawIndexed([u32; 5]),
    /// `ExecuteIndirect`: the records as the card read them, `stride` bytes
    /// apart, of which it ran at most `count`.
    Indirect { work: Work, stride: u32, count: u32, records: Vec<u8> },
}

/// Buffer memory: the used part of one or more buffers that share it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Buffer {
    /// `D3D12_HEAP_PROPERTIES`: type, page property, pool.
    pub heap: [i32; 3],
    pub uav: bool,
    /// The bytes before the call; its length is the buffer's.
    pub before: Vec<u8>,
    /// What each written range held after the call.
    pub after: Vec<(u64, Vec<u8>)>,
}

/// One texture with the subresources the call could read or write.
#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    /// `D3D12_RESOURCE_DESC`.
    pub desc: Desc,
    /// The layout of each subresource at the call.
    pub layouts: Vec<i32>,
    /// The castable format, 0 for none.
    pub cast: i32,
    /// Tightly packed rows, by subresource.
    pub before: Vec<(u32, Vec<u8>)>,
    pub after: Vec<(u32, Vec<u8>)>,
}

/// What a view looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Null,
    Buffer(u32),
    Texture(u32),
}

/// One descriptor. Buffer positions in `desc` (first element, or a constant
/// view's address) are relative to the captured buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub slot: u32,
    /// [`super::registry::Kind`].
    pub kind: u32,
    pub target: Target,
    pub desc: Desc,
}

/// One input element of a vertex pipeline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    pub name: String,
    /// Semantic index, format, slot, offset, class, step rate.
    pub fields: [u32; 6],
}

/// The fixed state of a graphics pipeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Fixed {
    /// `D3D12_BLEND_DESC` (longer than a view's description).
    pub blend: Vec<u8>,
    pub rasterizer: Desc,
    pub depth: Desc,
    pub depth_bounds: bool,
    pub sample_mask: u32,
    pub strip_cut: i32,
    pub topology_type: i32,
    pub targets: u32,
    pub target_formats: [i32; 8],
    pub depth_format: i32,
    pub samples: [u32; 2],
    pub flags: i32,
    /// The pixel stage's translation inputs: bit 0 forced Z order, bit 1 the
    /// masked variant.
    pub pixel_form: u32,
    pub elements: Vec<Element>,
}

/// The state a draw runs under.
#[derive(Clone, Debug, PartialEq)]
pub struct Raster {
    pub fixed: Fixed,
    pub topology: i32,
    pub viewports: Vec<[f32; 6]>,
    pub scissors: Vec<[i32; 4]>,
    pub blend_factor: Option<[f32; 4]>,
    pub stencil: Option<u32>,
    pub bounds: Option<[f32; 2]>,
    /// Render target views, then the depth view (`slot` is the bind point).
    pub colors: Vec<View>,
    pub depth: Option<View>,
    /// Buffer, offset, bytes, format.
    pub index: Option<(u32, u64, u32, i32)>,
    /// Slot, buffer, offset, bytes, stride.
    pub vertex: Vec<(u32, u32, u64, u32, u32)>,
}

/// One captured call.
#[derive(Clone, Debug, PartialEq)]
pub struct Capture {
    /// The list's program name: stage ids joined by `+`.
    pub program: String,
    /// `D3D12_COMMAND_LIST_TYPE` of the title's list.
    pub queue: i32,
    pub stages: Vec<Stage>,
    /// The host root signature.
    pub root: Vec<u8>,
    pub args: Vec<Arg>,
    pub call: Call,
    pub view_slots: u32,
    pub sampler_slots: u32,
    pub buffers: Vec<Buffer>,
    pub textures: Vec<Texture>,
    pub views: Vec<View>,
    /// Sampler slot and `D3D12_SAMPLER_DESC`.
    pub samplers: Vec<(u32, Desc)>,
    /// The translator's immediate samplers of the captured process.
    pub immediates: Vec<(u32, [u32; 10])>,
    pub raster: Option<Raster>,
}

struct Out<W: Write>(W);

impl<W: Write> Out<W> {
    fn u32(&mut self, v: u32) -> std::io::Result<()> {
        self.0.write_all(&v.to_le_bytes())
    }
    fn i32(&mut self, v: i32) -> std::io::Result<()> {
        self.0.write_all(&v.to_le_bytes())
    }
    fn u64(&mut self, v: u64) -> std::io::Result<()> {
        self.0.write_all(&v.to_le_bytes())
    }
    fn raw(&mut self, v: &[u8]) -> std::io::Result<()> {
        self.0.write_all(v)
    }
    /// Length, one bit per page (set: not all zero), the set pages.
    fn bytes(&mut self, v: &[u8]) -> std::io::Result<()> {
        self.u64(v.len() as u64)?;
        let full: Vec<bool> = v.chunks(PAGE).map(|page| page.iter().any(|b| *b != 0)).collect();
        for bits in full.chunks(32) {
            self.u32(bits.iter().enumerate().fold(0, |word, (bit, on)| word | u32::from(*on) << bit))?;
        }
        v.chunks(PAGE).zip(&full).filter(|(_, on)| **on).try_for_each(|(page, _)| self.0.write_all(page))
    }
    fn list<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T) -> std::io::Result<()>) -> std::io::Result<()> {
        self.u32(items.len() as u32)?;
        items.iter().try_for_each(|item| each(self, item))
    }
    fn view(&mut self, v: &View) -> std::io::Result<()> {
        self.u32(v.slot)?;
        self.u32(v.kind)?;
        let (tag, at) = match v.target {
            Target::Null => (0, 0),
            Target::Buffer(at) => (1, at),
            Target::Texture(at) => (2, at),
        };
        self.u32(tag)?;
        self.u32(at)?;
        self.raw(&v.desc)
    }
}

struct In<R: Read>(R);
type Read1<T> = Result<T, String>;

impl<R: Read> In<R> {
    fn array<const N: usize>(&mut self) -> Read1<[u8; N]> {
        let mut out = [0; N];
        self.0.read_exact(&mut out).map_err(|e| format!("{CAPTURE_FILE}: {e}"))?;
        Ok(out)
    }
    fn u32(&mut self) -> Read1<u32> {
        self.array().map(u32::from_le_bytes)
    }
    fn i32(&mut self) -> Read1<i32> {
        self.array().map(i32::from_le_bytes)
    }
    fn f32(&mut self) -> Read1<f32> {
        self.array().map(f32::from_le_bytes)
    }
    fn u64(&mut self) -> Read1<u64> {
        self.array().map(u64::from_le_bytes)
    }
    fn bytes(&mut self) -> Read1<Vec<u8>> {
        let len = usize::try_from(self.u64()?).ok().filter(|len| *len <= 1 << 34).ok_or(CAPTURE_FILE)?;
        let pages = len.div_ceil(PAGE);
        let bits = (0..pages.div_ceil(32)).map(|_| self.u32()).collect::<Read1<Vec<u32>>>()?;
        let mut out = vec![0; len];
        for (index, page) in out.chunks_mut(PAGE).enumerate() {
            if bits[index / 32] >> (index % 32) & 1 != 0 {
                self.0.read_exact(page).map_err(|e| format!("{CAPTURE_FILE}: {e}"))?;
            }
        }
        Ok(out)
    }
    fn list<T>(&mut self, mut each: impl FnMut(&mut Self) -> Read1<T>) -> Read1<Vec<T>> {
        let count = self.u32()?;
        (0..count).map(|_| each(self)).collect()
    }
    fn text(&mut self) -> Read1<String> {
        String::from_utf8(self.bytes()?).map_err(|_| CAPTURE_FILE.to_owned())
    }
    fn view(&mut self) -> Read1<View> {
        let (slot, kind, tag, at) = (self.u32()?, self.u32()?, self.u32()?, self.u32()?);
        let target = match tag {
            0 => Target::Null,
            1 => Target::Buffer(at),
            2 => Target::Texture(at),
            _ => return Err(CAPTURE_FILE.to_owned()),
        };
        Ok(View { slot, kind, target, desc: self.array()? })
    }
    fn option<T>(&mut self, each: impl FnOnce(&mut Self) -> Read1<T>) -> Read1<Option<T>> {
        if self.u32()? == 0 { Ok(None) } else { each(self).map(Some) }
    }
}

impl Capture {
    /// Writes `capture.bin` and `capture.txt` into `dir`, which is created.
    /// The data is complete under its final name or not there at all.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let part = dir.join("capture.part");
        let mut out = Out(std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&part)?));
        self.write(&mut out)?;
        out.0.flush()?;
        out.0.get_ref().sync_all()?;
        drop(out);
        std::fs::write(dir.join("capture.txt"), self.summary())?;
        std::fs::rename(part, dir.join("capture.bin"))
    }

    /// Reads the capture in `dir`.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(dir.join("capture.bin")).map_err(|e| format!("{CAPTURE_FILE}: {e}"))?;
        Self::read(&mut In(std::io::BufReader::with_capacity(1 << 20, file)))
    }

    fn write<W: Write>(&self, o: &mut Out<W>) -> std::io::Result<()> {
        o.raw(MAGIC)?;
        o.bytes(self.program.as_bytes())?;
        o.i32(self.queue)?;
        o.list(&self.stages, |o, s| {
            o.bytes(s.kind.as_bytes())?;
            o.u64(s.id)?;
            o.bytes(&s.console)?;
            o.bytes(&s.dxil)
        })?;
        o.bytes(&self.root)?;
        o.list(&self.args, |o, arg| match arg {
            Arg::Constants { param, offset, words } => {
                o.u32(0)?;
                o.u32(*param)?;
                o.u32(*offset)?;
                o.list(words, |o, w| o.u32(*w))
            }
            Arg::View { param, class, buffer, offset } => {
                o.u32(1)?;
                o.u32(*param)?;
                o.u32(*class)?;
                o.u32(*buffer)?;
                o.u64(*offset)
            }
            Arg::Table { param, slot } => {
                o.u32(2)?;
                o.u32(*param)?;
                o.u32(*slot)
            }
        })?;
        match &self.call {
            Call::Dispatch(n) => {
                o.u32(0)?;
                n.iter().try_for_each(|v| o.u32(*v))?;
            }
            Call::DispatchMesh(n) => {
                o.u32(1)?;
                n.iter().try_for_each(|v| o.u32(*v))?;
            }
            Call::Draw(n) => {
                o.u32(2)?;
                n.iter().try_for_each(|v| o.u32(*v))?;
            }
            Call::DrawIndexed(n) => {
                o.u32(3)?;
                n.iter().try_for_each(|v| o.u32(*v))?;
            }
            Call::Indirect { work, stride, count, records } => {
                o.u32(4)?;
                o.u32(*work as u32)?;
                o.u32(*stride)?;
                o.u32(*count)?;
                o.bytes(records)?;
            }
        }
        o.u32(self.view_slots)?;
        o.u32(self.sampler_slots)?;
        o.list(&self.buffers, |o, b| {
            b.heap.iter().try_for_each(|v| o.i32(*v))?;
            o.u32(u32::from(b.uav))?;
            o.bytes(&b.before)?;
            o.list(&b.after, |o, (at, data)| {
                o.u64(*at)?;
                o.bytes(data)
            })
        })?;
        o.list(&self.textures, |o, t| {
            o.raw(&t.desc)?;
            o.list(&t.layouts, |o, l| o.i32(*l))?;
            o.i32(t.cast)?;
            for side in [&t.before, &t.after] {
                o.list(side, |o, (at, data)| {
                    o.u32(*at)?;
                    o.bytes(data)
                })?;
            }
            Ok(())
        })?;
        o.list(&self.views, Out::view)?;
        o.list(&self.samplers, |o, (slot, desc)| {
            o.u32(*slot)?;
            o.raw(desc)
        })?;
        o.list(&self.immediates, |o, (slot, words)| {
            o.u32(*slot)?;
            words.iter().try_for_each(|w| o.u32(*w))
        })?;
        o.u32(u32::from(self.raster.is_some()))?;
        self.raster.as_ref().map_or(Ok(()), |r| r.write(o))
    }

    fn read<R: Read>(i: &mut In<R>) -> Read1<Self> {
        if &i.array::<8>()? != MAGIC {
            return Err(CAPTURE_FILE.to_owned());
        }
        let program = i.text()?;
        let queue = i.i32()?;
        let stages = i.list(|i| Ok(Stage { kind: i.text()?, id: i.u64()?, console: i.bytes()?, dxil: i.bytes()? }))?;
        let root = i.bytes()?;
        let args = i.list(|i| {
            Ok(match i.u32()? {
                0 => Arg::Constants { param: i.u32()?, offset: i.u32()?, words: i.list(In::u32)? },
                1 => Arg::View { param: i.u32()?, class: i.u32()?, buffer: i.u32()?, offset: i.u64()? },
                2 => Arg::Table { param: i.u32()?, slot: i.u32()? },
                _ => return Err(CAPTURE_FILE.to_owned()),
            })
        })?;
        let call = match i.u32()? {
            0 => Call::Dispatch([i.u32()?, i.u32()?, i.u32()?]),
            1 => Call::DispatchMesh([i.u32()?, i.u32()?, i.u32()?]),
            2 => Call::Draw([i.u32()?, i.u32()?, i.u32()?, i.u32()?]),
            3 => Call::DrawIndexed([i.u32()?, i.u32()?, i.u32()?, i.u32()?, i.u32()?]),
            4 => Call::Indirect {
                work: Work::of(i.u32()? as i32).ok_or(CAPTURE_FILE)?,
                stride: i.u32()?,
                count: i.u32()?,
                records: i.bytes()?,
            },
            _ => return Err(CAPTURE_FILE.to_owned()),
        };
        let (view_slots, sampler_slots) = (i.u32()?, i.u32()?);
        let buffers = i.list(|i| {
            Ok(Buffer {
                heap: [i.i32()?, i.i32()?, i.i32()?],
                uav: i.u32()? != 0,
                before: i.bytes()?,
                after: i.list(|i| Ok((i.u64()?, i.bytes()?)))?,
            })
        })?;
        let textures = i.list(|i| {
            Ok(Texture {
                desc: i.array()?,
                layouts: i.list(In::i32)?,
                cast: i.i32()?,
                before: i.list(|i| Ok((i.u32()?, i.bytes()?)))?,
                after: i.list(|i| Ok((i.u32()?, i.bytes()?)))?,
            })
        })?;
        let views = i.list(In::view)?;
        let samplers = i.list(|i| Ok((i.u32()?, i.array()?)))?;
        let immediates = i.list(|i| {
            let slot = i.u32()?;
            let mut words = [0; 10];
            for word in &mut words {
                *word = i.u32()?;
            }
            Ok((slot, words))
        })?;
        let raster = i.option(Raster::read)?;
        Ok(Self {
            program, queue, stages, root, args, call, view_slots, sampler_slots, buffers, textures, views, samplers, immediates, raster,
        })
    }

    /// What the capture holds, one fact per line.
    pub fn summary(&self) -> String {
        let mut out = format!("program {}\nqueue-type {}\n", self.program, self.queue);
        for s in &self.stages {
            let _ = writeln!(out, "stage {} {:016x} console {} dxil {}", s.kind, s.id, s.console.len(), s.dxil.len());
        }
        let _ = match &self.call {
            Call::Indirect { work, stride, count, records } => {
                writeln!(out, "call indirect {work:?} stride {stride} count {count} first {:?}", indirect_words(records, *work, *stride).next())
            }
            call => writeln!(out, "call {call:?}"),
        };
        for (at, b) in self.buffers.iter().enumerate() {
            let written: usize = b.after.iter().map(|(_, d)| d.len()).sum();
            let _ = writeln!(out, "buffer {at} heap {:?} bytes {} written {written}", b.heap, b.before.len());
        }
        for (at, t) in self.textures.iter().enumerate() {
            let bytes = |side: &[(u32, Vec<u8>)]| side.iter().map(|(_, d)| d.len()).sum::<usize>();
            let _ = writeln!(
                out,
                "texture {at} subresources {} bytes {} written {} bytes {}",
                t.before.len(),
                bytes(&t.before),
                t.after.len(),
                bytes(&t.after)
            );
            let _ = writeln!(out, "  {}", shape_text(&t.desc));
            for (side, data) in [("before", &t.before), ("after", &t.after)] {
                for (sub, bytes) in data.iter().take(8) {
                    let _ = writeln!(out, "  {side} {sub}: {}", content_text(&t.desc, bytes));
                }
            }
            for (sub, bytes) in t.after.iter().take(8) {
                if let Some((_, old)) = t.before.iter().find(|(at, old)| at == sub && old.len() == bytes.len()) {
                    let changed = old.iter().zip(bytes).filter(|(a, b)| a != b).count();
                    let _ = writeln!(out, "  changed {sub}: {:.2} % of the bytes", changed as f64 * 100.0 / bytes.len().max(1) as f64);
                }
            }
        }
        let _ = writeln!(out, "views {} samplers {}", self.views.len(), self.samplers.len());
        // The desc's first words: format and dimension of a texture view.
        for v in &self.views {
            let _ = writeln!(out, "view slot {} kind {} {:?} words {:?}", v.slot, v.kind, v.target, words(&v.desc, 6));
        }
        for (at, t) in self.textures.iter().enumerate() {
            let _ = writeln!(out, "texture {at} cast {} layouts {:?}", t.cast, t.layouts);
        }
        for a in &self.args {
            let _ = writeln!(out, "root {a:x?}");
        }
        if let Some(r) = &self.raster {
            let f = &r.fixed;
            let _ = writeln!(out, "targets {:?} depth {} blend {:?} mask {:x} topology {} viewports {:?} bounds {:?}", &f.target_formats[..(f.targets as usize).min(8)], f.depth_format, words(&f.blend, 24), f.sample_mask, r.topology, r.viewports, r.bounds);
            let _ = writeln!(out, "depth state {:?} rasterizer {:?} factor {:?}", words(&f.depth, 13), words(&f.rasterizer, 11), r.blend_factor);
            for v in r.colors.iter().chain(&r.depth) {
                let _ = writeln!(out, "target view {:?} words {:?}", v.target, words(&v.desc, 6));
            }
        }
        out
    }
}

/// The first `count` 32-bit words of a record.
fn words(bytes: &[u8], count: usize) -> Vec<u32> {
    bytes.chunks_exact(4).take(count).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect()
}

fn word(desc: &Desc, at: usize) -> u32 {
    u32::from_le_bytes([desc[at], desc[at + 1], desc[at + 2], desc[at + 3]])
}

/// Size, slices and mips, and format of a `D3D12_RESOURCE_DESC`.
fn shape_text(desc: &Desc) -> String {
    let deep = word(desc, 28);
    format!("{}x{}x{} mips {} format {}", word(desc, 16), word(desc, 24), deep & 0xffff, deep >> 16, word(desc, 32))
}

/// A number of `mantissa` bits under 5 bits of exponent, without a sign.
fn small_float(bits: u32, mantissa: u32) -> f64 {
    let (exponent, part) = (bits >> mantissa & 31, f64::from(bits & ((1 << mantissa) - 1)) / f64::from(1u32 << mantissa));
    match exponent {
        0 => part * 2f64.powi(-14),
        31 => f64::NAN,
        e => (1.0 + part) * 2f64.powi(e as i32 - 15),
    }
}

/// What texture data looks like: how much of it is not zero and, for the two
/// formats light is kept in, the mean of each colour and how many are no number.
fn content_text(desc: &Desc, bytes: &[u8]) -> String {
    let set = bytes.iter().filter(|b| **b != 0).count();
    let mut out = format!("{} bytes, {:.2} % not zero", bytes.len(), set as f64 * 100.0 / bytes.len().max(1) as f64);
    let (mut sum, mut texels, mut wrong) = ([0f64; 3], 0u64, 0u64);
    let mut add = |rgb: [f64; 3]| {
        texels += 1;
        if rgb.iter().any(|v| v.is_nan()) {
            wrong += 1;
        } else {
            sum.iter_mut().zip(rgb).for_each(|(sum, v)| *sum += v);
        }
    };
    let half = |b: &[u8]| {
        let bits = u32::from(u16::from_le_bytes([b[0], b[1]]));
        small_float(bits & 0x7fff, 10) * if bits >> 15 != 0 { -1.0 } else { 1.0 }
    };
    match word(desc, 32) {
        // R16G16B16A16, typeless and float.
        9 | 10 => bytes.chunks_exact(8).for_each(|t| add([half(&t[0..2]), half(&t[2..4]), half(&t[4..6])])),
        // R11G11B10 float.
        26 => bytes.chunks_exact(4).for_each(|t| {
            let v = u32::from_le_bytes([t[0], t[1], t[2], t[3]]);
            add([small_float(v & 0x7ff, 6), small_float(v >> 11 & 0x7ff, 6), small_float(v >> 22, 5)]);
        }),
        _ => return out,
    }
    let n = texels.saturating_sub(wrong).max(1) as f64;
    let _ = write!(out, ", mean {:.6} {:.6} {:.6}, not a number {wrong} of {texels}", sum[0] / n, sum[1] / n, sum[2] / n);
    out
}

#[cfg(test)]
#[test]
fn light_is_read_as_the_card_keeps_it() {
    let mut desc = [0u8; DESC_BYTES];
    desc[32] = 26;
    // 1.0 in each: exponent 15.
    let one = (15u32 << 6) | (15 << 6) << 11 | (15 << 5) << 22;
    assert!(content_text(&desc, &one.to_le_bytes()).ends_with("mean 1.000000 1.000000 1.000000, not a number 0 of 1"));
    desc[32] = 10;
    let texel: Vec<u8> = [0x3c00u16, 0xc000, 0x7e00, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
    assert!(content_text(&desc, &texel).ends_with("not a number 1 of 1"));
}

/// The records of an indirect call as words.
pub fn indirect_words(records: &[u8], work: Work, stride: u32) -> impl Iterator<Item = Vec<u32>> {
    records.chunks(stride.max(4) as usize).filter(move |r| r.len() >= work.words() * 4).map(move |r| {
        r.chunks_exact(4).take(work.words()).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect()
    })
}

impl Raster {
    fn write<W: Write>(&self, o: &mut Out<W>) -> std::io::Result<()> {
        let f = &self.fixed;
        o.bytes(&f.blend)?;
        o.raw(&f.rasterizer)?;
        o.raw(&f.depth)?;
        o.u32(u32::from(f.depth_bounds))?;
        o.u32(f.sample_mask)?;
        o.i32(f.strip_cut)?;
        o.i32(f.topology_type)?;
        o.u32(f.targets)?;
        f.target_formats.iter().try_for_each(|v| o.i32(*v))?;
        o.i32(f.depth_format)?;
        f.samples.iter().try_for_each(|v| o.u32(*v))?;
        o.i32(f.flags)?;
        o.u32(f.pixel_form)?;
        o.list(&f.elements, |o, e| {
            o.bytes(e.name.as_bytes())?;
            e.fields.iter().try_for_each(|v| o.u32(*v))
        })?;
        o.i32(self.topology)?;
        o.list(&self.viewports, |o, v| v.iter().try_for_each(|f| o.u32(f.to_bits())))?;
        o.list(&self.scissors, |o, v| v.iter().try_for_each(|n| o.i32(*n)))?;
        o.list(self.blend_factor.as_slice(), |o, v| v.iter().try_for_each(|f| o.u32(f.to_bits())))?;
        o.list(self.stencil.as_slice(), |o, v| o.u32(*v))?;
        o.list(self.bounds.as_slice(), |o, v| v.iter().try_for_each(|f| o.u32(f.to_bits())))?;
        o.list(&self.colors, Out::view)?;
        o.list(self.depth.as_slice(), Out::view)?;
        o.list(self.index.as_slice(), |o, (buffer, at, bytes, format)| {
            o.u32(*buffer)?;
            o.u64(*at)?;
            o.u32(*bytes)?;
            o.i32(*format)
        })?;
        o.list(&self.vertex, |o, (slot, buffer, at, bytes, stride)| {
            o.u32(*slot)?;
            o.u32(*buffer)?;
            o.u64(*at)?;
            o.u32(*bytes)?;
            o.u32(*stride)
        })
    }

    fn read<R: Read>(i: &mut In<R>) -> Read1<Self> {
        let fixed = Fixed {
            blend: i.bytes()?,
            rasterizer: i.array()?,
            depth: i.array()?,
            depth_bounds: i.u32()? != 0,
            sample_mask: i.u32()?,
            strip_cut: i.i32()?,
            topology_type: i.i32()?,
            targets: i.u32()?,
            target_formats: {
                let mut all = [0; 8];
                for v in &mut all {
                    *v = i.i32()?;
                }
                all
            },
            depth_format: i.i32()?,
            samples: [i.u32()?, i.u32()?],
            flags: i.i32()?,
            pixel_form: i.u32()?,
            elements: i.list(|i| {
                let name = i.text()?;
                let mut fields = [0; 6];
                for v in &mut fields {
                    *v = i.u32()?;
                }
                Ok(Element { name, fields })
            })?,
        };
        Ok(Self {
            fixed,
            topology: i.i32()?,
            viewports: i.list(|i| Ok([i.f32()?, i.f32()?, i.f32()?, i.f32()?, i.f32()?, i.f32()?]))?,
            scissors: i.list(|i| Ok([i.i32()?, i.i32()?, i.i32()?, i.i32()?]))?,
            blend_factor: i.option(|i| Ok([i.f32()?, i.f32()?, i.f32()?, i.f32()?]))?,
            stencil: i.option(In::u32)?,
            bounds: i.option(|i| Ok([i.f32()?, i.f32()?]))?,
            colors: i.list(In::view)?,
            depth: i.option(In::view)?,
            index: i.option(|i| Ok((i.u32()?, i.u64()?, i.u32()?, i.i32()?)))?,
            vertex: i.list(|i| Ok((i.u32()?, i.u32()?, i.u64()?, i.u32()?, i.u32()?)))?,
        })
    }
}
