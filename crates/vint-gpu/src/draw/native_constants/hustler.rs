//! Adapted from the aligned binding and copy reuse strategy in Macko's
//! Hustler AMD beta-8 (651340dc), crates/hustler-pc/src/render/recorder.rs.
//! VINT has late fills and raw SRVs. Only reuse a scheduled fill under the
//! full VINT key, or a descriptor after resolving the actual binding again.
use super::{Binding, Cache, HostList, ID3D12Resource, Key};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
use windows::core::Interface;

static EXTRA_FILLS: AtomicU64 = AtomicU64::new(0);
static EXTRA_BYTES: AtomicU64 = AtomicU64::new(0);
static REUSED: AtomicU64 = AtomicU64::new(0);
static MADE: AtomicU64 = AtomicU64::new(0);
static FALLBACK: AtomicU64 = AtomicU64::new(0);

#[inline]
pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VINT_HUSTLER_CONSTANTS").is_some_and(|s| s == "1"))
}

pub(super) fn report() {
    if enabled() {
        // The extra fills are included in the ordinary native fill totals.
        tracing::info!(
            descriptor_reused = REUSED.load(Relaxed),
            descriptor_made = MADE.load(Relaxed),
            descriptor_ineligible = FALLBACK.load(Relaxed),
            collision_fills_reused = EXTRA_FILLS.load(Relaxed),
            collision_fill_bytes = EXTRA_BYTES.load(Relaxed),
            "Hustler constant bindings"
        );
    }
}

const COUNT: usize = 128;

// Mix higher bits back in, including for regularly spaced 256-byte buffers.
fn index(x: u64) -> usize {
    (x.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - COUNT.ilog2())) as usize
}

#[derive(Default)]
pub(super) struct Extra {
    fills: Option<Box<[Option<(Key, Binding)>; COUNT]>>,
    views: Option<Box<[Option<Descriptor>; COUNT]>>,
}

impl Extra {
    // Use an independent index for displaced fills. Always validate the full
    // key, including shadow, list, read phase, copy epoch and GPU writers.
    pub(super) fn save(&mut self, key: Key, value: Binding) {
        let fills = self
            .fills
            .get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
        fills[index(key.address ^ key.size.rotate_left(16))] = Some((key, value));
    }

    pub(super) fn get(&self, key: Key) -> Option<&Binding> {
        let (old, value) =
            self.fills.as_ref()?[index(key.address ^ key.size.rotate_left(16))].as_ref()?;
        if *old != key {
            return None;
        }
        EXTRA_FILLS.fetch_add(1, Relaxed);
        EXTRA_BYTES.fetch_add(key.len, Relaxed);
        Some(value)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Span {
    recording: u64,
    heap_key: usize,
    offset: u64,
    size: u32,
}

// Retain both COM objects so even recycling a title heap address cannot
// recycle a matching identity. The list owns the slot until tables_done,
// which clears Memo before giving back the dynamic ranges.
struct Descriptor {
    span: Span,
    heap: ID3D12DescriptorHeap,
    buffer: ID3D12Resource,
    slot: u32,
}

pub(in crate::draw) struct Window<'a> {
    span: Span,
    heap: &'a ID3D12DescriptorHeap,
    buffer: &'a ID3D12Resource,
    index: usize,
}

fn eligible(offset: u64, size: u32) -> bool {
    offset.is_multiple_of(256)
        && (1..=65536).contains(&size)
        && offset
            .checked_add(u64::from(size).next_multiple_of(256))
            .is_some()
}

impl<'a> Window<'a> {
    #[inline]
    pub(in crate::draw) fn new(
        list: &HostList,
        heap_key: usize,
        heap: &'a ID3D12DescriptorHeap,
        buffer: &'a ID3D12Resource,
        offset: u64,
        size: u32,
    ) -> Option<Self> {
        if !enabled() {
            return None;
        }
        if !eligible(offset, size) {
            FALLBACK.fetch_add(1, Relaxed);
            return None;
        }
        Some(Self {
            span: Span {
                recording: list.id(),
                heap_key,
                offset,
                size,
            },
            heap,
            buffer,
            index: index(buffer.as_raw() as u64 ^ offset.rotate_left(8) ^ u64::from(size)),
        })
    }

    pub(in crate::draw) fn slot(&self, cache: &Cache) -> Option<u32> {
        let found = cache.extra.as_ref()?.views.as_ref()?[self.index].as_ref()?;
        if found.span != self.span
            || found.heap.as_raw() != self.heap.as_raw()
            || found.buffer.as_raw() != self.buffer.as_raw()
        {
            return None;
        }
        REUSED.fetch_add(1, Relaxed);
        Some(found.slot)
    }

    pub(in crate::draw) fn remember(self, cache: &mut Cache, slot: u32) {
        let extra = cache.extra.get_or_insert_with(Default::default);
        let views = extra
            .views
            .get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
        views[self.index] = Some(Descriptor {
            span: self.span,
            heap: self.heap.clone(),
            buffer: self.buffer.clone(),
            slot,
        });
        MADE.fetch_add(1, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    #[test]
    fn hustler_constants_requires_an_aligned_bounded_window() {
        assert!(eligible(0, 1));
        assert!(eligible(256, 65536));
        assert!(!eligible(0, 0));
        assert!(!eligible(16, 256));
        assert!(!eligible(256, 65537));
        assert!(!eligible(u64::MAX - 255, 1));
    }

    #[test]
    fn hustler_constants_displaced_fill_checks_the_whole_key() {
        let key = Key {
            source: Source::Root(5),
            recording: (1, 2, 3),
            generation: 4,
            address: 0x1000,
            size: 64,
            len: 256,
        };
        let mut extra = Extra::default();
        extra.save(key, Binding::Root(0x200));
        assert!(matches!(extra.get(key), Some(Binding::Root(0x200))));
        for changed in [
            Key {
                recording: (2, 2, 3),
                ..key
            },
            Key {
                recording: (1, 3, 3),
                ..key
            },
            Key {
                recording: (1, 2, 4),
                ..key
            },
            Key {
                generation: 5,
                ..key
            },
            Key {
                source: Source::Root(6),
                ..key
            },
            Key {
                source: Source::TableSubmit,
                ..key
            },
            Key { len: 512, ..key },
            Key { size: 32, ..key },
            Key {
                address: 0x1200,
                ..key
            },
        ] {
            assert!(extra.get(changed).is_none());
        }
        let close = Key {
            source: Source::TableClose,
            ..key
        };
        extra.save(close, Binding::Root(0x300));
        assert!(extra.get(key).is_none());
        assert!(
            extra
                .get(Key {
                    source: Source::TableSubmit,
                    ..key
                })
                .is_none()
        );
    }

    #[test]
    #[ignore = "requires D3D12, VINT_HUSTLER_CONSTANTS=1 and a fresh process"]
    fn hustler_constants_device_replay() {
        use crate::draw::{Constants, State, table_constants};
        use crate::queues::{GRAPHICS, allocator_kind};
        use crate::watch::{PAGE, TestWatch};
        assert!(enabled());
        let h = crate::host::host().expect("D3D12");
        let heap = crate::descriptor::host::HostHeap::new(false, 16).unwrap();
        let heap_key = std::ptr::from_ref(&heap) as usize;
        let mut state = State::default();
        // Keep the registered reservation alive until this process exits.
        let mut title = std::mem::ManuallyDrop::new(TestWatch::new(PAGE));
        let base = title.data().as_mut_ptr() as usize;
        crate::regions::reserved(base, PAGE, 0x3000, 0, 0x20004, false);
        crate::shadow::register(base, base as u64, PAGE as u64);
        let address = base as u64 + 16;
        title.data().fill(0x23);
        let list = h.new_list_for(allocator_kind(GRAPHICS)).unwrap();
        let bind = |state: &mut State, at: u64| {
            state
                .list_entry_with_const(
                    &list,
                    Some(0),
                    None,
                    Some((at, 64)),
                    &heap,
                    heap_key,
                    false,
                    0,
                    vint_shader::ResourceType::Cbv,
                    true,
                    None,
                )
                .unwrap()
                .word
        };
        let resolved = |state: &mut State| {
            let Some(Constants::At(buffer, offset)) = table_constants(
                &list,
                &heap,
                &mut state.memo,
                &mut state.local_scratch,
                address,
                64,
            ) else {
                panic!("expected a scratch window")
            };
            (buffer, offset)
        };
        let first = bind(&mut state, address);
        assert_ne!(first, heap.title_null());
        let before = resolved(&mut state);
        assert_eq!(bind(&mut state, address), first);
        // Displace the first fill without changing any of its validity keys.
        let collisions = EXTRA_FILLS.load(Relaxed);
        assert_ne!(bind(&mut state, address + 512), first);
        assert_eq!(bind(&mut state, address), first);
        assert!(EXTRA_FILLS.load(Relaxed) > collisions);
        let check =
            |key, size| Window::new(&list, key, &heap.heap, &before.0, before.1, size).unwrap();
        assert_eq!(check(heap_key, 64).slot(&state.memo.constants), Some(first));
        assert!(
            check(heap_key + 1, 64)
                .slot(&state.memo.constants)
                .is_none()
        );
        assert!(check(heap_key, 32).slot(&state.memo.constants).is_none());
        let mut recycled = check(heap_key, 64);
        recycled.span.recording += 1;
        assert!(recycled.slot(&state.memo.constants).is_none());

        let replacement = [0x67u8; 64];
        list.defer_copy(
            address as *mut u8,
            replacement.as_ptr(),
            64,
            crate::host::StepFrom::CopyRegion,
        );
        let second = bind(&mut state, address);
        assert_ne!(second, first);
        assert_eq!(bind(&mut state, address), second);
        let after = resolved(&mut state);
        assert_ne!(before, after);
        let back = h
            .read_back_buffer(crate::hostmem::Pool::ReadBack, 128)
            .unwrap();
        // SAFETY: both windows belong to this list and cover 64 bytes.
        unsafe {
            list.list
                .CopyBufferRegion(&back, 0, &before.0, before.1, 64);
            list.list.CopyBufferRegion(&back, 64, &after.0, after.1, 64);
        }
        list.close();
        title.data()[16..80].fill(0x45);
        h.execute(&[&list]);
        // SAFETY: execute has completed both copies to this readback buffer.
        unsafe {
            let mut ptr = std::ptr::null_mut();
            back.Map(0, None, Some(&mut ptr)).unwrap();
            let read = std::slice::from_raw_parts(ptr.cast::<u8>(), 128);
            assert_eq!(&read[..64], &[0x45; 64]);
            assert_eq!(&read[64..], &replacement);
            back.Unmap(0, None);
        }
        // The isolated test heap is outside the title heap registry.
        let ranges = state.dynamic.clone();
        state.tables_done();
        assert!(state.memo.constants.extra.is_none());
        for (_, start, count) in ranges {
            heap.release(start, count);
        }
        crate::shadow::unregister(base, base as u64);
    }
}
