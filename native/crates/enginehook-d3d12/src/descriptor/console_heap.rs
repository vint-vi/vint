//! The console descriptor heap object device slot `0x70` answers.
//!
//! The title calls the heap's `GetCPUDescriptorHandleForHeapStart` (`+0x48`)
//! and `GetGPUDescriptorHandleForHeapStart` (`+0x50`) with `rcx` only and
//! reads the handle **by value in `rax`**. The desktop D3D12 method returns
//! the handle through a hidden pointer in `rdx`, so a native
//! `ID3D12DescriptorHeap` handed to the title would write through a garbage
//! `rdx`. This object is the 1:1 console face of one native heap: it answers
//! the native starts by value, or, for the placed heap, the engine's requested
//! CPU start and the identity heap's native GPU start.

use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;

use super::targets::{self, TargetKind, TargetRange};
use crate::object::{self, HasObjectHeader, Iid, Object, Table, This, HRESULT};

pub const HEAP_IID: Iid = object::guid(
    0x8efb471d,
    0x616c,
    0x4f49,
    [0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51],
);

/// The interfaces the object serves.
pub const HEAP_IIDS: [Iid; 1] = [HEAP_IID];

/// `ID3D12DescriptorHeap`'s method count: `IUnknown` (3), `ID3D12Object`
/// (4), `ID3D12DeviceChild::GetDevice`, `GetDesc`, the two start getters.
pub const HEAP_SLOTS: usize = 11;
/// `GetCPUDescriptorHandleForHeapStart` (`+0x48`).
pub const CPU_START: usize = 9;
/// `GetGPUDescriptorHandleForHeapStart` (`+0x50`).
pub const GPU_START: usize = 10;

/// One console heap: the native heap it fronts (none for the placed heap,
/// whose two native heaps the identity module owns) and the two starts it
/// answers.
#[repr(C)]
pub struct ConsoleDescriptorHeap {
    object: Object,
    cpu_start: usize,
    gpu_start: u64,
    native: Option<ID3D12DescriptorHeap>,
    /// The handle-model registry entry of a plain heap.
    registry: Option<usize>,
    /// The engine RAM (the CPU start it answers) and kind of a heap the
    /// engine links through.
    target: Option<(TargetKind, Box<[u64]>)>,
}

impl Drop for ConsoleDescriptorHeap {
    fn drop(&mut self) {
        if let Some(index) = self.registry {
            super::heaps::retire(index);
        }
        if let Some((kind, _)) = &self.target {
            super::targets::retire(*kind, self.cpu_start);
        }
    }
}

// SAFETY: `#[repr(C)]` with the `Object` header first.
unsafe impl HasObjectHeader for ConsoleDescriptorHeap {}
const _: () = object::object_header_at_zero::<ConsoleDescriptorHeap>();

const fn heap_table() -> [*const (); HEAP_SLOTS] {
    let mut table = object::boxed_table::<ConsoleDescriptorHeap, HEAP_SLOTS>();
    table[0] = query_interface as *const ();
    table[CPU_START] = cpu_start as *const ();
    table[GPU_START] = gpu_start as *const ();
    table
}

static TABLE: Table<HEAP_SLOTS> = Table(heap_table());

impl ConsoleDescriptorHeap {
    /// The console face of `native`, answering its native starts; `registry`
    /// is its handle-model entry, retired with the object.
    pub fn native(native: ID3D12DescriptorHeap, cpu_start: usize, gpu_start: Option<u64>, registry: usize) -> Self {
        ConsoleDescriptorHeap {
            object: Object::new(&TABLE),
            cpu_start,
            gpu_start: gpu_start.unwrap_or(0),
            native: Some(native),
            registry: Some(registry),
            target: None,
        }
    }

    /// The console face of a heap the engine links through (RTV, DSV, the CPU
    /// samplers): it owns `engine` (the CPU start
    /// it answers) and `native`, and publishes the handle identity
    /// `engine[i] -> native[i]`. A second live heap of the kind is refused.
    pub fn target(
        kind: TargetKind,
        native: ID3D12DescriptorHeap,
        native_start: usize,
        increment: u32,
        engine: Box<[u64]>,
        span: usize,
    ) -> Result<Self, &'static str> {
        let engine_start = engine.as_ptr() as usize;
        targets::publish(
            kind,
            TargetRange {
                engine_start,
                native_start,
                span,
                increment: increment as usize,
            },
        )?;
        Ok(ConsoleDescriptorHeap {
            object: Object::new(&TABLE),
            cpu_start: engine_start,
            gpu_start: 0,
            native: Some(native),
            registry: None,
            target: Some((kind, engine)),
        })
    }

    /// The console face of the placed heap: the engine's CPU start and the
    /// identity heap's native GPU start.
    pub fn placed(engine_cpu_start: usize, gpu_start: u64) -> Self {
        ConsoleDescriptorHeap {
            object: Object::new(&TABLE),
            cpu_start: engine_cpu_start,
            gpu_start,
            native: None,
            registry: None,
            target: None,
        }
    }

    /// The CPU start this object answers.
    pub fn cpu(&self) -> usize {
        self.cpu_start
    }

    /// The GPU start this object answers (0 for a CPU heap).
    pub fn gpu(&self) -> u64 {
        self.gpu_start
    }

    /// Whether it fronts a native heap of its own.
    pub fn fronts_native(&self) -> bool {
        self.native.is_some()
    }
}

/// The console heap behind a pointer the title holds, when it is one
/// [`hand_out`] published (its first qword is this module's table); `None`
/// for any other object.
pub fn from_title(this: This) -> Option<&'static ConsoleDescriptorHeap> {
    if this.is_null() {
        return None;
    }
    // SAFETY: a heap pointer the title passes to a list call: a live COM-shaped
    // object whose first qword is its function table.
    let functions = unsafe { this.cast::<*const *const ()>().read() };
    if functions != TABLE.0.as_ptr() {
        return None;
    }
    this_ref(this)
}

fn this_ref(this: This) -> Option<&'static ConsoleDescriptorHeap> {
    // SAFETY: the table is only installed on boxes `hand_out` published.
    unsafe { this.cast::<ConsoleDescriptorHeap>().as_ref() }
}

extern "system" fn query_interface(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::query(this, iid, object::is(iid, &HEAP_IIDS).then_some(this), out)
}

/// `GetCPUDescriptorHandleForHeapStart()`, console form: the handle in `rax`.
extern "system" fn cpu_start(this: This) -> usize {
    this_ref(this).map_or(0, ConsoleDescriptorHeap::cpu)
}

/// `GetGPUDescriptorHandleForHeapStart()`, console form: the handle in `rax`.
extern "system" fn gpu_start(this: This) -> u64 {
    this_ref(this).map_or(0, ConsoleDescriptorHeap::gpu)
}

/// Boxes `heap` and answers it under `iid` with the engine's one reference.
pub fn hand_out(heap: ConsoleDescriptorHeap, iid: *const Iid, out: *mut This) -> HRESULT {
    object::hand_out(heap, iid, &HEAP_IIDS, out)
}

/// The slot entry at `index` of the console heap table, for tests.
pub fn table_entry(index: usize) -> *const () {
    TABLE.0[index]
}
