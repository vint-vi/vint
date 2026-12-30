//! The bytes of the shipped list.
//!
//! ```text
//! "EHPIPES1" [title 32][checksum u128][length u32] deflate(
//!   [keys n][n x 32]            every shader key, sorted
//!   [roots n][n x root]         `super::roots`
//!   [states n][n x (len, bytes)] a record's own encoding with its name, root
//!                               and keys zero: the state alone
//!   [pipelines n]               and a column each for: the state (as the step from
//!                               the one before), the root, each key, the drawn mark
//! )
//! ```
//!
//! Numbers without a size are LEB128. The pipelines are sorted, so neither the order
//! of the runs nor that of the lists is in the file. The checksum is of the title and
//! the unpacked bytes: it names the list whatever packed it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use enginehook_contract::refusal::Refusal;

use super::super::list::{self, Record, Root, StageKey};
use super::roots::Plain;
use super::{Contents, DAMAGED, Entry, NOT_PACKED, OTHER_FORM, ROOT_MISSING, ROOT_NOT_PLAIN, SEMANTIC_UNKNOWN, Title};

const MAGIC: &[u8; 8] = b"EHPIPES1";
const HEADER: usize = 8 + 32 + 16 + 4;
/// No list comes near it: a longer one is damaged.
const MOST: usize = 256 << 20;

/// The vertex semantics D3D names itself.
const SEMANTICS: [&[u8]; 10] =
    [b"BINORMAL", b"BLENDINDICES", b"BLENDWEIGHT", b"COLOR", b"NORMAL", b"POSITION", b"POSITIONT", b"PSIZE", b"TANGENT", b"TEXCOORD"];

pub(super) fn put(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn number(&mut self) -> Option<u32> {
        let mut value = 0u64;
        for shift in (0..35).step_by(7) {
            let byte = self.bytes(1)?[0];
            value |= u64::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                return u32::try_from(value).ok();
            }
        }
        None
    }

    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    /// A count of things of at least one byte each.
    pub(super) fn count(&mut self) -> Option<usize> {
        let n = self.number()? as usize;
        (n <= self.0.len()).then_some(n)
    }

    fn column(&mut self, n: usize) -> Option<Vec<u32>> {
        (0..n).map(|_| self.number()).collect()
    }
}

/// `record` without its name, root and keys, and its keys in the order of
/// [`list::rekey`].
fn apart(record: &Record) -> (Record, Vec<StageKey>) {
    let keys = RefCell::new(Vec::new());
    let mut state = list::rekey(record, |key| {
        keys.borrow_mut().push(*key);
        Some([0; 32])
    })
    .expect("every key has an answer");
    match &mut state {
        Record::Graphics(g) => (g.name, g.root) = (0, 0),
        Record::Compute(c) => (c.name, c.root) = (0, 0),
        Record::Mesh(m) => (m.name, m.root) = (0, 0),
        Record::Root(_) => {}
    }
    (state, keys.into_inner())
}

/// The record of `state` on `root` with `keys`.
fn whole(state: &Record, root: u128, keys: &[StageKey]) -> Option<Record> {
    let left = RefCell::new(keys.iter());
    let mut record = list::rekey(state, |_| left.borrow_mut().next().copied())?;
    match &mut record {
        Record::Graphics(g) => g.root = root,
        Record::Compute(c) => c.root = root,
        Record::Mesh(m) => m.root = root,
        Record::Root(_) => return None,
    }
    left.into_inner().next().is_none().then_some(record)
}

fn semantics_known(record: &Record) -> bool {
    match record {
        Record::Graphics(g) => g.input_layout.iter().all(|element| SEMANTICS.contains(&element.name.as_slice())),
        _ => true,
    }
}

/// What names a list: its title and its unpacked bytes.
fn checksum(title: &Title, body: &[u8]) -> u128 {
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    h.update(title);
    h.update(body);
    h.digest128()
}

/// The place of `of` among sorted `all`.
fn place<T: Ord>(all: &[T], of: &T) -> u32 {
    all.binary_search(of).expect("it was collected from the same records") as u32
}

/// The file that says `contents`. The same bytes for the same contents, however
/// they are ordered.
pub(super) fn write(contents: &Contents) -> Result<Vec<u8>, Refusal> {
    let mut plain: HashMap<u128, Vec<u8>> = HashMap::new();
    for record in &contents.roots {
        let Record::Root(root) = record else { continue };
        plain.insert(root.key, Plain::of(root).ok_or(ROOT_NOT_PLAIN)?.encode());
    }
    let mut rows = Vec::with_capacity(contents.entries.len());
    for entry in &contents.entries {
        if !semantics_known(&entry.record) {
            return Err(SEMANTIC_UNKNOWN);
        }
        let root = entry.record.root().and_then(|root| plain.get(&root)).ok_or(ROOT_MISSING)?;
        let (state, keys) = apart(&entry.record);
        rows.push((list::encode(&state), root, keys, entry.drawn));
    }
    rows.sort_unstable();
    rows.dedup();
    let keys: Vec<StageKey> = rows.iter().flat_map(|row| &row.2).copied().collect::<BTreeSet<_>>().into_iter().collect();
    let roots: Vec<&Vec<u8>> = rows.iter().map(|row| row.1).collect::<BTreeSet<_>>().into_iter().collect();
    let states: Vec<&Vec<u8>> = rows.iter().map(|row| &row.0).collect::<BTreeSet<_>>().into_iter().collect();

    let mut body = Vec::new();
    put(&mut body, keys.len() as u32);
    keys.iter().for_each(|key| body.extend_from_slice(key));
    put(&mut body, roots.len() as u32);
    roots.iter().for_each(|root| body.extend_from_slice(root));
    put(&mut body, states.len() as u32);
    for state in &states {
        put(&mut body, state.len() as u32);
        body.extend_from_slice(state);
    }
    put(&mut body, rows.len() as u32);
    let mut before = 0;
    for row in &rows {
        let at = place(&states, &&row.0);
        put(&mut body, at - before);
        before = at;
    }
    rows.iter().for_each(|row| put(&mut body, place(&roots, &row.1)));
    for slot in 0..rows.iter().map(|row| row.2.len()).max().unwrap_or(0) {
        rows.iter().filter_map(|row| row.2.get(slot)).for_each(|key| put(&mut body, place(&keys, key)));
    }
    body.extend(rows.iter().map(|row| u8::from(row.3)));

    let mut file = MAGIC.to_vec();
    file.extend_from_slice(&contents.title);
    file.extend_from_slice(&checksum(&contents.title, &body).to_le_bytes());
    file.extend_from_slice(&u32::try_from(body.len()).ok().filter(|n| *n as usize <= MOST).ok_or(NOT_PACKED)?.to_le_bytes());
    file.extend_from_slice(&pack(&body).ok_or(NOT_PACKED)?);
    Ok(file)
}

fn pack(bytes: &[u8]) -> Option<Vec<u8>> {
    // Bytes that do not pack grow by a few per block.
    let mut out = vec![0; bytes.len() + bytes.len() / 64 + 256];
    let mut state = zlib_rs::Deflate::new(9, false, 15);
    let status = state.compress(bytes, &mut out, zlib_rs::DeflateFlush::Finish).ok()?;
    out.truncate(state.total_out() as usize);
    (status == zlib_rs::Status::StreamEnd).then_some(out)
}

fn unpack(packed: &[u8], length: usize) -> Option<Vec<u8>> {
    let mut out = vec![0; length];
    let mut state = zlib_rs::Inflate::new(false, 15);
    let status = state.decompress(packed, &mut out, zlib_rs::InflateFlush::Finish).ok()?;
    (status == zlib_rs::Status::StreamEnd && state.total_out() as usize == length).then_some(out)
}

/// The front of a file: which title its list is for, and what names the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Head {
    pub(super) title: Title,
    pub(super) checksum: u128,
    length: usize,
}

/// The head of `file`. Refusals: `shipped-list-format`, `shipped-list-damaged`.
pub(super) fn head(file: &[u8]) -> Result<Head, Refusal> {
    if !file.starts_with(MAGIC) {
        return Err(OTHER_FORM);
    }
    let head = file.get(MAGIC.len()..HEADER).ok_or(DAMAGED)?;
    let (title, rest) = head.split_first_chunk::<32>().ok_or(DAMAGED)?;
    let (checksum, length) = rest.split_first_chunk::<16>().ok_or(DAMAGED)?;
    let length = u32::from_le_bytes(length.try_into().map_err(|_| DAMAGED)?) as usize;
    if length > MOST {
        return Err(DAMAGED);
    }
    Ok(Head { title: *title, checksum: u128::from_le_bytes(*checksum), length })
}

/// What `file` says, its root signatures serialized by this PC. Refusals: those
/// of [`head`].
pub(super) fn read(file: &[u8]) -> Result<Contents, Refusal> {
    let head = head(file)?;
    let body = unpack(&file[HEADER..], head.length).ok_or(DAMAGED)?;
    if checksum(&head.title, &body) != head.checksum {
        return Err(DAMAGED);
    }
    contents(head.title, &body).ok_or(DAMAGED)
}

fn contents(title: Title, body: &[u8]) -> Option<Contents> {
    let mut r = Reader(body);
    let n = r.count()?;
    let keys = r.bytes(n.checked_mul(32)?)?.as_chunks::<32>().0;
    let n = r.count()?;
    let roots: Vec<Root> = (0..n).map(|_| Plain::decode(&mut r)?.root()).collect::<Option<_>>()?;
    let n = r.count()?;
    let states: Vec<(Record, usize)> = (0..n)
        .map(|_| {
            let len = r.count()?;
            let state = list::decode(r.bytes(len)?)?;
            let slots = apart(&state).1.len();
            Some((state, slots))
        })
        .collect::<Option<_>>()?;
    let n = r.count()?;
    let mut at = 0u32;
    let steps = r.column(n)?;
    let of: Vec<&(Record, usize)> = steps
        .into_iter()
        .map(|step| {
            at = at.checked_add(step)?;
            states.get(at as usize)
        })
        .collect::<Option<_>>()?;
    let root = r.column(n)?;
    let mut slots: Vec<Vec<StageKey>> = vec![Vec::new(); n];
    for slot in 0..states.iter().map(|(_, slots)| *slots).max().unwrap_or(0) {
        for (keys_of, _) in slots.iter_mut().zip(&of).filter(|(_, (_, slots))| *slots > slot) {
            keys_of.push(*keys.get(r.number()? as usize)?);
        }
    }
    let drawn = r.bytes(n)?;
    let entries = (0..n)
        .map(|i| Some(Entry { record: whole(&of[i].0, roots.get(root[i] as usize)?.key, &slots[i])?, drawn: drawn[i] == 1 }))
        .collect::<Option<_>>()?;
    r.0.is_empty().then(|| Contents { title, roots: roots.into_iter().map(Record::Root).collect(), entries })
}

/// What a file of `bytes` holds beside its pipelines, by name.
pub(super) fn sizes(contents: &Contents) -> BTreeMap<&'static str, usize> {
    let mut keys = BTreeSet::new();
    let mut states = BTreeSet::new();
    for entry in &contents.entries {
        let (state, of) = apart(&entry.record);
        keys.extend(of);
        states.insert(list::encode(&state));
    }
    BTreeMap::from([("shader keys", keys.len()), ("states", states.len()), ("root signatures", contents.roots.len())])
}
