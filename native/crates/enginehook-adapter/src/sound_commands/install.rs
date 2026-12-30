//! Site rows and installation: every row decoded and compared with the image,
//! and every address resolved, before the first write.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, jump_stub, patch};

use super::ring::{BYTES, Calls};
use super::{CALLS, GAME, SEAM, collect, create, free, hand_over};
use crate::cpu_heaps::far_jump;

const ROWS: &str = include_str!("../../sites/sound-commands.toml");

const BAD_TABLE: Refusal = Refusal::new("sound-commands-site-table");
const BAD_IMAGE: Refusal = Refusal::new("sound-commands-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("sound-commands-site-row");
const BAD_BYTES: Refusal = Refusal::new("sound-commands-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("sound-commands-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `mov rax, [r14]; xor ecx, ecx`, the head of the mixer's loop.
const LOOP_HEAD: [u8; 5] = [0x49, 0x8B, 0x06, 0x31, 0xC9];
/// `mov ecx, imm32`.
const MOV_ECX: u8 = 0xB9;
/// `mov eax, [rsi+disp32]`.
const LOAD_COUNT: [u8; 2] = [0x8B, 0x86];
/// `add ecx, imm8; cmp eax, ecx`, the immediate at 2.
const ADD_ECX: [u8; 2] = [0x83, 0xC1];
const CMP_COUNT: [u8; 2] = [0x39, 0xC8];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The bytes of a client's allocation, which become [`BYTES`].
    Size,
    /// A direct call to `target` that goes to our hook.
    Call { target: usize },
    /// The head of the mixer's loop over the clients; `next` goes on with the
    /// next one.
    Loop { next: usize },
    /// Compared only: where the mixer keeps its count of blocks.
    Count(usize),
    /// Compared only: after how many blocks a buffer is taken.
    Delay(u8),
    /// Compared only: an instruction whose operand is `target`.
    Reaches { target: usize },
    /// Compared only.
    Same,
}

impl Form {
    pub fn writes(self) -> bool {
        matches!(self, Form::Size | Form::Call { .. } | Form::Loop { .. })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    pub name: &'a str,
    pub rva: usize,
    pub bytes: &'a [u8],
    pub form: Form,
}

/// The number at `at` of `bytes`, which ends them.
fn last_word(bytes: &[u8], at: usize) -> Option<[u8; 4]> {
    bytes.get(at..).and_then(|word| word.try_into().ok())
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let number = |key: &str| {
        let value = entry.fields.get(key).and_then(|f| f.as_int());
        value.and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
    };
    let value = |at| last_word(bytes, at).map(|word| u32::from_le_bytes(word) as usize);
    let reached = |at| {
        let displacement = i32::from_le_bytes(last_word(bytes, at)?);
        (rva + bytes.len()).checked_add_signed(displacement as isize)
    };
    let (form, shaped) = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("size") => {
            let title = bytes[0] == MOV_ECX && value(1) == Some(number("title_bytes")?);
            (Form::Size, title && number("bytes_to")? == BYTES as usize)
        }
        Some("call") => {
            let target = number("target_rva")?;
            (Form::Call { target }, bytes[0] == 0xE8 && reached(1) == Some(target))
        }
        Some("loop") => (Form::Loop { next: number("next_rva")? }, bytes == LOOP_HEAD),
        Some("count") => {
            let offset = number("offset")?;
            (Form::Count(offset), bytes.starts_with(&LOAD_COUNT) && value(2) == Some(offset))
        }
        Some("delay") => {
            let blocks = u8::try_from(number("blocks")?).map_err(|_| BAD_ROW)?;
            (Form::Delay(blocks), bytes == [&ADD_ECX[..], &[blocks], &CMP_COUNT].concat())
        }
        Some("reaches") => {
            let target = number("target_rva")?;
            (Form::Reaches { target }, reached(number("operand")?) == Some(target))
        }
        Some("same") => (Form::Same, true),
        _ => return Err(BAD_ROW),
    };
    if shaped { Ok(Row { name: &entry.name, rva, bytes, form }) } else { Err(BAD_ROW) }
}

/// The rows by name, each once.
struct Sites<'r, 'a>(&'r [Row<'a>]);

impl<'a> Sites<'_, 'a> {
    fn row(&self, name: &str) -> Result<Row<'a>, Refusal> {
        let mut named = self.0.iter().filter(|row| row.name == name);
        match (named.next(), named.next()) {
            (Some(row), None) => Ok(*row),
            _ => Err(BAD_ROW),
        }
    }

    fn called(&self, name: &str) -> Result<usize, Refusal> {
        match self.row(name)?.form {
            Form::Call { target } => Ok(target),
            _ => Err(BAD_ROW),
        }
    }

    fn reached(&self, name: &str) -> Result<usize, Refusal> {
        match self.row(name)?.form {
            Form::Reaches { target } => Ok(target),
            _ => Err(BAD_ROW),
        }
    }
}

/// What the rows say, as addresses in the image.
#[derive(Debug)]
pub struct Plan<'a> {
    size: Row<'a>,
    create: Row<'a>,
    collect: Row<'a>,
    next: usize,
    hand_over: Row<'a>,
    free: Row<'a>,
    block_count: usize,
    delay: u8,
    /// `create`, `slot_init`, `buffers_init`, `slot_fill`, `slot_free`,
    /// `close_handle`, `walk_begin`, `walk_next`, `run`, `walk_end`,
    /// `release`, and the list of clients.
    at: [usize; 12],
}

/// Every row the seam needs once, of its form, and no other.
pub fn plan<'a>(rows: &[Row<'a>]) -> Result<Plan<'a>, Refusal> {
    let sites = Sites(rows);
    let size = sites.row("client_size")?;
    let collect = sites.row("client_collect")?;
    let Form::Loop { next } = collect.form else { return Err(BAD_ROW) };
    let Form::Count(block_count) = sites.row("block_count")?.form else { return Err(BAD_ROW) };
    let Form::Delay(delay) = sites.row("block_delay")?.form else { return Err(BAD_ROW) };
    let compared = ["hand_over_as_it_was", "index_to_slot"].map(|name| sites.row(name).map(|row| row.form));
    if size.form != Form::Size || compared != [Ok(Form::Same); 2] || rows.len() != 19 {
        return Err(BAD_ROW);
    }
    sites.called("client_hand_over")?;
    Ok(Plan {
        size,
        create: sites.row("client_create")?,
        collect,
        next,
        hand_over: sites.row("client_hand_over")?,
        free: sites.row("client_free")?,
        block_count,
        delay,
        at: [
            sites.called("client_create")?,
            sites.reached("slot_init")?,
            sites.reached("buffers_init")?,
            sites.reached("slot_fill")?,
            sites.called("client_free")?,
            sites.reached("close_handle")?,
            sites.reached("walk_begin")?,
            sites.reached("walk_next")?,
            sites.reached("run")?,
            sites.reached("walk_end")?,
            sites.reached("release")?,
            sites.reached("clients")?,
        ],
    })
}

/// The title's functions in the image at `base`.
///
/// # Safety
/// `plan` was decoded from rows whose bytes are in that image.
unsafe fn resolve(plan: &Plan<'_>, base: usize) -> Calls {
    let at = plan.at.map(|rva| base + rva);
    // SAFETY: by this function's contract these are the title's functions.
    unsafe {
        Calls {
            clients: at[11],
            block_count: plan.block_count,
            delay: plan.delay.into(),
            create: std::mem::transmute::<usize, extern "system" fn(u32, u32) -> u32>(at[0]),
            slot_init: std::mem::transmute::<usize, extern "system" fn(usize) -> usize>(at[1]),
            buffers_init: std::mem::transmute::<usize, extern "system" fn(usize) -> usize>(at[2]),
            slot_fill: std::mem::transmute::<usize, extern "system" fn(usize, u32, usize, u32) -> usize>(at[3]),
            slot_free: std::mem::transmute::<usize, extern "system" fn(usize) -> usize>(at[4]),
            close_handle: std::mem::transmute::<usize, extern "system" fn(usize) -> i32>(at[5]),
            walk_begin: std::mem::transmute::<usize, extern "system" fn(*mut super::ring::Walk, usize) -> usize>(at[6]),
            walk_next: std::mem::transmute::<usize, extern "system" fn(*mut super::ring::Walk) -> usize>(at[7]),
            run: std::mem::transmute::<usize, extern "system" fn(usize, usize) -> usize>(at[8]),
            walk_end: std::mem::transmute::<usize, extern "system" fn(usize, u32)>(at[9]),
            release: std::mem::transmute::<usize, extern "system" fn(usize, i32) -> i32>(at[10]),
        }
    }
}

/// The head of the mixer's loop (jump stub, in place of `mov rax, [r14]; xor
/// ecx, ecx`): `mov rax, [r14]; mov r11, game; cmp rax, [r11]; je ours; xor
/// ecx, ecx; jmp [back]; ours: mov rcx, rsi; mov rdx, rax; mov r11, hook; call
/// r11; jmp [next]`. The loop keeps `rsi`, `rdi` and `r14` only, all
/// preserved by the call, and its stack is aligned with room for the call's
/// four arguments, as for its own calls. The flags and `r11` are dead at both ends.
pub fn collect_stub(game: usize, hook: usize, back: usize, next: usize) -> Vec<u8> {
    let mut stub = vec![0x49, 0x8B, 0x06, 0x49, 0xBB];
    stub.extend_from_slice(&(game as u64).to_le_bytes());
    stub.extend_from_slice(&[0x49, 0x3B, 0x03, 0x74, 0x10, 0x31, 0xC9]);
    stub.extend_from_slice(&far_jump(back));
    stub.extend_from_slice(&[0x48, 0x89, 0xF1, 0x48, 0x89, 0xC2, 0x49, 0xBB]);
    stub.extend_from_slice(&(hook as u64).to_le_bytes());
    stub.extend_from_slice(&[0x41, 0xFF, 0xD3]);
    stub.extend_from_slice(&far_jump(next));
    stub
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
    let plan = plan(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // SAFETY: the rows were just compared with the image.
    CALLS.set(unsafe { resolve(&plan, image_base) }).map_err(|_| PATCH_FAILED)?;
    let mut size = vec![MOV_ECX];
    size.extend_from_slice(&BYTES.to_le_bytes());
    let loop_at = image_base + plan.collect.rva;
    let stub = collect_stub(
        GAME.as_ptr() as usize,
        collect as *const () as usize,
        loop_at + LOOP_HEAD.len(),
        image_base + plan.next,
    );
    // SAFETY: bytes just compared with the image; the title has not started
    // (the patch writer refuses otherwise). The hooks have the signatures of
    // the functions they stand in for; the stub does what it displaces.
    unsafe {
        patch(image_base + plan.size.rva, plan.size.bytes, &size).map_err(|_| PATCH_FAILED)?;
        jump_stub(loop_at, plan.collect.bytes, &stub).map_err(|_| PATCH_FAILED)?;
        for (row, hook) in [
            (plan.create, create as *const () as usize),
            (plan.hand_over, hand_over as *const () as usize),
            (plan.free, free as *const () as usize),
        ] {
            let call: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
            call_site(image_base + row.rva, call, hook).map_err(|_| PATCH_FAILED)?;
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("sound-commands", BAD_TABLE);
    };
    crate::audit::run(
        "sound-commands",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), row.form.writes()),
        |rows| plan(rows).map(drop),
    )
}
