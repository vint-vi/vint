//! The create decode: engine record + request -> [`BufferPlan`], once.
//!
//! The arm is the engine's own decision; the purpose follows the contract's
//! Object table. No default arm: a shape not in the table is a named refusal.

use enginehook_contract::plan::{BufferFlags, BufferPlan, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::count;

use super::record::{Record, Request};
use super::{
    BVH_SHAPE, CALLER_CONTENT_SHAPE, CPU_WRITTEN_SHAPE, FILLED_CONTENT_SHAPE, READBACK_SLOTS_SHAPE, READBACK_UNPORTED, RESOURCE_CONTENT_SHAPE,
    ROUTE_NOT_DIRECT, STREAMED_CONTENT_SHAPE, ZERO_SIZE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    /// The engine would create a device resource.
    Device,
    /// The engine keeps CPU memory that the GPU reads by address.
    NoDevice,
}

/// The entry point the create came through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Funnel,
    /// One of the redirected per-frame holder sites.
    Holder,
    /// The per-structure compacted-size buffer the prebuild creates when
    /// compaction is allowed (bind 0x300, alloc class 2). Its only CPU access is
    /// the read lock of an engine function; the GPU writes it with
    /// `CopyBufferRegion` in the build.
    Bvh,
    /// A 72 x 48-byte table the caller computes once into its own block, then
    /// hands to the create at request `+0x10` (no source). The CPU never writes it
    /// again (it keeps reading its own block); the GPU reads it through the view
    /// built after the create. On PC that block is the buffer's initial content:
    /// copied once into a GPU-only buffer. Also a u32 array (`obj+0x18`) and a
    /// float3 array their callers just built.
    CallerContent,
    /// With data the request is `{0, 0, +0x10 = [batch+0x18], +0x18 = size}` (no
    /// data: no request). The block is the engine's CPU array the batch fillers
    /// write **after** this create or before it; its content is complete when the
    /// filler returns. On PC: a GPU-only buffer created without content, the
    /// record keeping the engine's block at `+0x18`; the fill-end hooks
    /// (`super::fill_end`) copy it once. Without a request the funnel's own table
    /// applies.
    FilledContent,
    /// The constructor only runs as a resource placement: its four callers are placement
    /// constructors that fix up the record's pointers from the loaded resource, and it builds the
    /// request `{src 0, size 0, +0x10 = rec[+0x18], +0x18 = elem * count}`. The block is the
    /// buffer's content inside the loaded resource: copied once into a GPU-only buffer; the
    /// record keeps the engine's own CPU pointer at `+0x18`.
    ResourceContent,
    /// Format 57 (R16_UINT), bind 0x88 with flags `| 0x80` (device arm); the GPU
    /// reads it only through the two SRVs the engine builds. On PC: copied once
    /// into a GPU-only buffer.
    StreamedContent,
    /// The cell index list, `15 * W * H * D` u32 (`[obj+0x20]`, stride 4, bind
    /// 0x108 | 0x80, class 1, no request). The CPU writes it every frame. On PC: a
    /// DEFAULT buffer; the lock answers a fenced staging slot and the unlock
    /// records its copy.
    CpuWritten,
    /// The engine's builder of a GPU-written, CPU-read slot object (1 or 3 records
    /// at `obj+8*i`; bind `| 0x88`, class `| 2` = CPU access). On PC: a GPU-only
    /// UAV buffer plus one `Purpose::Readback` child, copied at the write-end
    /// call.
    ReadbackSlots,
}

impl Entry {
    /// The entry's stable name (stop context).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Funnel => "funnel",
            Self::Holder => "holder",
            Self::Bvh => "bvh",
            Self::CallerContent => "caller-content",
            Self::FilledContent => "filled-content",
            Self::ResourceContent => "resource-content",
            Self::StreamedContent => "streamed-content",
            Self::CpuWritten => "cpu-written",
            Self::ReadbackSlots => "readback-slots",
        }
    }
}

/// (a) the record has a state slot: `(u16)(slot - 1) < slot_capacity`;
/// (b) `bind == 0x100 || bind & 0x200`, and alloc class 1 or 2.
pub const fn decide_arm(bind: u16, class_bits: u16, slot: u16, slot_capacity: u16) -> Arm {
    let has_slot = slot.wrapping_sub(1) < slot_capacity;
    let test_b = (bind == 0x100 || bind & 0x200 != 0) && matches!(class_bits & 3, 1 | 2);
    if has_slot || test_b {
        Arm::Device
    } else {
        Arm::NoDevice
    }
}

/// The subresource-table builder assigns the state slot when this is true;
/// only the tests use it, the decode reads the slot itself.
///
/// True if `bind & 0xE0`; else false if at most one bit is set or
/// `bind & 0x200`; else true unless `bind & 0xFFFFFD17` is 1 or 2.
pub const fn is_block_bind(bind: u16) -> bool {
    if bind & 0xE0 != 0 {
        return true;
    }
    if bind.count_ones() <= 1 || bind & 0x200 != 0 {
        return false;
    }
    !matches!(bind as u32 & 0xFFFF_FD17, 1 | 2)
}

/// The byte size: `elem_size * (count & 0xFFF)`, rounded up to 16 when
/// `bind & 4` or `bind & 3`.
pub const fn rounded_size(elem_size: u32, count: u32, bind: u16) -> u64 {
    let bytes = elem_size as u64 * count as u64;
    if bind & 7 != 0 { (bytes + 15) & !15 } else { bytes }
}

/// The purpose from the engine's arm, per the contract's Object table.
pub const fn purpose(
    arm: Arm,
    entry: Entry,
    bind: u16,
    class_bits: u16,
) -> Result<Purpose, Refusal> {
    let upload = Purpose::Upload {
        persistent_map: true,
    };
    if matches!(entry, Entry::Holder) {
        return Ok(upload);
    }
    if matches!(entry, Entry::CallerContent) {
        // The caller's table: written once before the create, read by the
        // GPU only. The engine's no-device arm without a UAV is the only
        // shape this site makes.
        return match (arm, bind & 0x80) {
            (Arm::NoDevice, 0) => Ok(Purpose::GpuOnly),
            _ => Err(CALLER_CONTENT_SHAPE),
        };
    }
    if matches!(entry, Entry::FilledContent) {
        // The batch's vertex array, filled by the CPU, read by the GPU only.
        // Only the engine's no-device arm without a UAV is the site's shape
        // (bind 9: the live stop had no slot).
        return match (arm, bind & 0x80) {
            (Arm::NoDevice, 0) => Ok(Purpose::GpuOnly),
            _ => Err(FILLED_CONTENT_SHAPE),
        };
    }
    if matches!(entry, Entry::ResourceContent) {
        // Loaded content read by the GPU. Only the engine's no-device arm
        // without a UAV is proved (live shape: bind 9, flags 0x1601, no slot).
        return match (arm, bind & 0x80) {
            (Arm::NoDevice, 0) => Ok(Purpose::GpuOnly),
            _ => Err(RESOURCE_CONTENT_SHAPE),
        };
    }
    if matches!(entry, Entry::StreamedContent) {
        // The asset's loaded content read through SRVs. The factory ORs
        // 0x80 into the flags, so the record always has its state slot: only
        // the engine's device arm is this site's shape.
        return match arm {
            Arm::Device => Ok(Purpose::GpuOnly),
            Arm::NoDevice => Err(STREAMED_CONTENT_SHAPE),
        };
    }
    if matches!(entry, Entry::CpuWritten) {
        // The caller's statement: the CPU writes it every frame. Only the engine's
        // device arm of class 1 without a render/depth bind is this site's shape (the
        // factory ORs 0x80, so the record has its slot). A DEFAULT buffer fed by
        // fenced staging slots, not one mapping: the engine fences neither of its two
        // grid objects (its device-arm lock reads `+0x18` with no wait; the unlock
        // unmaps nothing), and a PC frame queue lets the GPU still read an object
        // when its writer comes round again.
        return match (arm, class_bits & 3, bind & 0x60) {
            (Arm::Device, 1, 0) => Ok(Purpose::Upload { persistent_map: false }),
            _ => Err(CPU_WRITTEN_SHAPE),
        };
    }
    if matches!(entry, Entry::ReadbackSlots) {
        // The builder ORs 0x88 into the bind (UAV, so the record has its
        // state slot) and 2 into the class: the device arm, CPU access, a
        // UAV. The parent stays in VRAM; its readback child is booked by
        // the create (`super::readback`).
        return match (arm, class_bits & 2, bind & 0x80) {
            (Arm::Device, 2, 0x80) => Ok(Purpose::GpuOnly),
            _ => Err(READBACK_SLOTS_SHAPE),
        };
    }
    if matches!(entry, Entry::Bvh) {
        // The engine's own readback decision: device arm via test (b) with
        // alloc class 2. Any other shape from this site is unproved.
        let test_b = bind == 0x100 || bind & 0x200 != 0;
        return match (arm, test_b, class_bits & 3) {
            (Arm::Device, true, 2) => Ok(Purpose::Readback),
            _ => Err(BVH_SHAPE),
        };
    }
    match arm {
        Arm::NoDevice => Ok(upload),
        Arm::Device => {
            if bind == 0x100 || bind & 0x200 != 0 {
                match class_bits & 3 {
                    1 => return Ok(upload),
                    2 => return Err(READBACK_UNPORTED),
                    _ => {}
                }
            }
            Ok(Purpose::GpuOnly)
        }
    }
}

/// Bind bit 0x10: the indirect-argument buffer. A PC D3D12 buffer needs no
/// flag to be an `ExecuteIndirect` argument or count buffer, so the bit adds
/// nothing to the plan: the purpose comes from the arm like any other buffer.
pub const INDIRECT_ARGUMENT_BIND: u16 = 0x10;

/// D3D12's constant-buffer view granularity.
pub const CBV_ALIGN: u64 = 256;

/// Bind `& 4`: after the create the engine pops a 32-byte record of its placed
/// descriptor range, stores it at `+0x38` and writes into it, through device
/// slot `0x88`, the constant buffer view `{GPU VA, size}`. Returns the view's
/// byte size, or `None` when the record keeps the plain GPU VA at `+0x38`.
pub const fn view_record(record: &Record) -> Option<u64> {
    if record.bind & 4 == 0 {
        return None;
    }
    Some(rounded_size(record.elem_size, record.count(), record.bind))
}

/// Request `+0x10` is accepted only at the entries that state it is content
/// ([`Entry::CallerContent`], [`Entry::ResourceContent`],
/// [`Entry::StreamedContent`], [`Entry::FilledContent`]); there it must be the
/// whole input. The streamed-content site states one of its two arms: the
/// block or the source, never neither or both.
fn request_ok(request: Option<&Request>, entry: Entry) -> Result<(), Refusal> {
    let block = request.map_or(0, |r| r.block);
    let whole = request.is_some_and(|r| r.block != 0 && r.src == 0);
    let source = request.is_some_and(|r| r.block == 0 && r.src != 0);
    match entry {
        Entry::StreamedContent if whole || source => Ok(()),
        Entry::StreamedContent => Err(STREAMED_CONTENT_SHAPE),
        Entry::CallerContent if whole => Ok(()),
        Entry::CallerContent => Err(CALLER_CONTENT_SHAPE),
        Entry::ResourceContent if whole => Ok(()),
        Entry::ResourceContent => Err(RESOURCE_CONTENT_SHAPE),
        // The site's two arms: the batch's block, or no request at all.
        Entry::FilledContent if whole || request.is_none() => Ok(()),
        Entry::FilledContent => Err(FILLED_CONTENT_SHAPE),
        // Written through its lock, never content at create.
        Entry::CpuWritten if request.is_some_and(|r| r.block != 0 || r.src != 0) => {
            Err(CPU_WRITTEN_SHAPE)
        }
        _ if block != 0 => Err(ROUTE_NOT_DIRECT),
        _ => Ok(()),
    }
}

/// The initial content the create copies once: `(address, bytes)`. The request source
/// (`+0x00`, `+0x08`), or at a content entry the caller's block at `+0x10`, whose length
/// is what the engine places there: `elem_size * count`. The address is engine memory
/// valid during the call.
pub fn content(record: &Record, request: Option<&Request>, entry: Entry) -> Option<(u64, u64)> {
    let request = request?;
    match entry {
        Entry::CallerContent | Entry::ResourceContent => {
            Some((request.block, u64::from(record.lock_size())))
        }
        Entry::StreamedContent if request.block != 0 => {
            Some((request.block, u64::from(record.lock_size())))
        }
        // Not complete at the create: copied at the fill end.
        Entry::FilledContent => None,
        _ if request.src != 0 => Some((request.src, request.src_size)),
        _ => None,
    }
}

/// The record's `+0x18` after the create: [`Entry::ResourceContent`] keeps
/// the engine's own CPU block there (the pointer the placement already put
/// there, the value the engine's own `+0x10` arm writes); every other create
/// stores the plan's mapping (0 for GPU-only). The engine's lock is replaced and refuses a GPU-only record
/// by its booked purpose, so the CPU block is never taken for the GPU copy.
///
/// [`Entry::FilledContent`] keeps the batch's block there too: the fill end
/// copies it from the record (`super::fill_end`).
pub fn kept_backing(request: Option<&Request>, entry: Entry) -> Option<u64> {
    match entry {
        Entry::ResourceContent | Entry::FilledContent => request.map(|r| r.block),
        _ => None,
    }
}

/// The decoded request and where it came from.
fn decode_inner(
    record: &Record,
    request: Option<&Request>,
    entry: Entry,
    slot_capacity: u16,
) -> Result<BufferPlan, Refusal> {
    request_ok(request, entry)?;
    let size = rounded_size(record.elem_size, record.count(), record.bind);
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    // A constant buffer's view covers whole 256-byte steps on PC: the
    // resource is sized to the view (`view_record`).
    let size = match view_record(record) {
        Some(_) => size.div_ceil(CBV_ALIGN) * CBV_ALIGN,
        None => size,
    };
    let class = record.alloc_class();
    let arm = decide_arm(record.bind, class, record.slot, slot_capacity);
    // Without data the batch's create is the funnel's (`request_ok`).
    let table = match (entry, request) {
        (Entry::FilledContent, None) => Entry::Funnel,
        _ => entry,
    };
    let purpose = purpose(arm, table, record.bind, class)?;
    Ok(BufferPlan {
        size,
        stride: record.elem_size,
        flags: BufferFlags {
            unordered_access: record.bind & 0x80 != 0,
            deny_shader_resource: false,
        },
        purpose,
    })
}

/// Decodes the engine record and request once into the complete plan, or
/// refuses by name.
pub fn decode(
    record: &Record,
    request: Option<&Request>,
    entry: Entry,
    slot_capacity: u16,
) -> Result<BufferPlan, Refusal> {
    count!(super::DECODE_REQUESTS);
    let plan = decode_inner(record, request, entry, slot_capacity);
    if plan.is_ok() {
        count!(super::DECODE_APPLIED);
    } else {
        count!(super::DECODE_REFUSED);
    }
    plan
}
