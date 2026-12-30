//! A lowered texture made shorter (module `given_up`), on the software adapter
//! with the engine's tables in plain memory: what the exchange leaves, one test
//! for each thing that can come between, and the refusals.

use std::cell::{Cell, RefCell};

use enginehook_contract::plan::{Decode, Dst, InitialLayout, LoadLane, Purpose, TextureFlags, TextureShape};
use enginehook_contract::proof::{DIRECT_ROUTE, Proof};
use enginehook_contract::texture::Swizzle;
use enginehook_core::resources::{Content, QueueUse};
use enginehook_d3d12::console::queue::{FrameOrder, RetireClocks};
use enginehook_d3d12::descriptor::heaps;
use enginehook_d3d12::descriptor::view_word::WordTable;
use enginehook_d3d12::resource::loads::Disk;
use enginehook_d3d12::resource::upload::Region;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::*;
use crate::dstorage::textures::residency::{book_chain, evict, retire};
use crate::texture::tests_native::Fixture;

const MIPS: u32 = 9;
const STREAMS: u32 = 3;
const ASSET: Content = Content(7);

/// 256x256, 4 bytes a texel: 341 KiB whole, a quarter of it from mip 1 on.
fn plan() -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 256, height: 256, depth_or_array: 1, mips: MIPS as u16, samples: 1 },
        format: 28,
        flags: TextureFlags::default(),
        purpose: Purpose::GpuOnly,
        decode: Decode::Detile { swizzle: Swizzle::SW_4KB_S },
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    }
}

thread_local! {
    /// The page locks held now, and every one ever taken.
    static HELD: Cell<usize> = const { Cell::new(0) };
    static TAKEN: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    /// Textures handed to the engine's deferred release.
    static DEFERRED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

extern "system" fn acquire(lock: usize) {
    HELD.set(HELD.get() + 1);
    TAKEN.with(|t| t.borrow_mut().push(lock));
}

extern "system" fn let_go(lock: usize) {
    TAKEN.with(|t| assert_eq!(t.borrow().last(), Some(&lock)));
    HELD.set(HELD.get() - 1);
}

extern "system" fn replace(rec: *mut u8, replacement: usize) {
    assert_eq!((replacement, HELD.get()), (0, 0), "outside the page's lock");
    // SAFETY: the record of the call, writable through `+0x28`.
    unsafe {
        let at = rec.add(off::RESOURCE).cast::<usize>();
        DEFERRED.with(|d| d.borrow_mut().push(at.read_unaligned()));
        at.write_unaligned(0);
        rec.add(8).cast::<u32>().write_unaligned(0);
    }
}

fn deferred() -> Vec<usize> {
    DEFERRED.with(|d| std::mem::take(&mut *d.borrow_mut()))
}

/// A texture record with its view object, and the slot that names it.
struct Record {
    words: Box<[u64; 10]>,
    _view: Box<[usize; 4]>,
}

const SLOTS: usize = 48;

/// The engine's tables: slots, records, page locks, and a heap for the views.
struct Engine {
    slots: Box<[u128; SLOTS]>,
    table: Box<usize>,
    locks: Box<[u64; 256]>,
    views: ID3D12DescriptorHeap,
    f: Fixture,
}

impl Engine {
    fn new() -> Self {
        let f = Fixture::new();
        let device = f.owner.backend().device();
        let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: SLOTS as u32, ..Default::default() };
        // SAFETY: a valid heap description on a live device.
        let (views, start, increment): (ID3D12DescriptorHeap, _, _) = unsafe {
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&desc).unwrap();
            let start = views.GetCPUDescriptorHandleForHeapStart().ptr;
            (views, start, device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV))
        };
        let words = WordTable::NONE;
        heaps::register(heaps::HeapRange { cpu_start: start, count: SLOTS as u32, increment, heap_type: 0, gpu_start: None, words }).unwrap();
        let slots = Box::new([0u128; SLOTS]);
        let table = Box::new(slots.as_ptr() as usize);
        Self { slots, table, locks: Box::new([0; 256]), views, f }
    }

    fn owner(&self) -> &DeviceOwner {
        &self.f.owner
    }

    fn facts(&self) -> Facts {
        Facts {
            layout_table: 0,
            slot_table: &*self.table as *const usize as usize,
            pending_head: 0,
            done_head: 0,
            done_tail: 0,
            release: 0,
            batch_seq: 0,
            file_offset: 0,
            stream_source: 0,
            texture_update: 0,
            slot_construct: 0,
            submit: 0,
            descriptor_init: 0,
            resource_replace: replace as *const () as usize,
            page_locks: self.locks.as_ptr() as usize,
            lock_acquire: acquire as *const () as usize,
            lock_release: let_go as *const () as usize,
        }
    }

    fn byte(&mut self, slot: usize, at: usize, value: u8) {
        self.slots[slot] = self.slots[slot] & !(0xFF << (8 * at)) | u128::from(value) << (8 * at);
    }

    /// The slot names state `state`, with nothing on its way.
    fn state(&mut self, slot: usize, state: u8) {
        self.byte(slot, field::STAGED, state);
        self.byte(slot, field::CLAMP, state);
    }

    /// Slot `slot` with a record on the texture `raw`, at `state`.
    fn slot(&mut self, slot: usize, raw: usize, state: u8) -> Record {
        let increment = {
            // SAFETY: a live device.
            unsafe { self.owner().backend().device().GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize }
        };
        // SAFETY: a live heap.
        let start = unsafe { self.views.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let view = Box::new([0, 0, 0, start + slot * increment]);
        let mut words = Box::new([0u64; 10]);
        let rec = words.as_mut_ptr().cast::<u8>();
        // SAFETY: 0x50 writable bytes.
        unsafe {
            rec.add(8).cast::<u32>().write(0x155);
            rec.add(off::RESOURCE).cast::<usize>().write(raw);
            rec.add(0x28).cast::<usize>().write(view.as_ptr() as usize);
            rec.add(off::DEPTH_OR_ARRAY).cast::<u16>().write(1);
            rec.add(off::KIND).write(1);
            rec.add(off::FORMAT).write(28);
            rec.add(off::MIPS).write(MIPS as u8);
        }
        self.slots[slot] = rec as usize as u128;
        self.state(slot, state);
        Record { words, _view: view }
    }

    /// A texture with every level written, named by slot `slot` and lowered to
    /// `state`: its largest levels are given up.
    fn lowered(&mut self, slot: usize, state: u8) -> (Record, Current) {
        let (key, raw) = book_chain(self.owner(), &plan(), 0).unwrap();
        let size = enginehook_d3d12::texture::console_layout(&plan()).unwrap().size as usize;
        let mut seed = 0x9E37_79B9u32 ^ slot as u32;
        let bytes: Vec<u8> = (0..size)
            .map(|_| {
                seed = seed.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
                (seed >> 24) as u8
            })
            .collect();
        let fence = self.owner().book().upload(key, &bytes, Dst::Texture { first: 0, count: MIPS, top: 0 }).unwrap();
        self.texture(key, |t| {
            t.resident().name(ASSET);
            t.resident().mark(tail_mask(0, MIPS), Proof::copy(fence));
        });
        let record = self.slot(slot, raw, state);
        let now = Current { raw, key, top: 0 };
        self.list(slot, &record, now, state);
        (record, now)
    }

    fn list(&self, slot: usize, record: &Record, now: Current, state: u8) {
        list(self.owner(), place(slot, record), now, &plan(), 1, STREAMS - u32::from(state));
    }

    fn texture<R>(&self, key: Key, f: impl FnOnce(&enginehook_d3d12::texture::HostTexture) -> R) -> R {
        let read = |host: &HostResource| match host {
            HostResource::Texture(t) => f(t),
            _ => panic!("a texture"),
        };
        self.owner().book().with(key, |host, _| read(host)).unwrap()
    }

    /// Everything over a bound of nothing is chosen and made shorter.
    fn shrink(&self) -> Vec<(Shrink, Replacement)> {
        self.owner().book().bound_retained(0).unwrap();
        while make_some(self.owner()) {}
        self.owner().book().made_shrinks(SLOTS)
    }

    /// One block's exchanges.
    fn exchange(&self) -> Result<usize, &'static str> {
        // SAFETY: the tables above; one thread.
        let answer = unsafe { exchange_made(&self.facts(), self.owner()) }.map_err(|(_, why)| why.name());
        assert_eq!(HELD.get(), 0, "every page lock was given back");
        answer
    }

    fn copies_done(&self) {
        let uploader = self.owner().backend().uploader();
        let last = uploader.flush().unwrap();
        for route in [0, DIRECT_ROUTE] {
            uploader.wait_copy(last | route, 5000).unwrap();
        }
    }

    /// The engine's final release of `raw`: the seam's half and its reference.
    fn release(&self, raw: usize) {
        let key = self.owner().keys().remove(raw).expect("a texture the engine holds");
        retire(self.owner(), key).unwrap();
        // SAFETY: the engine reference `book_chain` gave.
        drop(unsafe { ID3D12Resource::from_raw(raw as *mut _) });
    }

    /// Entries the book still holds after what can be destroyed was, with the
    /// engine's queue past every list that could name what it released.
    fn alive(&self) -> usize {
        let order = self.owner().order();
        let last = FrameOrder::signal_next(&**order).expect("an empty submission");
        for _ in 0..5000 {
            if order.completed() >= last {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(order.completed() >= last, "the engine's queue does not wait for a copy it does not read");
        self.owner().book().collect();
        self.owner().book().len()
    }

    /// Every byte of the levels `want..` of the chain that `raw` holds from `top`.
    fn read(&self, raw: usize, top: u32, want: u32) -> Vec<Vec<u8>> {
        (want..MIPS).map(|mip| read_level(self.owner().backend().device(), raw, mip - top)).collect()
    }
}

fn place(slot: usize, record: &Record) -> Place {
    // The page record is never read: any address.
    Place { slot: slot as u16, record: record.words.as_ptr() as usize, page: 0x7_0000 + 8 * slot, streams: STREAMS }
}

fn named(record: &Record) -> usize {
    record.words[off::RESOURCE / 8] as usize
}

/// The rows of subresource `sub` of `raw`, copied to a readback buffer.
fn read_level(device: &ID3D12Device, raw: usize, sub: u32) -> Vec<u8> {
    let raw = raw as *mut std::ffi::c_void;
    // SAFETY: a live texture of the test, only read; every object below lives
    // until its queue is done.
    unsafe {
        let texture = ID3D12Resource::from_raw_borrowed(&raw).unwrap();
        let desc = texture.GetDesc();
        let (mut foot, mut rows, mut row, mut total) = (D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(), 0u32, 0u64, 0u64);
        device.GetCopyableFootprints(&desc, sub, 1, 0, Some(&mut foot), Some(&mut rows), Some(&mut row), Some(&mut total));
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: total,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut out: Option<ID3D12Resource> = None;
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &buffer, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut out).unwrap();
        let out = out.unwrap();
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_COPY, ..Default::default() }).unwrap();
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY).unwrap();
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None).unwrap();
        let mut from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(texture.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
        };
        let mut to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(out.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: foot },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        // No event: the call returns when the fence is there.
        fence.SetEventOnCompletion(1, Default::default()).unwrap();
        std::mem::ManuallyDrop::drop(&mut from.pResource);
        std::mem::ManuallyDrop::drop(&mut to.pResource);
        let mut mapped = std::ptr::null_mut();
        out.Map(0, None, Some(&mut mapped)).unwrap();
        let pitch = foot.Footprint.RowPitch as usize;
        let bytes = (0..rows as usize)
            .flat_map(|y| std::slice::from_raw_parts(mapped.cast::<u8>().add(y * pitch), row as usize).to_vec())
            .collect();
        out.Unmap(0, None);
        bytes
    }
}

/// A load that lands when the test says so: copies that read its texture wait.
struct Landing(ID3D12Fence);

impl Landing {
    /// A load into `now` that has not landed.
    fn into(e: &Engine, now: Current) -> Self {
        // SAFETY: a live device.
        let landing = Self(unsafe { e.owner().backend().device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap());
        let uploads = e.owner().backend().uploader().timeline();
        uploads.bind_disks(LoadLane::ALL.map(|_| Disk::of_test(landing.0.clone()))).unwrap();
        let raw = now.raw as *mut std::ffi::c_void;
        // SAFETY: the live texture of `now`.
        let texture = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.unwrap();
        uploads.loading(LoadLane::Textures, 1, texture, Region::WHOLE);
        landing
    }

    fn lands(&self) {
        // SAFETY: a live fence, signalled once.
        unsafe { self.0.Signal(1) }.unwrap();
    }
}

#[test]
fn the_slot_ends_with_a_shorter_texture_of_the_same_levels() {
    let mut e = Engine::new();
    let (record, old) = e.lowered(3, 2);
    e.copies_done();
    let before = e.read(old.raw, 0, 1);
    assert!(before[0].iter().any(|&b| b != before[0][0]), "the levels hold something");
    assert_eq!(named(&record), old.raw, "a lowering changes nothing in the record");
    let made = e.shrink();
    assert_eq!(made.len(), 1);
    let new = made[0].1;
    assert_eq!(named(&record), old.raw, "the worker does not touch the engine's record");
    e.copies_done();
    assert_eq!(e.exchange(), Ok(1));
    assert_eq!(named(&record), new.raw);
    assert_eq!(e.read(new.raw, 1, 1), before, "every byte of the levels the slot names");
    assert!(card_bytes(e.owner(), new.key) < card_bytes(e.owner(), old.key));
    assert_eq!(TAKEN.with(|t| t.borrow().clone()), [e.locks.as_ptr() as usize + 4 * (place(3, &record).page & 0x1F8)]);
    assert_eq!(e.owner().book().given_up_len(), (0, 0));
    // The longer one goes the way of a replaced texture, and is not kept.
    assert_eq!(deferred(), [old.raw]);
    e.owner().book().bound_retained(1 << 30).unwrap();
    e.release(old.raw);
    assert_eq!(e.owner().book().retained_len(), 0, "its successor holds all of it");
    // The shorter one holds the same asset: dropped, it answers its next ask.
    e.release(new.raw);
    assert_eq!(e.owner().book().retained_len(), 1);
    e.owner().book().bound_retained(0).unwrap();
}

/// The load of the levels has not landed: the copy stays on the CPU behind it,
/// the exchange waits for the copy, and no thread for either.
#[test]
fn an_exchange_waits_for_its_copy_without_holding_the_block() {
    let mut e = Engine::new();
    let (record, old) = e.lowered(0, 2);
    let landing = Landing::into(&e, old);
    let new = e.shrink()[0].1;
    assert_eq!((e.exchange(), named(&record)), (Ok(0), old.raw));
    assert!(TAKEN.with(|t| t.borrow().is_empty()), "no lock for what is not ready");
    assert_eq!(e.owner().book().made_len(), 1, "it stays for the next block");
    landing.lands();
    e.copies_done();
    assert_eq!((e.exchange(), named(&record)), (Ok(1), new.raw));
    e.release(old.raw);
    e.release(new.raw);
}

/// Raised while the copy runs: the slot still names the longer texture with
/// every level, and what was made goes back.
#[test]
fn a_raise_ends_the_shrink_and_reads_nothing() {
    let mut e = Engine::new();
    let (record, old) = e.lowered(0, 2);
    let landing = Landing::into(&e, old);
    let new = e.shrink()[0].1;
    take_back(e.owner(), old.key, Change::Raised);
    let target = residency::target(e.owner(), Some(old), &plan(), 1, 0, Some(ASSET)).unwrap();
    assert_eq!(target, residency::Target::Keep(old));
    assert!(residency::resident(e.owner(), old.key, tail_mask(0, MIPS)).unwrap().is_some(), "no level is read again");
    assert_eq!(e.owner().keys().get(new.raw), None, "the shorter one was given back");
    assert_eq!((e.exchange(), named(&record)), (Ok(0), old.raw));
    landing.lands();
    e.copies_done();
    assert_eq!(e.alive(), 1, "the longer one only");
    e.release(old.raw);
}

/// Raised in part, or lowered further: a new filing for the levels of now, and
/// the copy made for the levels of then does not reach the slot.
#[test]
fn another_change_of_the_levels_starts_over() {
    for state in [1u8, 2] {
        let mut e = Engine::new();
        let (record, old) = e.lowered(0, 3 - state);
        let stale = e.shrink()[0].1;
        e.copies_done();
        e.list(0, &record, old, state);
        e.state(0, state);
        assert_eq!((e.exchange(), named(&record)), (Ok(0), old.raw));
        assert_eq!(e.owner().keys().get(stale.raw), None);
        let new = e.shrink()[0].1;
        e.copies_done();
        assert_eq!((e.exchange(), named(&record)), (Ok(1), new.raw));
        assert_eq!(e.texture(new.key, |t| t.desc().MipLevels), MIPS as u16 - (STREAMS as u16 - u16::from(state)));
        e.release(old.raw);
        e.release(new.raw);
    }
}

/// Evicted while the copy runs: the longer texture is dropped content, and
/// whoever lets go of it, the copy that reads it is waited for.
#[test]
fn an_evicted_texture_outlives_the_copy_that_reads_it() {
    let mut e = Engine::new();
    let (record, old) = e.lowered(0, 2);
    let landing = Landing::into(&e, old);
    let new = e.shrink()[0].1;
    let slot = e.slots.as_mut_ptr().cast();
    // SAFETY: the engine tables of the test.
    unsafe { evict(e.owner(), replace, slot) }.unwrap();
    assert_eq!((named(&record), deferred()), (0, vec![old.raw]));
    assert_eq!(e.owner().keys().get(new.raw), None);
    assert_eq!(e.exchange(), Ok(0));
    // The engine's last release, with no room to keep it: nothing but the copy
    // holds the two.
    e.release(old.raw);
    assert_eq!(e.owner().book().retained_len(), 0);
    for _ in 0..3 {
        assert_eq!(e.alive(), 2, "the copy has not run");
    }
    landing.lands();
    e.copies_done();
    assert_eq!(e.alive(), 0);
}

#[test]
fn a_change_flushed_before_the_block_keeps_the_exchange_back() {
    let mut e = Engine::new();
    for pending in [field::PENDING_UP, field::PENDING_DOWN] {
        let (record, old) = e.lowered(0, 2);
        let new = e.shrink()[0].1;
        e.copies_done();
        e.byte(0, pending, 1);
        assert_eq!((e.exchange(), named(&record)), (Ok(0), old.raw));
        assert_eq!(e.owner().book().made_len(), 1);
        e.byte(0, pending, 0);
        assert_eq!((e.exchange(), named(&record)), (Ok(1), new.raw));
        e.release(old.raw);
        e.release(new.raw);
    }
}

/// The slot's last release is no block entry: slot without a record, slot made
/// again for another one, or a record with another texture.
#[test]
fn a_slot_released_meanwhile_is_left_alone() {
    let mut e = Engine::new();
    let other = Box::new([0u64; 10]);
    for case in 0..3 {
        let (mut record, old) = e.lowered(0, 2);
        let new = e.shrink()[0].1;
        e.copies_done();
        let (slot, texture) = match case {
            0 => (0, old.raw),
            1 => (other.as_ptr() as usize, old.raw),
            _ => (record.words.as_ptr() as usize, 0x1234_5670),
        };
        e.slots[0] = e.slots[0] >> 64 << 64 | slot as u128;
        record.words[off::RESOURCE / 8] = texture as u64;
        assert_eq!(e.exchange(), Ok(0), "case {case}");
        assert_eq!(named(&record), texture, "the record is not written");
        assert!(other.iter().all(|&word| word == 0));
        assert_eq!((e.owner().keys().get(new.raw), e.owner().book().given_up_len()), (None, (0, 0)));
        assert!(deferred().is_empty());
        e.release(old.raw);
    }
}

#[test]
fn a_texture_released_with_its_record_takes_the_shrink_along() {
    let mut e = Engine::new();
    let (_record, old) = e.lowered(0, 2);
    let new = e.shrink()[0].1;
    e.release(old.raw);
    assert_eq!((e.owner().keys().get(new.raw), e.owner().book().made_len()), (None, 0));
    e.copies_done();
    assert_eq!(e.alive(), 0);
    assert_eq!(e.exchange(), Ok(0));
}

/// The engine let go of the texture between the choice and its worker.
#[test]
fn a_worker_that_comes_too_late_makes_nothing() {
    let mut e = Engine::new();
    let (_record, old) = e.lowered(0, 2);
    e.owner().book().bound_retained(0).unwrap();
    // The book's half alone: the filing still stands when the worker looks.
    e.owner().book().release(old.key, QueueUse::NONE).unwrap();
    while make_some(e.owner()) {}
    assert_eq!((e.owner().book().made_len(), e.owner().book().given_up_len()), (0, (0, 0)));
    e.owner().keys().remove(old.raw);
    // SAFETY: the engine reference `book_chain` gave.
    drop(unsafe { ID3D12Resource::from_raw(old.raw as *mut _) });
    e.copies_done();
    assert_eq!(e.alive(), 0, "nothing was left behind");
}

#[test]
fn a_key_map_that_names_another_texture_is_refused() {
    let mut e = Engine::new();
    let (record, old) = e.lowered(0, 2);
    e.shrink();
    e.copies_done();
    e.owner().keys().remove(old.raw);
    assert_eq!(e.exchange(), Err("texture-residency-shrink-key"));
    assert_eq!(named(&record), old.raw);
}

#[test]
fn a_view_above_the_shorter_texture_is_refused() {
    let mut e = Engine::new();
    let (record, old) = e.lowered(0, 2);
    e.shrink();
    e.copies_done();
    // The slot names every level and nothing said so.
    e.state(0, 3);
    assert_eq!(e.exchange(), Err("texture-residency-shrink-levels"));
    assert_eq!(named(&record), old.raw);
}

#[test]
fn a_record_on_the_console_address_arm_is_refused() {
    let mut e = Engine::new();
    let (mut record, old) = e.lowered(0, 2);
    e.shrink();
    e.copies_done();
    record.words[2] |= 4;
    assert_eq!(e.exchange(), Err("texture-residency-shrink-owned"));
    assert_eq!((named(&record), deferred()), (old.raw, vec![]));
}

/// After a cut hundreds are ready at once: a block takes its share, oldest first.
#[test]
fn a_block_exchanges_no_more_than_its_share() {
    let mut e = Engine::new();
    let all: Vec<(Record, Current)> = (0..EXCHANGES + 3).map(|slot| e.lowered(slot, 2)).collect();
    assert_eq!(e.shrink().len(), EXCHANGES + 3);
    e.copies_done();
    assert_eq!(e.exchange(), Ok(EXCHANGES));
    let still = |all: &[(Record, Current)]| all.iter().filter(|(record, old)| named(record) == old.raw).count();
    assert_eq!((still(&all), still(&all[..EXCHANGES])), (3, 0));
    assert_eq!(e.exchange(), Ok(3));
    assert_eq!(e.exchange(), Ok(0));
    for (record, old) in &all {
        e.release(old.raw);
        e.release(named(record));
    }
}

#[path = "tests_overtaken.rs"]
mod overtaken;
