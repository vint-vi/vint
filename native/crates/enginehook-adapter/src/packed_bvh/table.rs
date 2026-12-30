//! The records of every prebuilt structure the archives ship, by the place of
//! their resource in its archive: one entry per archive in the `pieces` store,
//! read whole at boot.

use enginehook_contract::refusal::Refusal;
use enginehook_formats::packed_bvh::{RECORD, Record};

/// An archive's entry is missing or damaged.
pub const TABLE: Refusal = Refusal::new("packed-bvh-table");

/// One resource as the conversion found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    /// File offset of the first piece of its GPU part, and the bytes from
    /// there to the end of the last one.
    pub start: u64,
    pub len: u32,
    /// By offset.
    pub records: Vec<Record>,
}

/// An archive's entry: the two counts, then a row per resource (start,
/// length, record count), then the records.
const HEAD: usize = 8;
const ROW: usize = 16;

/// The entry of an archive with `resources`, sorted here. Two entries of the
/// archive over the same bytes are one.
pub fn encode(resources: &mut Vec<Resource>) -> Result<Vec<u8>, Refusal> {
    resources.sort_unstable_by_key(|r| r.start);
    resources.dedup();
    let records: usize = resources.iter().map(|r| r.records.len()).sum();
    let count = |n: usize| u32::try_from(n).map_err(|_| TABLE);
    let mut out = Vec::with_capacity(HEAD + resources.len() * ROW + records * RECORD);
    out.extend_from_slice(&count(resources.len())?.to_le_bytes());
    out.extend_from_slice(&count(records)?.to_le_bytes());
    for r in resources.iter() {
        out.extend_from_slice(&r.start.to_le_bytes());
        out.extend_from_slice(&r.len.to_le_bytes());
        out.extend_from_slice(&count(r.records.len())?.to_le_bytes());
    }
    for record in resources.iter().flat_map(|r| &r.records) {
        out.extend_from_slice(&record.to_bytes());
    }
    Ok(out)
}

/// The structures in `entry` when it decodes and its resources are exactly
/// those at `places` (start and length as in [`Resource`], in any order, the
/// same place more than once); else `None`.
pub fn structures_at(entry: &[u8], mut places: Vec<(u64, u32)>) -> Option<usize> {
    let mut table = Table::default();
    table.add(0, entry).ok()?;
    places.sort_unstable();
    places.dedup();
    table.rows.iter().map(|r| (r.start, r.len)).eq(places).then_some(table.records.len())
}

/// A resource: its bytes in the archive and the end of its records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    start: u64,
    len: u32,
    records_end: u32,
}

/// Every archive's resources. A row's number names a resource.
#[derive(Default)]
pub struct Table {
    /// Archive identity and its rows, one after the other.
    archives: Vec<(u64, std::ops::Range<u32>)>,
    rows: Vec<Row>,
    records: Vec<Record>,
}

impl Table {
    /// Adds the entry of `archive`; a damaged one adds nothing.
    pub fn add(&mut self, archive: u64, entry: &[u8]) -> Result<(), Refusal> {
        if self.archives.iter().any(|(a, _)| *a == archive) {
            return Err(TABLE);
        }
        let word = |b: &[u8], at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let head = entry.get(..HEAD).ok_or(TABLE)?;
        let (rows, records) = (word(head, 0) as usize, word(head, 4) as usize);
        let split = HEAD + rows * ROW;
        if entry.len() != split + records * RECORD {
            return Err(TABLE);
        }
        let first_row = self.rows.len();
        let first_record = self.records.len();
        let last_record = u32::try_from(first_record + records).map_err(|_| TABLE)?;
        let row_range = u32::try_from(first_row).map_err(|_| TABLE)?..u32::try_from(first_row + rows).map_err(|_| TABLE)?;
        let mut new = Vec::with_capacity(rows);
        let (mut end, mut at) = (0u64, first_record as u64);
        for b in entry[HEAD..split].chunks_exact(ROW) {
            let start = u64::from(word(b, 0)) | u64::from(word(b, 4)) << 32;
            let len = word(b, 8);
            at += u64::from(word(b, 12));
            if start < end || at > u64::from(last_record) {
                return Err(TABLE);
            }
            end = start.checked_add(u64::from(len)).ok_or(TABLE)?;
            new.push(Row { start, len, records_end: at as u32 });
        }
        if at != u64::from(last_record) {
            return Err(TABLE);
        }
        self.rows.reserve_exact(rows);
        self.rows.append(&mut new);
        self.records.reserve_exact(records);
        self.records.extend(entry[split..].as_chunks::<RECORD>().0.iter().map(Record::from_bytes));
        self.archives.push((archive, row_range));
        Ok(())
    }

    /// The row of the resource whose GPU part holds the archive's byte at
    /// `offset`, and whether that is its first byte.
    pub fn find(&self, archive: u64, offset: u64) -> Option<(u32, bool)> {
        let range = self.archives.iter().find(|(a, _)| *a == archive)?.1.clone();
        let rows = &self.rows[range.start as usize..range.end as usize];
        let i = rows.partition_point(|r| r.start <= offset).checked_sub(1)?;
        let row = rows[i];
        (offset - row.start < u64::from(row.len)).then_some((range.start + i as u32, offset == row.start))
    }

    /// The record of the structure at `offset` in the GPU part of `row`.
    pub fn record(&self, row: u32, offset: u64) -> Option<Record> {
        let end = self.rows.get(row as usize)?.records_end as usize;
        let start = (row as usize).checked_sub(1).map_or(0, |before| self.rows[before].records_end as usize);
        let records = &self.records[start..end];
        let i = records.binary_search_by_key(&offset, |r| u64::from(r.offset)).ok()?;
        Some(records[i])
    }

    /// Resources and structures held.
    pub fn len(&self) -> (usize, usize) {
        (self.rows.len(), self.records.len())
    }
}
