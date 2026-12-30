//! The title-capacity rows: decode, plan, stubs and the named refusals.

use enginehook_d3d12::gpu_build::VIEW_SLOTS;
use enginehook_seam::sitetable::{Field, SiteEntry, SiteTable, blake3_hex};

use super::plan::{self, Count, Form};
use super::{BAD_BYTES, BAD_IMAGE, BAD_ROW, REACH, install, stubs};

const ROWS: &str = include_str!("../../sites/title-capacity.toml");
const BASE: usize = 0x1_4000_0000;

fn fresh() -> SiteTable {
    SiteTable::parse(ROWS).unwrap()
}

fn entry<'t>(table: &'t mut SiteTable, name: &str) -> &'t mut SiteEntry {
    table.sites.iter_mut().find(|entry| entry.name == name).unwrap()
}

fn planned(table: &SiteTable) -> Result<plan::Plan<'_>, enginehook_contract::refusal::Refusal> {
    plan::plan(&table.sites.iter().collect::<Vec<_>>(), u32::MAX)
}

#[test]
fn the_table_plans_both_capacities() {
    let table = fresh();
    assert!(table.verify_sites().is_empty());
    let plan = install::plan_table(&table, &table.image, VIEW_SLOTS).unwrap();
    let records = plan.records;
    assert_eq!((records.title_records, records.records, records.record_bytes), (20_000, 40_000, 48));
    // 20,000 more records of 48 bytes and the 128-byte rounding fit 1 MiB.
    assert_eq!(records.r4_grow, 0x10_0000);
    let list = plan.list;
    assert_eq!((list.title_entries, list.entries, list.entry_bytes), (47_500, 95_000, 32));
    assert_eq!((list.block, list.array, list.cursor), (0x93F_6820, 0x940_BFF0, 0x957_F170));
    assert_eq!(list.block_bytes(), 0x157D0 + 95_000 * 32);
    let refs: Vec<_> = plan.rows.iter().filter(|row| matches!(row.form, Form::ListRef { .. })).collect();
    assert_eq!(refs.len(), 46);
    assert!(plan.rows.iter().any(|row| row.form == Form::ListAppend(0x957_F170)));
    assert!(plan.rows.iter().any(|row| row.form == Form::RecordCount(0x18)));
    // Both readers of the persistent descriptor count, one shift.
    let shift = u8::from(VIEW_SLOTS == u32::MAX);
    assert_eq!((plan.descriptor_shift, plan.descriptor_counts), (shift, [0xA94_393C, 0xA94_3940]));
    assert!(plan.rows.iter().any(|row| row.form == Form::SlotAlloc));
    // The release reads the base the allocator reads.
    assert!(plan.rows.iter().any(|row| row.form == Form::SlotFree(0x75E_74E8)));
    for register in [Count::Esi, Count::Ecx] {
        assert!(plan.rows.iter().any(|row| row.form == Form::DescriptorCount { register, target: 0xA94_3940 }));
    }
}

/// The slots of an arena block, and what comes before the arena.
const BLOCK: u64 = 4_096;
const TITLE_SLOTS: u64 = 327_680;
const SETS: u64 = 32_768;

/// The title takes the arena's blocks in turn, so the whole of the last one
/// must be below the heap's limit, not only the tables a run was seen to fill.
#[test]
fn every_arena_block_is_below_the_view_limit() {
    let table = fresh();
    // The build's own limit, vkd3d-proton's off its descriptor heap path, a
    // heap that holds the layout to its last slot but one, and what the AMD
    // driver of Windows reports: the layout there is the one of no limit.
    for limit in [VIEW_SLOTS, 1_000_000, 1_572_865, 33_554_432] {
        every_block_is_below(&table, limit);
    }
}

fn every_block_is_below(table: &SiteTable, limit: u32) {
    let plan = install::plan_table(table, &table.image, limit).unwrap();
    let short = limit == 1_000_000;
    assert_eq!((plan.arena.title_blocks, plan.arena.blocks), (216, short.then_some(156)));
    assert_eq!(plan.descriptor_shift, u8::from(!short));
    assert_eq!((plan.arena.count, plan.arena.records, plan.arena.token), (0xA94_3914, 0x75D_F1C0, 0x4DA_D000));
    let blocks = u64::from(plan.arena.blocks.unwrap_or(plan.arena.title_blocks));
    let end = (TITLE_SLOTS << plan.descriptor_shift) + SETS + blocks * BLOCK;
    assert_eq!(end, if short { 999_424 } else { 1_572_864 });
    assert!(end < u64::from(limit));
}

/// The two NVIDIA logs: the refused table was at slot 1,003,383 both times,
/// in the first block that crosses the limit, whatever came before the arena.
#[test]
fn the_logged_stops_are_the_first_block_past_the_limit() {
    const LIMIT: u32 = 1_000_000;
    const REFUSED: u64 = 32_108_256 / 32;
    for (heap, before, block, fit) in [(1_572_864, 2 * TITLE_SLOTS + SETS, 76, 76), (1_245_184, TITLE_SLOTS + SETS, 156, 156)] {
        assert_eq!(before + 216 * BLOCK, heap);
        assert_eq!((REFUSED - before) / BLOCK, block);
        let fitted = plan::fitted_blocks(216, BLOCK as u32, before, LIMIT).unwrap().unwrap();
        assert_eq!(fitted, fit);
        assert!(before + u64::from(fitted) * BLOCK <= REFUSED, "the refused block is gone");
        assert!(before + u64::from(fitted + 1) * BLOCK > u64::from(LIMIT - 1), "no more would fit");
    }
    // The title's count where it fits or the heap has no limit; none where
    // the arena would be smaller than the title's least.
    assert_eq!(plan::fitted_blocks(216, 4_096, 0, LIMIT), Some(None));
    assert_eq!(plan::fitted_blocks(216, 4_096, 688_128, u32::MAX), Some(None));
    assert_eq!(plan::fitted_blocks(216, 4_096, 870_000, LIMIT), None);
    assert_eq!(plan::fitted_blocks(216, 4_096, 1_000_000, LIMIT), None);
}

/// Every reader of the block count gets the same one, in the same register.
#[test]
fn the_block_count_readers_change_together() {
    let table = fresh();
    let plan = install::plan_table(&table, &table.image, VIEW_SLOTS).unwrap();
    let aimed = install::aimed_rows(&plan, BASE, BASE + 0xB10_0000).unwrap();
    let new: Vec<_> = plan.rows.iter().zip(&aimed).filter(|(row, _)| matches!(row.form, Form::ArenaBlocks { .. })).collect();
    assert_eq!(new.len(), 3);
    for (row, new) in new {
        assert_eq!(new.is_some(), VIEW_SLOTS != u32::MAX, "{}", row.name);
    }
    // mov eax|ecx, 156; nop: the length of the load it replaces.
    assert_eq!(stubs::blocks_load(0xB8, 156), [0xB8, 156, 0, 0, 0, 0x90]);
    // A reader of another count.
    let mut table = fresh();
    let row = entry(&mut table, "arena_blocks_43c3a23");
    row.bytes[2] ^= 4;
    row.blake3 = blake3_hex(&row.bytes);
    assert_eq!(planned(&table).err(), Some(BAD_ROW));
    assert_eq!(super::blocks::render(156, [40, 5, 78]), "node-arena blocks=156 recording=40 on-gpu=5 peak=78(50.0%)");
}

#[test]
fn every_reference_is_aimed_at_the_same_offset_of_the_host_block() {
    let table = fresh();
    let plan = install::plan_table(&table, &table.image, VIEW_SLOTS).unwrap();
    let host = BASE + 0xB10_0000;
    let aimed = install::aimed_rows(&plan, BASE, host).unwrap();
    for (row, new) in plan.rows.iter().zip(&aimed) {
        match row.form {
            Form::ListRef { disp_at, target } => {
                let new = new.as_ref().unwrap();
                assert_eq!(new.len(), row.bytes.len());
                assert_eq!(&new[..disp_at], &row.bytes[..disp_at]);
                let to = plan::rip_target(BASE + row.rva, new, disp_at).unwrap();
                assert_eq!(to, host + (target - plan.list.block), "{}", row.name);
            }
            Form::ListCapacity => {
                let new = new.as_ref().unwrap();
                assert_eq!(&new[..6], &row.bytes[..6]);
                assert_eq!(&new[6..], &95_000u32.to_le_bytes());
            }
            Form::ArenaBlocks { .. } => {}
            // mov eax, 16 in the call's five bytes.
            Form::JobContexts(_) => assert_eq!(new.as_deref(), Some(&[0xB8, 16, 0, 0, 0][..])),
            _ => assert!(new.is_none()),
        }
    }
    // A block past a 32-bit displacement is refused by name.
    assert_eq!(install::aimed_rows(&plan, BASE, BASE + 0x9000_0000).err(), Some(REACH));
}

#[test]
fn the_stubs_keep_the_titles_instructions() {
    let table = fresh();
    let plan = install::plan_table(&table, &table.image, VIEW_SLOTS).unwrap();
    let count = stubs::count_stub(0x18, &plan.records, 0x1122_3344_5566_7788);
    // mov eax,[rax+18h]; cmp eax,20000; jne fail; mov eax,40000; shl eax,4; lea ebx,[rax+rax*2]; ret.
    assert_eq!(&count[..4], &[0x8B, 0x40, 0x18, 0x3D]);
    assert_eq!(&count[4..8], &20_000u32.to_le_bytes());
    assert_eq!(&count[8..11], &[0x75, 0x0C, 0xB8]);
    assert_eq!(&count[11..15], &40_000u32.to_le_bytes());
    assert_eq!(&count[15..22], &[0xC1, 0xE0, 0x04, 0x8D, 0x1C, 0x40, 0xC3]);
    // fail (8 + 2 + 12 = 22): mov ecx,eax; mov edx,20000; jmp [rip+0].
    assert_eq!(&count[22..25], &[0x89, 0xC1, 0xBA]);
    assert_eq!(&count[29..35], &[0xFF, 0x25, 0, 0, 0, 0]);
    assert_eq!(&count[35..], &0x1122_3344_5566_7788u64.to_le_bytes());
    assert!(count.len() <= 48);
    let r4 = stubs::r4_stub(0x10_0000);
    assert_eq!(&r4[..7], &plan::R4_SITE);
    assert_eq!(&r4[7..9], &[0x48, 0xB8]);
    assert_eq!(&r4[9..17], &0x10_0000u64.to_le_bytes());
    assert_eq!(r4.last(), Some(&0xC3));
    assert!(r4.len() <= 48);
    // mov rax,count; add esi|ecx,[rax]; shl esi|ecx,1; ret.
    for (register, add, shl) in [(Count::Esi, 0x30, 0xE6), (Count::Ecx, 0x08, 0xE1)] {
        let count = stubs::descriptor_count_stub(register, 0x1122_3344_5566_7788, 1);
        assert_eq!(&count[..2], &[0x48, 0xB8]);
        assert_eq!(&count[2..10], &0x1122_3344_5566_7788u64.to_le_bytes());
        assert_eq!(&count[10..], &[0x03, add, 0xC1, shl, 1, 0xC3]);
    }
    let full = stubs::full_stub(None, 0x1000);
    // test rdi,rdi; jz +6 (over the two instructions and ret).
    assert_eq!(&full[..5], &[0x48, 0x85, 0xFF, 0x74, 0x06]);
    assert_eq!(&full[5..10], &plan::FULL_SITE);
    assert_eq!(full[10], 0xC3);
    assert_eq!(&full[11..13], &[0xFF, 0x25]);
    assert!(full.len() <= 48);
    // The measuring build's: jz over the two instructions, the count, the ret.
    let counted = stubs::full_stub(Some(0x1122_3344_5566_7788), 0x1000);
    assert_eq!(&counted[..5], &[0x48, 0x85, 0xFF, 0x74, 22]);
    assert_eq!(&counted[5..13], &[&plan::FULL_SITE[..], &[0x50, 0x48, 0xB8]].concat());
    assert_eq!(&counted[13..21], &0x1122_3344_5566_7788u64.to_le_bytes());
    assert_eq!(&counted[21..29], &[0xF0, 0x48, 0xFF, 0x00, 0x58, 0xC3, 0xFF, 0x25]);
    assert!(counted.len() <= 48);
    assert_eq!(super::slots::render_records(9, 3), "draw-records taken=9 frames=3 per_frame=3");
    let append = stubs::append_stub(0xAAAA, 0xBBBB, 0xCCCC, 0xDDDD);
    assert_eq!(&append[10..15], &[0xF0, 0x49, 0x0F, 0xC1, 0x03]);
    assert_eq!(&append[2..10], &0xAAAAu64.to_le_bytes());
    assert_eq!(&append[17..25], &0xBBBBu64.to_le_bytes());
    // cmp rax,r11; jae over the 14-byte jump back.
    assert_eq!(&append[25..30], &[0x4C, 0x39, 0xD8, 0x73, 0x0E]);
    assert_eq!(&append[36..44], &0xCCCCu64.to_le_bytes());
    assert_eq!(&append[44..49], &[0x48, 0x89, 0xC1, 0x49, 0xBB]);
    assert_eq!(&append[57..], &[0x41, 0xFF, 0xD3]);
}

/// The slot stubs, run: the allocator's end hands the slot back and counts
/// it, or reaches the stop's address with a null slot; the release computes
/// the title's offset and counts the slot back.
#[test]
fn the_slot_stubs_hand_back_count_and_stop() {
    const LIVE: usize = 0x1122_3344_5566_7788;
    let product = stubs::slot_alloc_stub(None, 0x1000);
    // The title's instructions up to its ret; test r8,r8; jz over the ret.
    assert_eq!(&product[..6], &plan::SLOT_ALLOC_SITE[..6]);
    assert_eq!(&product[6..12], &[0x4D, 0x85, 0xC0, 0x74, 0x01, 0xC3]);
    assert_eq!(&product[12..18], &[0xFF, 0x25, 0, 0, 0, 0]);
    let counted = stubs::slot_alloc_stub(Some(LIVE), 0x1000);
    // jz over mov r9,live; lock inc [r9]; ret (10 + 4 + 1).
    assert_eq!(&counted[9..13], &[0x74, 15, 0x49, 0xB9]);
    assert_eq!(&counted[13..21], &(LIVE as u64).to_le_bytes());
    assert_eq!(&counted[21..26], &[0xF0, 0x49, 0xFF, 0x01, 0xC3]);
    assert_eq!(&counted[26..28], &[0xFF, 0x25]);
    let free = stubs::slot_free_stub(0xBEEF, LIVE);
    assert_eq!(&free[..5], &[0x48, 0x89, 0xC8, 0x49, 0xB9]);
    assert_eq!(&free[5..13], &0xBEEFu64.to_le_bytes());
    assert_eq!(&free[13..18], &[0x49, 0x2B, 0x01, 0x49, 0xB9]);
    assert_eq!(&free[26..], &[0xF0, 0x49, 0xFF, 0x09, 0xC3]);
    assert!(counted.len() <= 48 && free.len() <= 48);
    assert_eq!(super::slots::render(1, 3, 4), "descriptor-slots live=1/4(25.0%) peak=3(75.0%)");
}

/// Sets an integer field of a row.
fn set(table: &mut SiteTable, name: &str, key: &str, value: i64) {
    entry(table, name).fields.insert(key.into(), Field::Int(value));
}

#[test]
fn a_record_pool_past_the_titles_bounds_is_refused() {
    // Past the release list's 40,000 places, not larger than the title's,
    // an R4 grow too small or off the granule.
    for (key, value) in [("records", 40_001), ("records", 20_000), ("release_places", 39_999), ("init_max_bytes", 1_919_999)] {
        let mut table = fresh();
        set(&mut table, "record_count_cc83ec", key, value);
        assert_eq!(planned(&table).err(), Some(BAD_ROW), "{key}={value}");
    }
    for grow in [0x1_0000, 0x10_8000] {
        let mut table = fresh();
        set(&mut table, "r4_room_5c5ffa3", "grow", grow);
        assert_eq!(planned(&table).err(), Some(BAD_ROW), "grow={grow:#x}");
    }
}

/// The region's bytes and the free list's length must stay one count.
#[test]
fn persistent_descriptor_counts_that_differ_are_refused() {
    for name in ["region_count_5c5ff1e", "list_count_2478f36"] {
        let mut table = fresh();
        set(&mut table, name, "shift", 2);
        assert_eq!(planned(&table).err(), Some(BAD_ROW), "{name}");
        // Another global than the other reader's.
        let mut table = fresh();
        let row = entry(&mut table, name);
        row.bytes[2] ^= 4;
        row.blake3 = blake3_hex(&row.bytes);
        assert_eq!(planned(&table).err(), Some(BAD_ROW), "{name}");
    }
    for shift in [0, 4] {
        let mut table = fresh();
        set(&mut table, "region_count_5c5ff1e", "shift", shift);
        set(&mut table, "list_count_2478f36", "shift", shift);
        assert_eq!(planned(&table).err(), Some(BAD_ROW), "shift={shift}");
    }
}

#[test]
fn a_list_whose_layout_disagrees_with_its_bytes_is_refused() {
    for (key, value) in [("entries", 47_500), ("title_entries", 47_499), ("cursor", 0x957_F190), ("array", 0x93F_6800)] {
        let mut table = fresh();
        set(&mut table, "list_capacity_80d62a", key, value);
        assert_eq!(planned(&table).err(), Some(BAD_ROW), "{key}={value}");
    }
    // A reference whose recorded target is not its bytes' target.
    let mut table = fresh();
    set(&mut table, "list_ref_80d5d1", "target", 0x940_C010);
    assert_eq!(planned(&table).err(), Some(BAD_ROW));
}

#[test]
fn a_job_context_count_out_of_bounds_or_another_call_is_refused() {
    let name = "job_contexts_5ada160";
    for (key, value) in [("contexts", 3), ("contexts", 65), ("title_contexts", 16), ("lookup", 0x50C_EF44)] {
        let mut table = fresh();
        set(&mut table, name, key, value);
        assert_eq!(planned(&table).err(), Some(BAD_ROW), "{key}={value}");
    }
}

#[test]
fn changed_bytes_or_a_missing_row_are_refused() {
    // Bytes with a matching digest but another shape.
    let mut table = fresh();
    let row = entry(&mut table, "pool_full_4f3fc06");
    row.bytes = vec![0x89, 0x06, 0x48, 0x89, 0xF0];
    row.blake3 = blake3_hex(&row.bytes);
    assert_eq!(planned(&table).err(), Some(BAD_ROW));
    // Bytes that no longer match their digest.
    let mut table = fresh();
    entry(&mut table, "list_ref_d31124").bytes[3] ^= 1;
    assert_eq!(planned(&table).err(), Some(BAD_ROW));
    // An append aimed elsewhere than the cursor.
    let mut table = fresh();
    let row = entry(&mut table, "list_append_25e6326");
    row.bytes[5] ^= 0x10;
    row.blake3 = blake3_hex(&row.bytes);
    assert_eq!(planned(&table).err(), Some(BAD_ROW));
    for name in ["record_count_cc83ec", "r4_room_5c5ffa3", "pool_full_4f3fc06", "list_capacity_80d62a", "list_append_25e6326", "region_count_5c5ff1e", "list_count_2478f36", "slot_alloc_55ac2a1", "slot_free_4fb0580", "arena_blocks_5c5ff62", "arena_blocks_43c3a23", "arena_blocks_247b470", "arena_records_247ac75", "arena_token_5c2c0", "job_contexts_5ada160"] {
        let mut table = fresh();
        table.sites.retain(|entry| entry.name != name);
        assert_eq!(planned(&table).err(), Some(BAD_ROW), "{name}");
    }
}

#[test]
fn another_image_or_other_code_is_refused_before_any_write() {
    let table = fresh();
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install::install_table(&table, BASE, &other).err(), Some(BAD_IMAGE));
    // A fake image whose code at the rows is not the title's: refused by
    // name at the byte compare, nothing written.
    let len = table.sites.iter().map(|s| s.rva.unwrap() as usize + s.bytes.len()).max().unwrap();
    let image = vec![0xCCu8; len];
    let base = image.as_ptr() as usize;
    assert_eq!(install::install_table(&table, base, &table.image).err(), Some(BAD_BYTES));
    assert!(image.iter().all(|&b| b == 0xCC));
}
