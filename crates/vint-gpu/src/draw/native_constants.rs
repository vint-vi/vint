//! Share a scheduled CPU fill, never an image of title memory from an earlier
//! draw. The first read is still performed at close (transient tables) or at
//! submission. The list owns the scratch allocation until its GPU work retires.
use super::{HostList, ID3D12Resource};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

pub(super) mod hustler;

static ROOT: AtomicU64 = AtomicU64::new(0);
static TABLE: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static FILLED: AtomicU64 = AtomicU64::new(0);
static FALLBACK: AtomicU64 = AtomicU64::new(0);

#[inline]
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        hustler::enabled()
            || (cfg!(test) && std::env::var_os("VINT_NATIVE_CONSTANTS").is_some_and(|s| s == "1"))
    })
}

pub(crate) fn report() {
    if enabled() {
        tracing::info!(
            root_reused = ROOT.load(Relaxed),
            table_reused = TABLE.load(Relaxed),
            saved_fill_bytes = BYTES.load(Relaxed),
            recorded = FILLED.load(Relaxed),
            fallback = FALLBACK.load(Relaxed),
            "native constant scratch fills"
        );
    }
    hustler::report();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Root(u64), // Shadow serial, distinct even at the same title address.
    TableClose,
    TableSubmit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Key {
    recording: (u64, u64, usize),
    generation: u64,
    source: Source,
    address: u64,
    size: u64,
    len: u64,
}

fn key(
    list: &HostList,
    address: u64,
    size: u64,
    len: u64,
    root: Option<&crate::shadow::Shadow>,
) -> Option<Key> {
    let at = address as usize;
    let bytes = len as usize;
    let generation = crate::descriptor::stage::seq();
    // A piece can redirect defer_fill to a separate system copy. Card
    // constants and reads ordered against GPU writers keep their own paths.
    let eligible = len != 0
        && len <= 65536
        && address.checked_add(len).is_some()
        && !crate::pieces::holds(address, len)
        && !crate::regions::touches_owned(at, bytes)
        && !crate::host::flights_write(at, at + bytes);
    let source = match root {
        Some(s)
            if eligible
                && !s.owned()
                && !s.is_window()
                && !s.writes_pending()
                && (s.fed() || s.uploaded() || crate::regions::in_committed_heap(at, bytes)) =>
        {
            Source::Root(s.id())
        }
        None if eligible && crate::regions::in_execute_read(at, bytes) => Source::TableClose,
        None if eligible && crate::regions::in_committed_heap(at, bytes) => Source::TableSubmit,
        _ => {
            FALLBACK.fetch_add(1, Relaxed);
            return None;
        }
    };
    Some(Key {
        recording: list.constant_key(),
        generation,
        source,
        address,
        size,
        len,
    })
}

#[inline]
pub(super) fn root_key(
    list: &HostList,
    shadow: &crate::shadow::Shadow,
    address: u64,
    size: u64,
    len: u64,
) -> Option<Key> {
    if !enabled() {
        return None;
    }
    key(list, address, size, len, Some(shadow))
}

#[inline]
pub(super) fn table_key(list: &HostList, address: u64, size: u64) -> Option<Key> {
    if !enabled() {
        return None;
    }
    key(list, address, size, size, None)
}

#[derive(Clone)]
pub(super) enum Binding {
    Root(u64),
    Table(ID3D12Resource, u64),
}

const SLOTS: usize = 32;

impl Key {
    fn slot(self) -> usize {
        ((self.address >> 4) ^ (self.address >> 12) ^ self.size) as usize & (SLOTS - 1)
    }
}

#[derive(Default)]
pub(super) struct Cache {
    slots: Option<Box<[Option<(Key, Binding)>; SLOTS]>>,
    extra: Option<Box<hustler::Extra>>,
}

impl Cache {
    pub(super) fn clear(&mut self) {
        self.slots = None;
        self.extra = None;
    }

    #[inline]
    pub(super) fn get(&self, key: Option<Key>) -> Option<Binding> {
        let key = key?;
        let value = match self.slots.as_ref()?[key.slot()].as_ref()? {
            (old, value) if *old == key => value,
            _ => self.extra.as_ref()?.get(key)?,
        };
        match value {
            Binding::Root(_) => ROOT.fetch_add(1, Relaxed),
            Binding::Table(..) => TABLE.fetch_add(1, Relaxed),
        };
        BYTES.fetch_add(key.len, Relaxed);
        Some(value.clone())
    }

    pub(super) fn put(&mut self, key: Key, value: Binding) {
        let slots = self
            .slots
            .get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
        if let Some((prior, binding)) = slots[key.slot()].replace((key, value))
            && hustler::enabled()
            && prior != key
            && prior.recording == key.recording
            && prior.generation == key.generation
        {
            self.extra
                .get_or_insert_with(Default::default)
                .save(prior, binding);
        }
        FILLED.fetch_add(1, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: Key = Key {
        recording: (1, 0, 0),
        generation: 12,
        source: Source::Root(3),
        address: 0x1230,
        size: 64,
        len: 512,
    };

    #[test]
    fn native_constants_reject_stale_bindings() {
        let mut cache = Cache::default();
        cache.put(FIRST, Binding::Root(0x100));
        assert!(matches!(cache.get(Some(FIRST)), Some(Binding::Root(0x100))));
        for other in [
            Key {
                recording: (2, 0, 0),
                ..FIRST
            },
            Key {
                recording: (1, 1, 0),
                ..FIRST
            },
            Key {
                recording: (1, 0, 1),
                ..FIRST
            },
            Key {
                generation: 13,
                ..FIRST
            },
            Key {
                source: Source::Root(4),
                ..FIRST
            },
            Key {
                source: Source::TableClose,
                ..FIRST
            },
            Key {
                source: Source::TableSubmit,
                ..FIRST
            },
            Key { size: 96, ..FIRST },
            Key { len: 1024, ..FIRST },
        ] {
            assert!(cache.get(Some(other)).is_none());
        }
        assert!(cache.get(None).is_none());
        cache.clear();
        assert!(cache.get(Some(FIRST)).is_none());
    }

    #[test]
    fn native_constants_direct_map_collision() {
        let mut cache = Cache::default();
        let other = Key {
            address: FIRST.address + 0x200,
            ..FIRST
        };
        assert_eq!(FIRST.slot(), other.slot());
        cache.put(FIRST, Binding::Root(0x100));
        cache.put(other, Binding::Root(0x200));
        if hustler::enabled() {
            assert!(matches!(cache.get(Some(FIRST)), Some(Binding::Root(0x100))));
        } else {
            assert!(cache.get(Some(FIRST)).is_none());
        }
        assert!(matches!(cache.get(Some(other)), Some(Binding::Root(0x200))));
    }

    #[test]
    #[ignore = "requires D3D12, VINT_NATIVE_CONSTANTS=1 and a fresh process"]
    fn native_constants_device_replay() {
        use super::super::{Constants, LocalScratch, Memo, root_view_fast, table_constants};
        use crate::queues::{GRAPHICS, allocator_kind};
        use crate::watch::{PAGE, TestWatch};
        assert!(enabled());
        let h = crate::host::host().expect("D3D12");
        let heap = crate::descriptor::host::HostHeap::new(false, 16).unwrap();
        // The reservation registry keeps this address until process exit.
        let mut title = std::mem::ManuallyDrop::new(TestWatch::new(PAGE));
        let base = title.data().as_mut_ptr() as usize;
        crate::regions::reserved(base, PAGE, 0x3000, 0, 0x20004, false);
        crate::shadow::register(base, base as u64, PAGE as u64);
        let address = base as u64 + 16;
        title.data().fill(0x23);
        let list = h.new_list_for(allocator_kind(GRAPHICS)).unwrap();
        let mut memo = Memo::default();
        let mut scratch = LocalScratch::default();
        let root = |memo: &mut Memo| root_view_fast(&list, memo, address, 64).0.unwrap();
        let first = root(&mut memo);
        assert_eq!(root(&mut memo), first);
        let mut table = |memo: &mut Memo| {
            let Some(Constants::At(buffer, at)) =
                table_constants(&list, &heap, memo, &mut scratch, address, 64)
            else {
                panic!("expected table scratch")
            };
            (buffer, at)
        };
        let before = table(&mut memo);
        assert_eq!(table(&mut memo), before);
        let replacement = [0x67u8; 64];
        list.defer_copy(
            address as *mut u8,
            replacement.as_ptr(),
            64,
            crate::host::StepFrom::CopyRegion,
        );
        let second = root(&mut memo);
        assert_ne!(first, second);
        assert_eq!(root(&mut memo), second);
        let after = table(&mut memo);
        assert_ne!(before, after);
        assert_eq!(table(&mut memo), after);
        let back = h
            .read_back_buffer(crate::hostmem::Pool::ReadBack, 128)
            .unwrap();
        // SAFETY: all buffers and CPU sources remain live through execute.
        unsafe {
            list.list
                .CopyBufferRegion(&back, 0, &before.0, before.1, 64);
            list.list.CopyBufferRegion(&back, 64, &after.0, after.1, 64);
        }
        list.close();
        // The shared fill must see the latest CPU write at submission.
        title.data()[16..80].fill(0x45);
        h.execute(&[&list]);
        // SAFETY: execute waits for completion. Only the copied bytes are read.
        unsafe {
            let mut ptr = std::ptr::null_mut();
            back.Map(0, None, Some(&mut ptr)).unwrap();
            let read = std::slice::from_raw_parts(ptr.cast::<u8>(), 128);
            assert_eq!(&read[..64], &[0x45; 64]);
            assert_eq!(&read[64..], &replacement);
            back.Unmap(0, None);
        }
        crate::shadow::unregister(base, base as u64);
    }
}
