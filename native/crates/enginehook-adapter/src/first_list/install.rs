//! Site rows and installation: the one call redirected, and the code round it
//! that says where the queue is. Every address a row gives is compared with
//! what the row's own instructions reach.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{BUFFERS, QUEUE, Queue, SEAM, WATCHED, Watched, take};

const ROWS: &str = include_str!("../../sites/first-list.toml");

const BAD_TABLE: Refusal = Refusal::new("first-list-site-table");
const BAD_IMAGE: Refusal = Refusal::new("first-list-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("first-list-site-row");
const BAD_BYTES: Refusal = Refusal::new("first-list-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("first-list-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The title's calls of its wait for parts.
const PARTS_WAITS: usize = 4;

/// What a row says, in RVAs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    SetUp { lock: usize, places: usize },
    Take { target: usize, recorders: usize, kind_at: usize, kind: u32 },
    Body { read: usize, count: usize, places: usize },
    Wrap { read: usize },
    PartsWait { target: usize },
    Inputs(Watched),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
}

/// `code` against `shape`, whose `None`s are the four bytes of a displacement:
/// the displacements in order, each with the offset after it.
fn displaced(code: &[u8], shape: &[Option<&[u8]>]) -> Option<Vec<(usize, i32)>> {
    let (mut at, mut found) = (0, Vec::new());
    for part in shape {
        match part {
            Some(bytes) => {
                if code.get(at..at + bytes.len())? != *bytes {
                    return None;
                }
                at += bytes.len();
            }
            None => {
                let value = i32::from_le_bytes(code.get(at..at + 4)?.try_into().ok()?);
                at += 4;
                found.push((at, value));
            }
        }
    }
    (at == code.len()).then_some(found)
}

/// The RVA an instruction that ends at `end` and holds `displacement` names.
fn named(end: usize, displacement: i32) -> Option<usize> {
    usize::try_from(i64::try_from(end).ok()? + i64::from(displacement)).ok()
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW);
    let bytes = &entry.bytes[..];
    let parts = |shape: &[Option<&[u8]>]| displaced(bytes, shape).ok_or(BAD_ROW);
    let reaches = |found: (usize, i32), more: usize, wanted: usize| named(rva + found.0 + more, found.1) == Some(wanted);
    let form = entry.fields.get("form").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
    let (form, right) = match form {
        "queue-set-up" => {
            // lea rbx, [lock] / lea rbp, [places]
            let found = parts(&[Some(&[0x48, 0x8d, 0x1d]), None, Some(&[0x48, 0x8d, 0x2d]), None])?;
            let (lock, places) = (int("lock_rva")?, int("places_rva")?);
            (Form::SetUp { lock, places }, reaches(found[0], 0, lock) && reaches(found[1], 0, places) && places % 8 == 0)
        }
        "take" => {
            let target = int("target_rva")?;
            let kind = u32::try_from(int("kind")?).map_err(|_| BAD_ROW)?;
            (Form::Take { target, recorders: int("recorders_rva")?, kind_at: int("entry_kind_at")?, kind }, call_target(rva, bytes) == Some(target))
        }
        "take-body" => {
            // mov eax, [read] / inc eax / mov [read], eax / cmp eax, places /
            // jz / mov eax, [read] / mov rcx, rbx / cdqe /
            // mov r14, [rbp+rax*8] / dec [count] / call the give-back
            let found = parts(&[
                Some(&[0x8b, 0x05]),
                None,
                Some(&[0xff, 0xc0, 0x89, 0x05]),
                None,
                Some(&[0x3d]),
                None,
                Some(&[0x74, 0x5c, 0x8b, 0x05]),
                None,
                Some(&[0x48, 0x89, 0xd9, 0x48, 0x98, 0x4c, 0x8b, 0x74, 0xc5, 0x00, 0xff, 0x0d]),
                None,
                Some(&[0xe8]),
                None,
            ])?;
            let (read, count, places) = (int("read_rva")?, int("count_rva")?, int("places")?);
            let right = [found[0], found[1], found[3]].iter().all(|found| reaches(*found, 0, read)) && reaches(found[4], 0, count);
            (Form::Body { read, count, places }, right && usize::try_from(found[2].1) == Ok(places) && places > 1)
        }
        "queue-wrap" => {
            // mov dword [read], 0 / jmp back: the zero follows the displacement.
            let found = parts(&[Some(&[0xc7, 0x05]), None, Some(&[0, 0, 0, 0, 0xeb, 0x98])])?;
            let read = int("read_rva")?;
            (Form::Wrap { read }, reaches(found[0], 4, read))
        }
        "parts-wait" => {
            let target = int("target_rva")?;
            (Form::PartsWait { target }, call_target(rva, bytes) == Some(target))
        }
        "inputs" => {
            let mut buffers = [0; BUFFERS];
            for (index, buffer) in buffers.iter_mut().enumerate() {
                *buffer = int(&format!("buffer_{index}_rva"))?;
            }
            let watched = Watched {
                parts_wait: 0,
                entries: int("entries_rva")?,
                entry_stride: int("entry_stride")?,
                entry_event_at: int("entry_event_at")?,
                globals: int("globals_rva")?,
                globals_len: int("globals_len")?,
                scenes: int("scenes_rva")?,
                scene_count: int("scene_count_rva")?,
                scene_stride: int("scene_stride")?,
                lists: [(int("list_a_count_at")?, int("list_a_at")?), (int("list_b_count_at")?, int("list_b_at")?)],
                list_record: int("list_record")?,
                entity_kind_at: int("entity_kind_at")?,
                faces: int("faces_rva")?,
                camera: int("camera_rva")?,
                buffers,
            };
            (Form::Inputs(watched), bytes == [0x75, 0xc3, 0x48, 0x89, 0xd9] && watched.entry_stride > watched.entry_event_at && watched.list_record >= 8)
        }
        _ => return Err(BAD_ROW),
    };
    if right { Ok(Row { form, rva, bytes }) } else { Err(BAD_ROW) }
}

/// The facts of a whole table, in RVAs: each row once, the four waits, and
/// the rows of one worker's code about the same queue.
fn facts(rows: &[Row<'_>]) -> Result<(Queue, Watched), Refusal> {
    let one = |pick: &dyn Fn(&Form) -> bool| {
        let mut found = rows.iter().filter(|row| pick(&row.form));
        match (found.next(), found.next()) {
            (Some(row), None) => Ok((row.rva, row.form)),
            _ => Err(BAD_ROW),
        }
    };
    let set_up = one(&|form| matches!(form, Form::SetUp { .. }))?;
    let take = one(&|form| matches!(form, Form::Take { .. }))?;
    let body = one(&|form| matches!(form, Form::Body { .. }))?;
    let wrap = one(&|form| matches!(form, Form::Wrap { .. }))?;
    let inputs = one(&|form| matches!(form, Form::Inputs(_)))?;
    let waits: Vec<usize> = rows.iter().filter_map(|row| if let Form::PartsWait { target } = row.form { Some(target) } else { None }).collect();
    let (Form::SetUp { lock: lock_word, places }, Form::Take { target, recorders, kind_at, kind }) = (set_up.1, take.1) else { return Err(BAD_ROW) };
    let (Form::Body { read, count, places: len }, Form::Wrap { read: wrapped }, Form::Inputs(watched)) = (body.1, wrap.1, inputs.1) else {
        return Err(BAD_ROW);
    };
    // The body stands right after the take, its jump reaches the wrap, and
    // `mov rcx, rbx` right before the take (its row) hands it the set-up's lock.
    let joined = body.0 == take.0 + 5 && wrap.0 == body.0 + 0x15 + 0x5c && inputs.0 + 5 == take.0 && set_up.0 < take.0;
    let words = [lock_word, read, count, recorders].iter().all(|word| word % 4 == 0);
    if rows.len() != 5 + PARTS_WAITS || waits.len() != PARTS_WAITS || waits.iter().any(|at| *at != waits[0]) || !joined || wrapped != read || !words {
        return Err(BAD_ROW);
    }
    Ok((Queue { lock: target, places, len, read, count, recorders, kind_at, kind }, Watched { parts_wait: waits[0], ..watched }))
}

/// The rows' shape.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    facts(rows).map(|_| ())
}

fn placed((mut queue, mut watched): (Queue, Watched), base: usize) -> (Queue, Watched) {
    for at in [&mut queue.lock, &mut queue.places, &mut queue.read, &mut queue.count, &mut queue.recorders] {
        *at += base;
    }
    for at in [
        &mut watched.parts_wait,
        &mut watched.entries,
        &mut watched.globals,
        &mut watched.scenes,
        &mut watched.scene_count,
        &mut watched.faces,
        &mut watched.camera,
    ] {
        *at += base;
    }
    for at in &mut watched.buffers {
        *at += base;
    }
    (queue, watched)
}

/// The hook of a row, `None` where nothing is redirected.
fn hook(form: &Form) -> Option<usize> {
    match form {
        Form::Take { .. } => Some(take as *const () as usize),
        #[cfg(all(windows, feature = "telemetry"))]
        Form::PartsWait { .. } => Some(super::measure::parts_wait as *const () as usize),
        _ => None,
    }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    let facts = facts(&rows)?;
    // SAFETY: a caller-supplied loaded image; each span is its row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // The facts first: the redirected call never finds them unset.
    let (queue, watched) = placed(facts, image_base);
    if *QUEUE.get_or_init(|| queue) != queue || *WATCHED.get_or_init(|| watched) != watched {
        return Err(PATCH_FAILED);
    }
    for (row, hook) in rows.iter().filter_map(|row| Some((row, hook(&row.form)?))) {
        let call: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        unsafe { call_site(image_base + row.rva, call, hook) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("first-list", BAD_TABLE);
    };
    crate::audit::run(
        "first-list",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), hook(&row.form).is_some()),
        shape,
    )
}
