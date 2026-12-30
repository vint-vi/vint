//! The code the title-capacity rows install. Pure byte builders: the
//! installer places them; the tests read them.

use crate::cpu_heaps::far_jump;

use super::plan::{Count, FULL_SITE, R4_SITE, Records, SLOT_ALLOC_SITE};

/// The layout's count stub (call stub, in place of the 9-byte read and
/// scale): `mov eax,[rax+off]; cmp eax,title; jne fail; mov eax,records;
/// shl eax,4; lea ebx,[rax+rax*2]; ret; fail: mov ecx,eax; mov edx,title;
/// jmp [config]`. `eax` and `ebx` end as the title's would for `records`.
pub fn count_stub(offset: u8, records: &Records, config: usize) -> Vec<u8> {
    let mut stub = vec![0x8B, 0x40, offset, 0x3D];
    stub.extend_from_slice(&records.title_records.to_le_bytes());
    stub.extend_from_slice(&[0x75, 0x0C, 0xB8]);
    stub.extend_from_slice(&records.records.to_le_bytes());
    stub.extend_from_slice(&[0xC1, 0xE0, 0x04, 0x8D, 0x1C, 0x40, 0xC3, 0x89, 0xC1, 0xBA]);
    stub.extend_from_slice(&records.title_records.to_le_bytes());
    stub.extend_from_slice(&far_jump(config));
    stub
}

/// The regions wrapper's stub (call stub, in place of `and r15, ~0xFFFF`):
/// the title's mask, then `grow` added to R4 (`xmm6` low lane: `mov rax,
/// grow; vmovq xmm1, rax; vpaddq xmm6, xmm6, xmm1; vpxor xmm1, xmm1, xmm1;
/// ret`). `rax` and `xmm1` are dead there; the flags stay the mask's.
pub fn r4_stub(grow: u64) -> Vec<u8> {
    let mut stub = R4_SITE.to_vec();
    stub.extend_from_slice(&[0x48, 0xB8]);
    stub.extend_from_slice(&grow.to_le_bytes());
    stub.extend_from_slice(&[0xC4, 0xE1, 0xF9, 0x6E, 0xC8, 0xC5, 0xC9, 0xD4, 0xF1, 0xC5, 0xF1, 0xEF, 0xC9, 0xC3]);
    stub
}

/// A persistent-count reader's stub (call stub, in place of `add r32,
/// [count]`): `mov rax, count; add r32, [rax]; shl r32, shift; ret`. `rax`
/// and the flags are dead at both readers.
pub fn descriptor_count_stub(register: Count, count: usize, shift: u8) -> Vec<u8> {
    let (add, shl) = match register {
        Count::Esi => (0x30, 0xE6),
        Count::Ecx => (0x08, 0xE1),
    };
    let mut stub = vec![0x48, 0xB8];
    stub.extend_from_slice(&(count as u64).to_le_bytes());
    stub.extend_from_slice(&[0x03, add, 0xC1, shl, shift, 0xC3]);
    stub
}

/// The descriptor-slot allocator's end (jump stub, in place of `mov [rcx],
/// r8; pop rbx; pop rdi; pop rsi; ret`): the four instructions, `test r8, r8;
/// jz fail;`, with `live` one locked add (`mov r9, live; lock inc qword
/// [r9]`), `ret; fail: jmp [empty]`. `r9` is the allocator's own scratch. At
/// `fail` the stack is as at a function entry.
pub fn slot_alloc_stub(live: Option<usize>, empty: usize) -> Vec<u8> {
    let count = live.map_or_else(Vec::new, |live| slot_count(0x01, live));
    let mut stub = SLOT_ALLOC_SITE[..6].to_vec();
    stub.extend_from_slice(&[0x4D, 0x85, 0xC0, 0x74, count.len() as u8 + 1]);
    stub.extend_from_slice(&count);
    stub.push(0xC3);
    stub.extend_from_slice(&far_jump(empty));
    stub
}

/// The slot release's start in the measuring build (call stub, in place of
/// `mov rax, rcx; sub rax, [base]`): the same through `r9` (`mov r9, base;
/// sub rax, [r9]`), then one locked subtract from `live`, `ret`. The title
/// writes `r9` and the flags before it reads them.
pub fn slot_free_stub(base: usize, live: usize) -> Vec<u8> {
    let mut stub = vec![0x48, 0x89, 0xC8, 0x49, 0xB9];
    stub.extend_from_slice(&(base as u64).to_le_bytes());
    stub.extend_from_slice(&[0x49, 0x2B, 0x01]);
    stub.extend_from_slice(&slot_count(0x09, live));
    stub.push(0xC3);
    stub
}

/// `mov r9, live; lock inc|dec qword [r9]`.
fn slot_count(modrm: u8, live: usize) -> Vec<u8> {
    let mut code = vec![0x49, 0xB9];
    code.extend_from_slice(&(live as u64).to_le_bytes());
    code.extend_from_slice(&[0xF0, 0x49, 0xFF, modrm]);
    code
}

/// The allocator's stub (call stub, in place of `mov [rsi],eax; mov
/// rax,rdi`): `test rdi,rdi; jz fail;` the two instructions; `ret; fail:
/// jmp [full]`. At `fail` the stack is as at a function entry. With `taken`,
/// one locked add before the `ret` (`push rax; mov rax, taken; lock inc qword
/// [rax]; pop rax`); the `test` writes the flags in either form.
pub fn full_stub(taken: Option<usize>, full: usize) -> Vec<u8> {
    let count = taken.map_or_else(Vec::new, |taken| {
        let mut code = vec![0x50, 0x48, 0xB8];
        code.extend_from_slice(&(taken as u64).to_le_bytes());
        code.extend_from_slice(&[0xF0, 0x48, 0xFF, 0x00, 0x58]);
        code
    });
    let mut stub = vec![0x48, 0x85, 0xFF, 0x74, (FULL_SITE.len() + count.len()) as u8 + 1];
    stub.extend_from_slice(&FULL_SITE);
    stub.extend_from_slice(&count);
    stub.push(0xC3);
    stub.extend_from_slice(&far_jump(full));
    stub
}

/// The append's stub (jump stub, in place of `lock xadd [cursor], rax`):
/// `mov r11, cursor; lock xadd [r11], rax; mov r11, end; cmp rax, r11; jae
/// fail; jmp [back]; fail: mov rcx, rax; mov r11, hook; call r11`. `r8..r11`
/// are written by the title before they are read after the xadd; the `call`
/// leaves the stack as at a function entry (three pushes, then the call).
pub fn append_stub(cursor: usize, end: usize, back: usize, hook: usize) -> Vec<u8> {
    let mut stub = vec![0x49, 0xBB];
    stub.extend_from_slice(&(cursor as u64).to_le_bytes());
    stub.extend_from_slice(&[0xF0, 0x49, 0x0F, 0xC1, 0x03, 0x49, 0xBB]);
    stub.extend_from_slice(&(end as u64).to_le_bytes());
    stub.extend_from_slice(&[0x4C, 0x39, 0xD8, 0x73, 0x0E]);
    stub.extend_from_slice(&far_jump(back));
    stub.extend_from_slice(&[0x48, 0x89, 0xC1, 0x49, 0xBB]);
    stub.extend_from_slice(&(hook as u64).to_le_bytes());
    stub.extend_from_slice(&[0x41, 0xFF, 0xD3]);
    stub
}

/// `mov r32, count; nop` in place of a 6-byte load of the block count: `load`
/// is the opcode for the load's own register. No flags, as the load.
pub fn blocks_load(load: u8, count: u32) -> Vec<u8> {
    let mut code = vec![load];
    code.extend_from_slice(&count.to_le_bytes());
    code.push(0x90);
    code
}

/// The capacity store with `entries` as its immediate.
pub fn capacity_store(bytes: &[u8], entries: u32) -> Vec<u8> {
    let mut new = bytes.to_vec();
    new[6..10].copy_from_slice(&entries.to_le_bytes());
    new
}

/// A reference with `disp` as its displacement.
pub fn aimed_ref(bytes: &[u8], disp_at: usize, disp: i32) -> Vec<u8> {
    let mut new = bytes.to_vec();
    new[disp_at..disp_at + 4].copy_from_slice(&disp.to_le_bytes());
    new
}

/// `mov eax, contexts` in place of the pool maker's five-byte call of the
/// configuration lookup: the call's one result is `eax`, and the maker reads
/// no other volatile register after it: it sets `ecx`, `dl` and `esi` itself.
pub fn job_contexts(contexts: u32) -> Vec<u8> {
    let mut code = vec![0xB8];
    code.extend(contexts.to_le_bytes());
    code
}
