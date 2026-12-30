//! The title's effect database, read from the archive: the interface's vertex
//! programs for the pipeline create ([`interface_vertices`]), the rest for dev
//! tools.
//!
//! A pass is 24 bytes: bytes `0..5` index the effect's program lists 0 to 4
//! (vertex or mesh, pixel, geometry, domain, hull) and byte 5 its compute
//! list, each from 1 (0 = none); a pass with a compute program has no graphics
//! set.

/// The database magic.
pub const MAGIC: &[u8; 4] = b"SGD5";

/// One program record of a list.
#[allow(dead_code, reason = "each user of the reader takes some of the fields")]
pub struct Program<'a> {
    pub name: String,
    /// The packed (`E7 DC`) or plain container.
    pub code: &'a [u8],
    /// The 144-byte stage record (program object `+0x48`).
    pub header: &'a [u8],
}

/// One effect: its program indices, state blocks and passes.
#[allow(dead_code, reason = "each user of the reader takes some of the fields")]
pub struct Effect<'a> {
    pub name: String,
    /// Indices into [`Database::programs`], per list.
    pub lists: [Vec<u32>; 6],
    pub raster: Vec<&'a [u8]>,
    pub depth: Vec<&'a [u8]>,
    pub blend: Vec<&'a [u8]>,
    pub sampler: Vec<&'a [u8]>,
    /// The 24-byte pass records.
    pub passes: Vec<&'a [u8]>,
    /// The builder's own check: the in-memory tail ends at `tail`.
    pub tail_matches: bool,
}

pub struct Database<'a> {
    pub programs: [Vec<Program<'a>>; 6],
    pub effects: Vec<Effect<'a>>,
}

/// Header flags bits 56 and 57 both set: the stage slot holds a mesh program.
pub fn is_mesh(header: &[u8]) -> bool {
    let flags = u64::from_le_bytes(header[8..16].try_into().expect("8 bytes"));
    !flags & 0x0300_0000_0000_0000 == 0
}

/// The inflated size a packed container (`0xDCE7`) states at `+8`.
pub fn inflated_size(code: &[u8]) -> Option<usize> {
    (code.len() >= 12 && code[..2] == [0xE7, 0xDC])
        .then(|| u32::from_le_bytes(code[8..12].try_into().expect("4 bytes")) as usize)
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.data.get(self.at..end)?;
        self.at = end;
        Some(out)
    }
    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }
    fn u32(&mut self) -> Option<u32> {
        self.bytes(4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
    }
    fn blob(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        self.bytes(n)
    }
    fn name(&mut self) -> Option<String> {
        let len = self.u8()? as usize;
        Some(String::from_utf8_lossy(self.bytes(len)?).trim_end_matches('\0').to_owned())
    }
    /// `u32 n`, then `n` records of `size` bytes.
    fn records(&mut self, size: usize) -> Option<Vec<&'a [u8]>> {
        let n = self.u32()? as usize;
        Some(self.bytes(n.checked_mul(size)?)?.chunks_exact(size).collect())
    }
}

fn program<'a>(r: &mut Reader<'a>, compute: bool) -> Option<Program<'a>> {
    let name = r.name()?;
    let _version = r.u8()?;
    let code = r.blob()?;
    r.bytes(8)?;
    let header = r.bytes(144)?;
    r.blob()?;
    if compute && header[15] & 3 == 2 {
        r.blob()?;
    }
    Some(Program { name, code, header })
}

/// One effect's build.
fn effect<'a>(r: &mut Reader<'a>) -> Option<Effect<'a>> {
    let name = r.name()?;
    let tail = r.u32()? as usize;
    let mut memory = 0usize;
    let mut lists: [Vec<u32>; 6] = Default::default();
    for list in &mut lists {
        *list = r.records(4)?.iter().map(|b| u32::from_le_bytes((*b).try_into().expect("4 bytes"))).collect();
        memory += 8 * (list.len() + 1);
    }
    r.bytes(72)?;
    r.bytes(8)?;
    let raster = r.records(16)?;
    let depth = r.records(24)?;
    let blend = r.records(68)?;
    let sampler = r.records(36)?;
    let names = r.records(4)?.len();
    let passes = r.records(24)?;
    let third = r.records(4)?.len();
    memory += 8 * names + 24 * passes.len() + 4 * third + 8 * passes.len();
    let shared = r.u32()?;
    if shared != 0x8000_0000 {
        r.bytes(shared as usize)?;
        memory += shared as usize;
    }
    for _ in 0..2 {
        memory += r.blob()?.len();
    }
    let count = (r.u32()? & 0xFF_FFFF) as usize;
    if count != 0 {
        memory = memory.next_multiple_of(8);
    }
    memory += 8 * count;
    for _ in 0..count {
        let size = r.u32()?;
        if size == 0x8000_0000 {
            r.bytes(4)?;
        } else {
            r.bytes(size as usize)?;
            memory += size as usize;
        }
    }
    memory += r.blob()?.len();
    Some(Effect { name, lists, raster, depth, blend, sampler, passes, tail_matches: memory == tail })
}

fn database(data: &[u8], at: usize) -> Option<Database<'_>> {
    let mut r = Reader { data, at };
    if r.bytes(4)? != MAGIC {
        return None;
    }
    r.bytes(8)?;
    for _ in 0..r.u32()? {
        r.blob()?;
    }
    r.blob()?;
    let mut programs: [Vec<Program<'_>>; 6] = Default::default();
    for (list, out) in programs.iter_mut().enumerate() {
        for _ in 0..r.u32()? {
            out.push(program(&mut r, list == 5)?);
        }
    }
    let mut effects = Vec::new();
    for _ in 0..r.u32()? {
        effects.push(effect(&mut r)?);
    }
    Some(Database { programs, effects })
}

/// The interface's effects (`"scaleform_shaders_base"`, `"_shadows"`...): the
/// 16 names of the title's own table, which only the interface's pipeline
/// builder reads.
const INTERFACE: &str = "scaleform_shaders_";

/// The vertex programs only the interface's effects name, as stored (packed
/// or plain); `None` when `data` holds no such effect or one was misread. A
/// program another effect names too is left out.
#[allow(dead_code, reason = "the product's; the dev tools read the database")]
pub fn interface_vertices<'a>(data: &'a [u8]) -> Option<Vec<&'a [u8]>> {
    let mut out = Vec::new();
    for (_, db) in databases(data) {
        let Some(db) = db else { continue };
        let (interface, others): (Vec<_>, Vec<_>) = db.effects.iter().partition(|e| e.name.starts_with(INTERFACE));
        if !interface.iter().all(|e| e.tail_matches) {
            return None;
        }
        let shared: std::collections::BTreeSet<u32> = others.iter().flat_map(|e| &e.lists[0]).copied().collect();
        let own: std::collections::BTreeSet<u32> = interface.iter().flat_map(|e| &e.lists[0]).copied().filter(|i| !shared.contains(i)).collect();
        for index in own {
            out.push(db.programs[0].get(index as usize)?.code);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Every place the magic stands at, with the database read there (`None`
/// where it is not one).
pub fn databases(data: &[u8]) -> Vec<(usize, Option<Database<'_>>)> {
    memchr::memmem::find_iter(data, MAGIC).map(|at| (at, database(data, at))).collect()
}
