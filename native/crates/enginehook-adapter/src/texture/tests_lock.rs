//! The texture lock and the native unlock on a real device owner and fake
//! engine records in plain memory. No title is involved.

use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::QueueUse;
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::texture::cpu::CpuSide;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::lock::{Unlocked, console_rows, unlock};
use super::native::create;
use super::record::{Record, TAG_TEXTURE, off};
use crate::buffer::record::lock_off;
use crate::device::DeviceOwner;
use crate::device::tests_host::TestHost as Fixture;

/// A 0x50-byte R32_FLOAT 2D texture record, alloc class `class`.
fn record(w: u16, h: u16, mips: u8, bind: u16, class: u16) -> Vec<u64> {
    let mut words = vec![0u64; 10];
    let b = words.as_mut_ptr().cast::<u8>();
    // SAFETY: 0x50 writable bytes.
    unsafe {
        b.add(off::BIND).cast::<u16>().write_unaligned(bind);
        b.add(off::FLAGS).cast::<u16>().write_unaligned((TAG_TEXTURE << 7) | (class << 3));
        b.add(off::WIDTH).cast::<u16>().write_unaligned(w);
        b.add(off::HEIGHT).cast::<u16>().write_unaligned(h);
        b.add(off::DEPTH_OR_ARRAY).cast::<u16>().write_unaligned(1);
        b.add(off::KIND).write(1);
        b.add(off::FORMAT).write(41);
        b.add(off::MIPS).write(mips);
    }
    words
}

/// A lock record over `rec`: `+0x38` subresource, outputs poisoned.
fn lockrec(rec: &[u64], sub: u32) -> Vec<u64> {
    let mut words = vec![0u64; 8];
    words[0] = 0xAAAA;
    words[1] = 0xBBBB_BBBB_BBBB_BBBB;
    words[2] = 0xCCCC;
    words[lock_off::RECORD / 8] = rec.as_ptr() as u64;
    words[lock_off::OFFSET / 8] = u64::from(sub) | (2 << 32);
    words
}

fn do_create(owner: &DeviceOwner, rec: &mut [u64]) -> Result<(), Refusal> {
    // SAFETY: 0x50 writable bytes, no request.
    unsafe { create(owner, rec.as_mut_ptr().cast(), std::ptr::null()) }
}

fn do_lock(owner: &DeviceOwner, lr: &mut [u64]) -> Result<(), Refusal> {
    // SAFETY: a 0x40-byte lock record over a live 0x50-byte record.
    unsafe { crate::buffer::native::lock(owner, lr.as_mut_ptr().cast()) }.map(|locked| {
        assert_eq!(locked, super::lock::Locked::Answered);
    })
}

fn do_unlock(owner: &DeviceOwner, lr: &[u64]) -> Result<Unlocked, Refusal> {
    // SAFETY: as above.
    unsafe { unlock(owner, lr.as_ptr().cast()) }
}

fn drop_engine_reference(rec: &[u64]) {
    // SAFETY: `+0x20` holds the one reference `create` gave the engine.
    drop(unsafe { ID3D12Resource::from_raw(rec[off::RESOURCE / 8] as *mut _) });
}

fn wait<F: Fn() -> bool>(what: &str, done: F) {
    for _ in 0..5000 {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("{what} never completed");
}

fn name<T: std::fmt::Debug>(r: Result<T, Refusal>) -> &'static str {
    r.unwrap_err().name()
}

#[test]
fn the_console_rows_follow_the_engine_chain_rule() {
    // SAFETY: 0x50 readable bytes.
    let r = unsafe { Record::read(record(64, 1, 2, 0x100, 2).as_ptr().cast()) };
    assert_eq!(console_rows(&r, 4, 0), Some((0, 256)));
    assert_eq!(console_rows(&r, 4, 1), Some((256, 256)), "mip 1 right after mip 0, no 512 alignment");
    // SAFETY: as above.
    let r = unsafe { Record::read(record(100, 3, 2, 0x100, 2).as_ptr().cast()) };
    assert_eq!(console_rows(&r, 4, 0), Some((0, 512)), "400 bytes -> 512");
    assert_eq!(console_rows(&r, 4, 1), Some((1536, 256)), "h >> 1 = 1 row of 200 bytes");
}

#[test]
fn a_holder_write_is_locked_in_d3d12_rows_and_ends_in_one_copy() {
    let f = Fixture::new();
    // The R32_FLOAT holder: bind 8, class 1.
    let mut rec = record(128, 72, 3, 0x08, 1);
    do_create(&f.owner, &mut rec).expect("created");
    let key = f.owner.keys().get(rec[off::RESOURCE / 8] as usize).unwrap();
    let mut lr = lockrec(&rec, 1);
    do_lock(&f.owner, &mut lr).expect("locked");
    let pitch = lr[1] as u32;
    assert_eq!(pitch % 256, 0, "the D3D12 pitch at +0x08");
    assert!(pitch >= 64 * 4);
    assert_eq!(lr[2], 0, "nothing for the engine to unmap");
    assert_ne!(lr[0], 0xAAAA);
    // SAFETY: the locked rows: 36 rows of `pitch` bytes.
    unsafe { std::ptr::write_bytes(lr[0] as *mut u8, 0x3F, 36 * pitch as usize) };
    let mut again = lockrec(&rec, 1);
    assert_eq!(name(do_lock(&f.owner, &mut again)), "texture-cpu-write-relocked");
    assert_eq!(again[0], 0xAAAA, "a refusal writes nothing");
    let Ok(Unlocked::Committed(value)) = do_unlock(&f.owner, &lr) else { panic!("committed") };
    assert!(value > 0);
    assert_eq!(name(do_unlock(&f.owner, &lr)), "texture-cpu-write-not-locked");
    wait("the copy fence", || f.owner.book().ready(key).unwrap());
    drop_engine_reference(&rec);
}

#[test]
fn unlocks_of_other_locks_end_nothing_or_stop_by_name() {
    let f = Fixture::new();
    let mut gpu = record(64, 64, 1, 0x08, 0);
    do_create(&f.owner, &mut gpu).unwrap();
    let mut lr = lockrec(&gpu, 0);
    assert_eq!(name(do_lock(&f.owner, &mut lr)), "lock-on-gpu-only");
    lr[2] = 0;
    assert_eq!(name(do_unlock(&f.owner, &lr)), "lock-on-gpu-only");
    // A buffer lock answer: `+0x10 = 0` on a non-texture record.
    let buffer = vec![0u64; 10];
    let mut answered = lockrec(&buffer, 0);
    answered[2] = 0;
    assert_eq!(do_unlock(&f.owner, &answered), Ok(Unlocked::Nothing));
    let mut foreign = lockrec(&buffer, 0);
    foreign[2] = 0x1234;
    assert_eq!(name(do_unlock(&f.owner, &foreign)), "unlock-foreign-lock");
    drop_engine_reference(&gpu);
}

#[test]
fn a_readback_lock_waits_for_nothing_and_answers_only_the_console_layout() {
    let f = Fixture::new();
    // Arm B class 2: 64x1 R32_FLOAT, 2 mips.
    let mut rec = record(64, 1, 2, 0x100, 2);
    do_create(&f.owner, &mut rec).expect("created");
    let key = f.owner.keys().get(rec[off::RESOURCE / 8] as usize).unwrap();
    let mut lr = lockrec(&rec, 0);
    assert_eq!(name(do_lock(&f.owner, &mut lr)), "readback-no-producer");
    // The copy decision books a submission no queue completed yet.
    let mark = |values: QueueUse| {
        f.owner
            .book()
            .with(key, |host, _| match host {
                HostResource::Texture(t) => match t.cpu() {
                    CpuSide::Readback(r) => r.mark_produced(values),
                    _ => panic!("a readback side"),
                },
                _ => panic!("a texture host"),
            })
            .unwrap()
    };
    mark(QueueUse::direct(u64::MAX - 1));
    assert_eq!(name(do_lock(&f.owner, &mut lr)), "readback-not-ready");
    assert_eq!(lr[0], 0xAAAA, "no stale bytes handed out");
    drop_engine_reference(&rec);
    let mut rec = record(64, 1, 2, 0x100, 2);
    do_create(&f.owner, &mut rec).unwrap();
    let key2 = f.owner.keys().get(rec[off::RESOURCE / 8] as usize).unwrap();
    f.owner
        .book()
        .with(key2, |host, _| match host {
            HostResource::Texture(t) => match t.cpu() {
                CpuSide::Readback(r) => r.mark_produced(QueueUse::NONE),
                _ => panic!(),
            },
            _ => panic!(),
        })
        .unwrap();
    let mut lr = lockrec(&rec, 0);
    do_lock(&f.owner, &mut lr).expect("subresource 0 sits where the reader expects it");
    assert_eq!(lr[1] as u32, 256);
    let mut mip1 = lockrec(&rec, 1);
    assert_eq!(name(do_lock(&f.owner, &mut mip1)), "texture-readback-layout-unported", "host 512, console 256");
    assert_eq!(do_unlock(&f.owner, &lr), Ok(Unlocked::Nothing), "a read ends nothing");
    drop_engine_reference(&rec);
}

#[test]
fn the_unlock_row_is_one_whole_entry_window() {
    use enginehook_seam::sitetable::SiteTable;
    let table = SiteTable::parse(super::lock_install::ROWS).unwrap();
    assert_eq!(table.sites.len(), 1);
    let row = super::lock_install::decode(&table.sites[0]).unwrap();
    assert_eq!(row.rva, 0x4e8abe0);
    // `mov r8,rcx; mov rcx,[rcx+10h]`: the jump's five bytes plus two traps.
    assert_eq!(row.bytes, &[0x49, 0x89, 0xC8, 0x48, 0x8B, 0x49, 0x10]);
}

/// The light grid's writer strides by 256-byte rows and 32-row slices: the
/// host footprint of R32_UINT 32x32x36 has exactly that layout; any other is
/// refused before the writer gets the pointer.
#[test]
fn a_cpu_written_volume_needs_the_console_linear_rows() {
    use enginehook_d3d12::texture::cpu::Rows;
    use super::lock::volume_rows_ok;
    let mut r = super::record::Record::parse(&[0u8; super::record::RECORD_READ_LEN]).unwrap();
    (r.kind, r.format, r.width, r.height, r.depth_or_array, r.mips) = (3, 42, 32, 32, 36, 1);
    let rows = |row_pitch: u32, slice_pitch: u64| Rows { ptr: 0x1000, offset: 0, row_pitch, slice_pitch, size: slice_pitch * 36 };
    assert_eq!(volume_rows_ok(&r, &rows(256, 8192)), Ok(()));
    assert_eq!(volume_rows_ok(&r, &rows(512, 16384)).unwrap_err().name(), "texture-cpu-write-layout-unported");
    assert_eq!(volume_rows_ok(&r, &rows(256, 16384)).unwrap_err().name(), "texture-cpu-write-layout-unported");
    r.kind = 1;
    assert_eq!(volume_rows_ok(&r, &rows(512, 16384)), Ok(()), "2D writers stride by the answered pitch");
}
