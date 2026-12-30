//! The rows of `sites/script-fix-rows.toml` and `sites/script-time-rows.toml`,
//! and what one does to a script's code (pure).

use std::ops::Range;
use std::sync::atomic::AtomicBool;

use enginehook_contract::refusal::Refusal;
use enginehook_settings::fixes::{Fix, Fixes};
use serde::Deserialize;

use super::clock::Rule;
use super::time::Slot;

pub const BAD_ROWS: Refusal = Refusal::new("script-fixes-rows");
/// The script the title loaded is not the one the row was written for.
pub const OTHER_CODE: Refusal = Refusal::new("script-fix-other-code");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    #[serde(default)]
    row: Vec<RawRow>,
    #[serde(default)]
    slot: Vec<RawSlot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSlot {
    number: u8,
    rule: Rule,
    constant: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRow {
    fix: String,
    script: u32,
    code_len: usize,
    function: usize,
    function_len: usize,
    blake3: String,
    edits: Vec<RawEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEdit {
    at: usize,
    from: String,
    to: String,
    slot: Option<u8>,
}

/// New bytes at a place of the script's code.
#[derive(Debug)]
struct Edit {
    at: usize,
    from: Vec<u8>,
    to: Vec<u8>,
    /// The slot the new instruction reads.
    slot: Option<u8>,
}

/// The length of each instruction of ours and the bytes of its code.
const LOADS: [(usize, [u8; 2]); 2] = [(3, [0xE8, 0x5E]), (6, [0xEF, 0x4D])];

impl Edit {
    fn range(&self) -> Range<usize> {
        self.at..self.at + self.to.len()
    }
}

/// What a fix changes in one function of one script.
#[derive(Debug)]
pub struct Row {
    pub fix: Fix,
    /// The program's name hash.
    pub script: u32,
    code_len: usize,
    function: Range<usize>,
    digest: blake3::Hash,
    edits: Vec<Edit>,
    /// Its outcome is in the log (a script is loaded many times).
    pub told: AtomicBool,
}

fn row(raw: RawRow) -> Option<Row> {
    let fix = Fix::ALL.into_iter().find(|fix| fix.key() == raw.fix)?;
    let function = raw.function..raw.function.checked_add(raw.function_len)?;
    let digest = blake3::Hash::from_hex(&raw.blake3).ok()?;
    let mut edits = Vec::with_capacity(raw.edits.len());
    for RawEdit { at, from, to, slot } in raw.edits {
        let (from, to) = (enginehook_seam::install::hex_pairs(&from)?, enginehook_seam::install::hex_pairs(&to)?);
        let inside = at >= function.start && at.checked_add(to.len())? <= function.end;
        if !inside || to.is_empty() || from.len() != to.len() || from == to {
            return None;
        }
        let load = LOADS.iter().any(|(len, code)| to.len() == *len && to.starts_with(code));
        if slot.is_some() != load {
            return None;
        }
        edits.push(Edit { at, from, to, slot });
    }
    let whole = !edits.is_empty() && function.end <= raw.code_len;
    whole.then(|| Row { fix, script: raw.script, code_len: raw.code_len, function, digest, edits, told: AtomicBool::new(false) })
}

/// The slots, one for each number and each with a constant its rule admits.
fn slots(raw: Vec<RawSlot>) -> Option<Vec<Slot>> {
    let mut slots: Vec<_> = raw.into_iter().map(|RawSlot { number, rule, constant }| Slot { number, rule, constant }).collect();
    slots.sort_by_key(|slot| slot.number);
    let good = slots.windows(2).all(|w| w[0].number < w[1].number) && slots.iter().all(|slot| slot.rule.admits(slot.constant));
    good.then_some(slots)
}

/// Whether every slot is read, every edit's slot exists, and the operand byte
/// goes with the slot: the title scrambles it by its place alone, so one
/// number has one byte.
fn paired(rows: &[Row], slots: &[Slot]) -> bool {
    let mut pairs: Vec<_> = rows.iter().flat_map(|row| &row.edits).filter_map(|edit| Some((edit.slot?, edit.to[2]))).collect();
    pairs.sort_unstable();
    pairs.dedup();
    let mut bytes: Vec<_> = pairs.iter().map(|(_, byte)| *byte).collect();
    bytes.sort_unstable();
    bytes.dedup();
    bytes.len() == pairs.len() && pairs.iter().map(|(number, _)| *number).eq(slots.iter().map(|slot| slot.number))
}

/// Every row of `text`, by script, and the slots they read. Two edits of one
/// script never meet, so the fixes that are on do not depend on each other.
pub fn parse(text: &str) -> Result<(Vec<Row>, Vec<Slot>), Refusal> {
    let table: Table = toml::from_str(text).map_err(|_| BAD_ROWS)?;
    let slots = slots(table.slot).ok_or(BAD_ROWS)?;
    let mut rows = table.row.into_iter().map(row).collect::<Option<Vec<_>>>().ok_or(BAD_ROWS)?;
    rows.sort_by_key(|row| row.script);
    let mut edits: Vec<_> = rows.iter().flat_map(|row| row.edits.iter().map(|edit| (row.script, edit.range()))).collect();
    edits.sort_by_key(|(script, range)| (*script, range.start));
    let meet = edits.windows(2).any(|w| w[0].0 == w[1].0 && w[0].1.end > w[1].1.start);
    if meet || !paired(&rows, &slots) { Err(BAD_ROWS) } else { Ok((rows, slots)) }
}

/// The rows of the fixes that are on.
pub fn on(rows: Vec<Row>, fixes: Fixes) -> Vec<Row> {
    rows.into_iter().filter(|row| fixes.on(row.fix)).collect()
}

/// The rows of `script` (`rows` sorted as [`parse`] leaves them).
pub fn of(rows: &[Row], script: u32) -> &[Row] {
    let start = rows.partition_point(|row| row.script < script);
    let end = rows.partition_point(|row| row.script <= script);
    &rows[start..end]
}

impl Row {
    /// The slots its new instructions read.
    pub fn slots(&self) -> impl Iterator<Item = u8> {
        self.edits.iter().filter_map(|edit| edit.slot)
    }

    /// Whether `code` is the script this row was written for: its length, and
    /// the whole function the edits are in.
    fn fits(&self, code: &[u8]) -> bool {
        code.len() == self.code_len
            && blake3::hash(&code[self.function.clone()]) == self.digest
            && self.edits.iter().all(|edit| code[edit.range()] == edit.from[..])
    }
}

/// Writes `rows`, all of one script, into its `code`. Each is compared with
/// the code as the title loaded it, before the first write; one that does not
/// fit writes nothing.
pub fn apply(rows: &[Row], code: &mut [u8], mut told: impl FnMut(&Row, Result<(), Refusal>)) {
    let fit: Vec<bool> = rows.iter().map(|row| row.fits(code)).collect();
    for (row, fits) in rows.iter().zip(fit) {
        if fits {
            for edit in &row.edits {
                code[edit.range()].copy_from_slice(&edit.to);
            }
        }
        told(row, if fits { Ok(()) } else { Err(OTHER_CODE) });
    }
}
