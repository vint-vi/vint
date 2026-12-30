//! The regions and node-arena rows, the regions layout and the booked
//! arena.

use enginehook_seam::sitetable::SiteTable;

use super::arena_rows::{self, CBV_SITES, Form, ROW_COUNT, SEAM_NODES};
use super::regions::{self, LAYOUT, Layout, TAIL, WriteArgs};

const BASE: usize = 0x1_4000_0000;

fn rows(table: &SiteTable) -> Vec<arena_rows::Row<'_>> {
    table
        .sites
        .iter()
        .filter(|entry| entry.seam == regions::SEAM || entry.seam == SEAM_NODES)
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .collect()
}

#[test]
fn the_compiled_rows_name_the_engine_globals_and_calls() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let rows = rows(&table);
    assert_eq!(rows.len(), ROW_COUNT);
    let facts = arena_rows::facts(&rows).unwrap();
    assert_eq!(facts.r1_base, 0x1_475D_F188);
    assert_eq!(facts.r12_size, 0x1_475D_F190);
    assert_eq!(facts.r3_cpu, 0x1_475D_F140);
    assert_eq!(facts.r3_gpu, 0x1_475D_F138);
    assert_eq!(facts.r4_base, 0x1_475D_F148);
    assert_eq!(facts.r5_base, 0x1_475D_F150);
    assert_eq!(facts.device, 0x1_475D_F048);
    assert_eq!(facts.iid, 0x1_463F_A690);
    assert_eq!(facts.record, 0x1_475D_F0E8);
    assert_eq!(facts.resource, 0x1_475D_F108);
    assert_eq!(facts.resource_va, 0x1_475D_F120);
    assert_eq!(facts.slot, 0x428);
    assert_eq!(facts.descriptor_write, 0x1_4032_0090);
    assert_eq!(facts.args, WriteArgs { element: 4, a3: 1, usage: 0x19F, s1: 1, format: 0x27, s3: 0 });
    assert_eq!(facts.constants_record, 0x1_44DA_8E70);
    assert_eq!(facts.constants_record_b, 0x1_44E6_D0A0);
    // The seven CBV sites become 256-aligned, nothing else changes length.
    let cbv: Vec<_> = rows
        .iter()
        .filter_map(|row| match row.form {
            Form::CbvAlign(new) => Some((row.rva, new)),
            _ => None,
        })
        .collect();
    assert_eq!(cbv.len(), CBV_SITES);
    let sites: Vec<usize> = cbv.iter().map(|(rva, _)| *rva).collect();
    assert_eq!(sites, vec![0x4d9f530, 0x4eeccd0, 0x378dd, 0x248d6ed, 0x4c11d, 0x248d79d, 0x49474f]);
    assert!(cbv.iter().all(|(_, new)| *new == [0x41, 0xB8, 0x00, 0x01, 0x00, 0x00]));
    // The rows of a texture written by the CPU lie where D3D12 takes a footprint.
    let footprint: Vec<_> =
        rows.iter().filter(|row| matches!(row.form, Form::FootprintAlign(_))).map(|row| (row.rva, &row.form)).collect();
    assert!(matches!(footprint[..], [(0x4f_436b, Form::FootprintAlign([0x41, 0xB8, 0x00, 0x02, 0x00, 0x00]))]));
    let without: Vec<_> = self::rows(&table).into_iter().filter(|row| row.rva != 0x4f_436b).collect();
    assert!(arena_rows::facts(&without).is_err());
    // The block fence check runs as the engine's own (native console fence).
    assert!(table.sites.iter().all(|entry| entry.rva != Some(0x5c2c0)));
    // A table missing a row is refused whole.
    assert!(arena_rows::facts(&rows[1..]).is_err());
}

/// A `global` row shorter than its 7-byte instruction is a refused row (the
/// site table admits rows from 5 bytes), never a read past its bytes.
#[test]
fn a_short_global_row_is_refused_by_name() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let global = table
        .sites
        .iter()
        .find(|entry| entry.fields.get("form").and_then(|f| f.as_str()) == Some("global"))
        .expect("a global row");
    for len in [5, 6] {
        let mut short = global.clone();
        short.bytes.truncate(len);
        short.blake3 = enginehook_seam::sitetable::blake3_hex(&short.bytes);
        let refused = arena_rows::decode(&short, BASE).map(|_| ()).unwrap_err();
        assert_eq!(refused.name(), "descriptors-site-row");
    }
}

#[test]
fn the_layout_is_contiguous_and_refuses_bad_sizes() {
    let layout = Layout::new([0x2_0000, 0x1_0000, 27 << 20, 0x1_0000, 0], 0).unwrap();
    assert_eq!(layout.low(), 0x3_0000);
    assert_eq!(layout.native_arena(), (27 << 20) + 0x1_0000 + TAIL);
    assert_eq!(layout.engine_arena(), layout.native_arena());
    assert_eq!(Layout::new([0x2_0000, 0, 0x4_0000, 0, 0], 0x1_0001), Err(LAYOUT));
    let bases = layout.bases(0x10_0000_0000);
    assert_eq!(bases[2], 0x10_0000_0000 + 0x3_0000, "R3 = R1 base + R1 + R2");
    assert_eq!(bases[3], bases[2] + (27 << 20));
    assert_eq!(bases[4], bases[3] + 0x1_0000);
    assert_eq!(Layout::new([0x2_0001, 0, 0x4_0000, 0, 0], 0), Err(LAYOUT));
    assert_eq!(Layout::new([0, 0, 0x4_0000, 0, 0], 0), Err(LAYOUT));
    assert_eq!(Layout::new([0x1_0000, 0, 0, 0, 0], 0), Err(LAYOUT));
    assert_eq!(Layout::new([u64::MAX - 0xFFFF, 0, 0x1_0000, 0, 0], 0), Err(LAYOUT));
    // R1+R2 must cover the 128 KiB the arena's heap starts before R3.
    assert_eq!(Layout::new([0x1_0000, 0, 0x4_0000, 0, 0], 0), Err(LAYOUT));
    assert!(Layout::new([0x1_0000, 0x1_0000, 0x4_0000, 0, 0], 0).is_ok());
}

/// The slots the two NVIDIA logs had, and the ones the block count that fits
/// gives: the first two are refused at boot, before any table is filled.
#[test]
fn a_layout_past_the_view_heap_is_refused_at_boot() {
    let layout = |persistent: u64, blocks: u64| {
        Layout::new([persistent * 32, 32_768 * 32, blocks * 0x2_0000, 0x1_0000, 0], 0).unwrap()
    };
    let (first, second, now) = (layout(655_360, 216), layout(327_680, 216), layout(327_680, 156));
    assert_eq!(first.slots().iter().sum::<u64>(), 1_572_864);
    assert_eq!(second.slots(), [327_680, 32_768, 884_736]);
    assert_eq!(now.slots().iter().sum::<u64>(), 999_424);
    for past in [first, second, layout(327_680, 157)] {
        assert_eq!(past.check_views(1_000_000), Err(regions::VIEW_LIMIT));
        assert_eq!(past.check_views(u32::MAX), Ok(()));
    }
    assert_eq!(now.check_views(1_000_000), Ok(()));
    assert_eq!(
        now.line(1_000_000, 156, 216),
        "view heap layout: persistent 327680 + binding sets 32768 + node arena 638976 (156 blocks of 4096) = 999424 slots, \
         the heap takes 1000000; the title configured 216 arena blocks"
    );
    // The count of half as many blocks of twice the size: the line shows it.
    assert!(now.line(1_000_000, 78, 216).contains("(78 blocks of 8192)"));
}

#[test]
fn the_plan_holds_every_region_and_the_tail_with_the_cpu_only_ones_first() {
    let layout = Layout::new([0x2_0000, 0x1_0000, 0x4_0000, 0x1_0000, 0x1_0000], 0x3_0000).unwrap();
    let plan = layout.plan().unwrap();
    assert_eq!((plan.before(), plan.ram(), plan.video()), (0x3_0000, 0x6_0000 + TAIL, 0x3_0000));
    assert_eq!(plan.ram_heap(), layout.sizes.iter().sum::<u64>() + TAIL);
    assert!(plan.flags().unordered_access);
    // R3 follows R1 and R2 when R1 starts at the heap's address.
    assert_eq!(layout.bases(0x1_0000_0000)[2] as u64, 0x1_0000_0000 + plan.before());
}

#[test]
fn the_engine_arena_flags_keep_the_uav_bit_and_drop_the_console_bit() {
    let flags = regions::arena_flags(0x0002_0004).unwrap();
    assert!(flags.unordered_access && !flags.deny_shader_resource);
    assert!(!regions::arena_flags(0x2_0000).unwrap().unordered_access);
    assert_eq!(regions::arena_flags(0x0002_0005), Err(LAYOUT), "an unknown bit");
}

/// A real owner: the regions booked like the seam does, as `Plan::Arena`
/// in the one `ResourceBook`, keyed by its resource and registered with the
/// arena (the one registration of this test binary). The book owns the
/// buffers and their heap: dropping the owner releases them.
#[test]
fn the_arena_is_booked_in_the_one_resource_book() {
    use enginehook_contract::plan::{Lifetime, Plan, Purpose};
    use enginehook_d3d12::console::queue::{FrameOrder, RetireClocks};
    use enginehook_d3d12::descriptor::arena;
    use enginehook_d3d12::resource::HostResource;
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    use windows::core::Interface;

    // Without a part in card memory: this process owns a real window device,
    // which may be a software one with no such memory.
    let layout = Layout::new([0x2_0000, 0x1_0000, 0x4_0000, 0x1_0000, 0x1_0000], 0).unwrap();
    let plan = layout.plan().unwrap();
    let host = crate::device::tests_host::TestHost::new();
    let owner = &host.owner;
    let regions::Booked { resource, gpu_va, r3, card_cpu } = regions::book_arena(owner, &plan).expect("booked");
    assert_ne!(gpu_va, 0);
    assert_eq!(card_cpu, 0);
    assert_eq!(arena::gpu_va(), Some(gpu_va));
    assert_eq!(arena::resource(), Some(resource));
    let key = owner.keys().get(resource).expect("keyed by its resource");
    let (booked, width, flags) = owner
        .book()
        .with(key, |host, plan| {
            let HostResource::Arena(host) = host else { panic!("not an arena host") };
            // SAFETY: a live buffer.
            let desc = unsafe { host.resource.GetDesc() };
            assert_eq!(plan.purpose(), Purpose::Upload { persistent_map: true });
            let Plan::Arena(plan) = plan else { panic!("not an arena plan") };
            assert_eq!(plan.lifetime(), Lifetime::Process);
            assert_eq!((host.cpu, host.bytes), (r3, plan.ram()));
            (host.resource.as_raw() as usize, desc.Width, desc.Flags)
        })
        .unwrap();
    assert_eq!((booked, width), (resource, layout.native_arena()));
    assert_ne!(flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0, 0);
    // The CPU writes the engine's memory from R1's first byte to the tail's
    // last and reads it back.
    let r1 = r3 - layout.low() as usize;
    // SAFETY: inside the mapped heap.
    unsafe {
        for at in [r1, r3 - 8, r3 + layout.native_arena() as usize - 8] {
            (at as *mut u64).write_volatile(at as u64);
            assert_eq!((at as *const u64).read_volatile(), at as u64);
        }
        (r3 as *mut u64).write_volatile(0xC0FF_EE00);
        assert_eq!((r3 as *const u64).read_volatile(), 0xC0FF_EE00);
    }
    // A second booking of the arena is refused and leaves no entry behind.
    let live = owner.book().len();
    assert_eq!(regions::book_arena(owner, &plan).err(), Some(regions::REGISTERED));
    // The refused entry retires at the queue's next submission: run it.
    let next = FrameOrder::signal_next(&**owner.order()).expect("an empty submission");
    for _ in 0..5000 {
        if owner.order().completed() >= next {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(owner.order().completed() >= next, "the engine queue never completed");
    owner.book().collect();
    assert_eq!(owner.book().len(), live);
}
