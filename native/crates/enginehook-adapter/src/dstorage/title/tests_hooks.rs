use std::ffi::c_void;
use std::io::Write as _;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::com::{self, Guid, QueueDesc1};
use super::install::{Role, call_target, decode as decode_row, install_table};
use super::request::{self, Codec, ConsoleRequest, decode, options};
use super::hooks::*;
use crate::dstorage::*;

const ROWS: &str = include_str!("../../../sites/dstorage.toml");

// ------------------------------------------------------------ helpers

unsafe fn slot<T: Copy>(object: *mut c_void, index: usize) -> T {
    // SAFETY: a COM object of ours: vtable pointer first, `index` in range.
    unsafe { std::mem::transmute_copy(&*(*object.cast::<*const usize>()).add(index)) }
}

fn identity_resolver(path: &[u16]) -> Option<Vec<u16>> {
    Some(path.iter().copied().chain([0]).collect())
}

fn wide(path: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

type QueryFn = unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32;
type CreateQueue1Fn = unsafe extern "system" fn(*mut c_void, *const QueueDesc1, *const Guid, *mut *mut c_void) -> i32;
type OpenFileFn = unsafe extern "system" fn(*mut c_void, *const u16, *const Guid, *mut *mut c_void) -> i32;
type CreateStatusFn = unsafe extern "system" fn(*mut c_void, u32, *const u8, *const Guid, *mut *mut c_void) -> i32;
type EnqueueFn = unsafe extern "system" fn(*mut c_void, *const ConsoleRequest);
type EnqueueStatusFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u32);
type SubmitFn = unsafe extern "system" fn(*mut c_void);
type IsCompleteFn = unsafe extern "system" fn(*mut c_void, u32) -> bool;

/// Factory, one queue, one status array and `contents` opened as a file.
pub(super) struct Rig {
    queue: *mut c_void,
    pub(super) status: *mut c_void,
    pub(super) file: *mut c_void,
    _dir: tempfile::TempDir,
}

pub(super) fn rig(contents: &[u8]) -> Rig {
    set_path_resolver(identity_resolver);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.rpf");
    std::fs::File::create(&path).unwrap().write_all(contents).unwrap();
    let factory = com::factory();
    let mut queue = std::ptr::null_mut();
    let mut status = std::ptr::null_mut();
    let mut file = std::ptr::null_mut();
    let desc = QueueDesc1 { source_type: 0, capacity: 0x103F, priority: 2, name: c"fiDeviceDirectStorage".as_ptr().cast(), options: 1 };
    // SAFETY: our factory's slots with valid arguments.
    unsafe {
        assert_eq!(slot::<CreateQueue1Fn>(factory, 10)(factory, &desc, &com::QUEUE_X1, &mut queue), 0);
        assert_eq!(slot::<CreateStatusFn>(factory, 5)(factory, 1, c"fiDeviceDirectStorage".as_ptr().cast(), &com::STATUS_X, &mut status), 0);
        assert_eq!(slot::<OpenFileFn>(factory, 4)(factory, wide(&path).as_ptr(), &com::FILE_X, &mut file), 0);
    }
    assert!(!queue.is_null() && !status.is_null() && !file.is_null());
    Rig { queue, status, file, _dir: dir }
}

pub(super) fn request(file: *mut c_void, options: u64, offset: u64, source_size: u32, destination: &mut [u8]) -> ConsoleRequest {
    ConsoleRequest {
        options,
        destination: destination.as_mut_ptr(),
        page_offset: 0,
        destination_size: destination.len() as u32,
        file,
        offset,
        source_size,
        intermediate_size: 0,
        tag: 0,
        name: std::ptr::null(),
    }
}

impl Rig {
    fn enqueue(&self, request: &ConsoleRequest) {
        // SAFETY: our queue; the request lives across the call.
        as_cpu_site(|| unsafe { slot::<EnqueueFn>(self.queue, 3)(self.queue, request) });
    }
    fn close_batch(&self) {
        // SAFETY: our queue and status array.
        unsafe { slot::<EnqueueStatusFn>(self.queue, 4)(self.queue, self.status, 0) };
    }
    /// `Submit` (which returns at once), then waits until the queue's worker
    /// ran the batch: the tests read the destination afterwards.
    fn submit(&self) {
        // SAFETY: our queue.
        unsafe { slot::<SubmitFn>(self.queue, 6)(self.queue) };
        // SAFETY: our queue object, alive for the rig.
        unsafe { &*self.queue.cast::<com::Queue>() }.ran_all();
    }
    fn complete(&self) -> bool {
        // SAFETY: our status array.
        unsafe { slot::<IsCompleteFn>(self.status, 3)(self.status, 0) }
    }
}

pub(super) fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

// ------------------------------------------------------------ COM layer

#[test]
fn the_factory_answers_its_interfaces_only() {
    let factory = com::factory();
    let mut out = std::ptr::null_mut();
    // SAFETY: our factory.
    unsafe {
        assert_eq!(slot::<QueryFn>(factory, 0)(factory, &com::FACTORY_X2, &mut out), 0);
        assert_eq!(out, factory);
        assert_eq!(slot::<QueryFn>(factory, 0)(factory, &com::FILE_X, &mut out), com::E_NOINTERFACE);
        assert!(out.is_null());
    }
}

#[test]
fn the_factory_hook_hands_out_the_singleton() {
    let mut out = std::ptr::null_mut();
    assert_eq!(factory_get(&com::FACTORY_X2, &mut out), 0);
    assert_eq!(out, com::factory());
}

#[test]
fn a_plain_read_lands_and_completes_only_at_submit() {
    let contents = pattern(1 << 20);
    let rig = rig(&contents);
    let mut destination = vec![0u8; 5000];
    let req = request(rig.file, 0, 12345, 5000, &mut destination);
    rig.enqueue(&req);
    rig.close_batch();
    assert!(!rig.complete(), "IsComplete is false before the read lands");
    assert!(destination.iter().all(|&b| b == 0));
    rig.submit();
    assert!(rig.complete());
    assert_eq!(&destination[..], &contents[12345..12345 + 5000]);
}

#[test]
fn a_zlib_request_inflates_into_the_destination() {
    let raw = pattern(70_000);
    let mut packed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (packed, code) = zlib_rs::compress_slice(&mut packed, &raw, zlib_rs::DeflateConfig::default());
    assert_eq!(code, zlib_rs::ReturnCode::Ok);
    let mut file = vec![0xAAu8; 4096];
    file.extend_from_slice(packed);
    let rig = rig(&file);
    let mut destination = vec![0u8; raw.len()];
    let req = request(rig.file, options::ZLIB, 4096, packed.len() as u32, &mut destination);
    rig.enqueue(&req);
    rig.close_batch();
    rig.submit();
    assert!(rig.complete());
    assert_eq!(destination, raw);
}

#[test]
fn a_batch_wider_than_a_wave_lands_every_read() {
    let contents = pattern(1 << 20);
    let rig = rig(&contents);
    let mut destinations: Vec<Vec<u8>> = (0..150).map(|_| vec![0u8; 512]).collect();
    let requests: Vec<ConsoleRequest> = destinations
        .iter_mut()
        .enumerate()
        .map(|(i, d)| request(rig.file, 0, (i * 4096) as u64, 512, d))
        .collect();
    for req in &requests {
        rig.enqueue(req);
    }
    rig.close_batch();
    rig.submit();
    assert!(rig.complete());
    for (i, d) in destinations.iter().enumerate() {
        assert_eq!(&d[..], &contents[i * 4096..i * 4096 + 512], "read {i}");
    }
}

#[test]
fn a_status_with_no_reads_completes_at_submit() {
    let rig = rig(&[1, 2, 3]);
    rig.close_batch();
    assert!(!rig.complete());
    rig.submit();
    assert!(rig.complete());
}

#[test]
fn a_second_different_path_resolver_stops_by_name() {
    fn other(_: &[u16]) -> Option<Vec<u16>> {
        None
    }
    set_path_resolver(identity_resolver);
    set_path_resolver(identity_resolver);
    let stopped = std::panic::catch_unwind(|| set_path_resolver(other));
    assert!(stopped.is_err(), "a different resolver is never silently ignored");
}

#[test]
fn a_missing_file_is_the_os_answer_and_a_null_object() {
    set_path_resolver(identity_resolver);
    let factory = com::factory();
    let mut file = 1usize as *mut c_void;
    let path: Vec<u16> = "C:\\definitely\\not\\here.rpf\0".encode_utf16().collect();
    // SAFETY: our factory.
    let hr = unsafe { slot::<OpenFileFn>(factory, 4)(factory, path.as_ptr(), &com::FILE_X, &mut file) };
    assert!(hr < 0);
    assert!(file.is_null());
    // The failure's log line leaves the last-error value as the open set it.
    // SAFETY: trivially.
    let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
    assert_eq!(hr, (0x8007_0000 | error) as i32);
}

#[test]
fn only_our_files_are_sources() {
    let rig = rig(&[0; 16]);
    assert!(com::our_file(rig.file).is_some());
    assert!(com::our_file(rig.queue).is_none());
    assert!(com::our_file(std::ptr::null_mut()).is_none());
}

// ------------------------------------------------------------ decode

#[test]
fn request_layout_and_option_refusals() {
    let mut d = [0u8; 16];
    let base = request(std::ptr::null_mut(), 0, 0, 16, &mut d);
    assert_eq!(decode(&base).unwrap().codec, Codec::Plain);
    let with = |o: u64| decode(&ConsoleRequest { options: o, ..base });
    assert_eq!(with(options::ZLIB).unwrap().codec, Codec::Zlib);
    assert_eq!(with(3 << 1).unwrap().codec, Codec::Bcpack { bc: 3 });
    assert_eq!(with(options::ZLIB | 7 << 1).unwrap().codec, Codec::ZlibBcpack { bc: 7 });
    for mode in 8..16u64 {
        assert_eq!(with(mode << 1).unwrap_err(), request::BCPACK_MODE);
    }
    let mut odd = [0u8; 24];
    let bc1_odd = ConsoleRequest { options: 1 << 1, ..request(std::ptr::null_mut(), 0, 0, 8, &mut odd[..12]) };
    assert_eq!(decode(&bc1_odd).unwrap_err(), request::BCPACK_DESTINATION_SIZE);
    let bc7_odd = ConsoleRequest { options: 7 << 1, ..request(std::ptr::null_mut(), 0, 0, 8, &mut odd) };
    assert_eq!(decode(&bc7_odd).unwrap_err(), request::BCPACK_DESTINATION_SIZE);
    assert_eq!(decode(&ConsoleRequest { options: options::ZLIB | 1 << 1, intermediate_size: 4, ..base }).unwrap_err(), request::INTERMEDIATE_SIZE);
    for swizzle in [0x20, 0x40, 0x60, 0x80] {
        assert_eq!(with(options::ZLIB | swizzle).unwrap_err(), request::SWIZZLE_UNPORTED);
    }
    assert_eq!(with(options::PAGE_DESTINATION).unwrap_err(), request::PAGE_DESTINATION_UNPORTED);
    assert_eq!(with(1 << 22).unwrap_err(), request::BITS_22_23_UNPORTED);
    assert_eq!(with(1 << 23).unwrap_err(), request::BITS_22_23_UNPORTED);
    assert_eq!(with(1 << 40).unwrap_err(), request::RESERVED_OPTIONS);
    assert_eq!(decode(&ConsoleRequest { source_size: 8, ..base }).unwrap_err(), request::PLAIN_SIZE_MISMATCH);
    assert_eq!(decode(&ConsoleRequest { options: options::ZLIB, source_size: 8, ..base }).unwrap().source_size, 8);
    assert_eq!(decode(&ConsoleRequest { options: options::ZLIB, intermediate_size: 4, ..base }).unwrap_err(), request::INTERMEDIATE_SIZE);
    assert_eq!(decode(&ConsoleRequest { destination: std::ptr::null_mut(), ..base }).unwrap_err(), request::NULL_DESTINATION);
}

#[test]
fn the_cpu_mark_is_scoped_to_the_call_site() {
    assert!(!cpu_destination());
    as_cpu_site(|| {
        assert!(cpu_destination());
        as_cpu_site(|| assert!(cpu_destination()));
        assert!(cpu_destination());
    });
    assert!(!cpu_destination());
}

// ------------------------------------------------------------ sites

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_name_one_factory_and_ten_reads() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|e| decode_row(e).unwrap()).collect();
    let count = |role| rows.iter().filter(|r| r.role == role).count();
    let counts = (
        count(Role::Factory),
        count(Role::Cpu),
        count(Role::CpuDevice),
        count(Role::CpuHeader),
        count(Role::CpuPages),
        count(Role::Texture),
    );
    assert_eq!(counts, (1, 4, 1, 1, 1, 3));
    for row in &rows {
        assert_eq!(call_target(row.rva, row.bytes), Some(row.target_rva));
        let expected = match row.role {
            Role::Factory => 0x5f3ff80,
            Role::CpuDevice => 0x28cfa70,
            Role::CpuHeader => 0x28cedb0,
            Role::CpuPages => 0x193ff0,
            _ => 0x1941b0,
        };
        assert_eq!(row.target_rva, expected);
    }
    let texture: Vec<usize> = rows.iter().filter(|r| r.role == Role::Texture).map(|r| r.rva).collect();
    assert_eq!(texture, [0x122f1b, 0x43c4b41, 0x43c4bd8]);
}

#[test]
fn the_texture_refusal_has_its_name() {
    assert_eq!(TEXTURE_DESTINATION_UNPORTED.name(), "dstorage-texture-destination-unported");
}

#[test]
fn a_row_with_a_wrong_target_or_kind_is_refused() {
    let mut table = table();
    table.sites[1].fields.insert("target_rva".into(), enginehook_seam::sitetable::Field::Int(0x1941c0));
    assert!(decode_row(&table.sites[1]).is_err());
    let mut table = self::table();
    table.sites[1].fields.insert("destination".into(), enginehook_seam::sitetable::Field::Str("gpu".into()));
    assert!(decode_row(&table.sites[1]).is_err());
    // A device read is only a `cpu` destination; an entry is always named.
    let mut table = self::table();
    table.sites[4].fields.insert("entry".into(), enginehook_seam::sitetable::Field::Str("device-read".into()));
    assert!(decode_row(&table.sites[4]).is_err());
    let mut table = self::table();
    table.sites[4].fields.insert("entry".into(), enginehook_seam::sitetable::Field::Str("header-read".into()));
    assert!(decode_row(&table.sites[4]).is_err());
    let mut table = self::table();
    table.sites[1].fields.remove("entry");
    assert!(decode_row(&table.sites[1]).is_err());
}

struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0510_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len()) };
        }
        FakeImage { base, len }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts(self.base as *const u8, self.len) }
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn a_byte_mismatch_refuses_and_patches_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation.
    unsafe { ((image.base + 0x43c4bd8 + 3) as *mut u8).write(0x77) };
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &table.image).unwrap_err().name(), "dstorage-site-bytes");
    assert!(image.bytes() == &before[..]);
}

#[test]
fn install_redirects_every_call_and_the_audit_accepts_the_rows() {
    let table = table();
    let image = FakeImage::new(&table);
    let audit = crate::audit::run(
        "dstorage",
        &table,
        image.bytes(),
        &table.image,
        &[SEAM_FACTORY, SEAM_READ],
        crate::audit::Names {
            image: enginehook_contract::refusal::Refusal::new("i"),
            row: enginehook_contract::refusal::Refusal::new("r"),
            bytes: enginehook_contract::refusal::Refusal::new("b"),
        },
        decode_row,
        |row| (row.rva, row.bytes.len(), true),
        |_| Ok(()),
    );
    assert!(audit.accepted());
    install_table(&table, image.base, &table.image).expect("installed");
    for row in &table.sites {
        let at = row.rva.unwrap() as usize;
        let new = &image.bytes()[at..at + 5];
        assert_eq!(new[0], 0xE8);
        assert_ne!(new, &row.bytes[..]);
    }
}

// ------------------------------------------------------------ BCPack

/// The kept stream of each BC format: its packed bytes, the unpacked size and
/// the FNV-1a 64 of the unpacked bytes (enginehook-formats `bcpack/tests.rs`
/// encodes and checks them).
pub(super) fn bcpack_requests() -> Vec<(u8, Vec<u8>, usize, u64)> {
    let streams: [(u8, &str, usize, u64); 7] = include!("../../../../enginehook-formats/src/bcpack/tests/streams.rs");
    let hex = |t: &str| -> Vec<u8> { t.as_bytes().chunks_exact(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap()).collect() };
    streams.map(|(bc, packed, size, hash)| (bc, hex(packed), size, hash)).into()
}

pub(super) fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

#[test]
fn bcpack_requests_unpack_into_the_destination_blocks() {
    for (bc, packed, size, hash) in bcpack_requests() {
        let mut file = vec![0x5Au8; 512];
        file.extend_from_slice(&packed);
        let rig = rig(&file);
        let mut destination = vec![0u8; size];
        rig.enqueue(&request(rig.file, u64::from(bc) << 1, 512, packed.len() as u32, &mut destination));
        rig.close_batch();
        rig.submit();
        assert!(rig.complete(), "BC{bc}");
        assert_eq!(fnv(&destination), hash, "BC{bc}");
    }
}

#[test]
fn zlib_then_bcpack_requests_unpack_into_the_destination_blocks() {
    for (bc, packed, size, hash) in bcpack_requests() {
        let mut deflated = vec![0u8; zlib_rs::compress_bound(packed.len())];
        let (deflated, code) = zlib_rs::compress_slice(&mut deflated, &packed, zlib_rs::DeflateConfig::default());
        assert_eq!(code, zlib_rs::ReturnCode::Ok);
        let rig = rig(deflated);
        let mut destination = vec![0u8; size];
        rig.enqueue(&request(rig.file, options::ZLIB | u64::from(bc) << 1, 0, deflated.len() as u32, &mut destination));
        rig.close_batch();
        rig.submit();
        assert!(rig.complete(), "BC{bc}");
        assert_eq!(fnv(&destination), hash, "BC{bc}");
    }
}

#[test]
fn a_bcpack_stream_shorter_than_its_destination_fails_with_the_read() {
    let (bc, packed, size, _) = bcpack_requests().remove(6);
    let rig = rig(&packed);
    let mut destination = vec![0u8; size * 2];
    let read = decode(&request(rig.file, u64::from(bc) << 1, 0, packed.len() as u32, &mut destination)).unwrap();
    let command = com::Command::Read { read, file: rig.file.cast::<com::File>().cast_const() };
    let last = enginehook_contract::proof::ProofCell::default();
    let failed = super::wave::run(&[command], &last).expect_err("a short stream does not land");
    assert_eq!(failed.refusal, super::bcpack::DECODE_FAILED);
    let (failed_read, identity) = failed.read.expect("the failing read is named");
    assert_eq!(failed_read, read);
    assert_eq!(identity, com::our_file(rig.file).unwrap().identity());
}

#[test]
fn a_refused_request_names_its_fields() {
    let mut d = [0u8; 16];
    let req = ConsoleRequest { options: 9 << 1 | options::ZLIB, offset: 0x1234_5600, ..request(std::ptr::null_mut(), 0, 0, 77, &mut d) };
    let stopped = std::panic::catch_unwind(|| request::refuse_request(&req, request::BCPACK_MODE));
    let line = *stopped.expect_err("a refusal stops").downcast::<String>().unwrap();
    for field in ["dstorage-bcpack-mode-unknown", "options", "bcpack_mode", "source_offset", "0x12345600", "source_size", "77", "destination_size", "16", "title_frames"] {
        assert!(line.contains(field), "{field}: {line}");
    }
}
