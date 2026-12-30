//! Site rows and installation of the texture seams: verify every row against
//! the loaded image first, then patch; a patch that fails puts back what was
//! written. No partial install. Forms are listed in `sites/texture.toml`.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_stub, detour, patch, replace};

use super::backing::{
    backing_create, backing_create_common, copied_backing_create, backing_texture_create, gpu_copied_create_common, set_callee, set_create_common_thunk,
    set_texture_backing_create,
};
use super::cpu_written::cpu_written_create_common;
use super::whole_write;
use super::hooks::{
    ORIGINAL_RELEASE, cpu_texel_reader_tripwire, lazy_create_tripwire, page_out_cpu_address_tripwire,
    texture_create,
    texture_release,
};
use super::direct::{queued_arm_create, set_create_common};
use super::photo::{self, PhotoRow};
use super::linear_image::{self, ImageRow};
use super::plane_gate::{self, Decode, Fetch, set_import};
use super::plane::{ReadyFacts, frame_ready, plane_create, set_ready};
use super::readback::{GateFacts, GroupFacts, cpu_address_readback, readiness_gate, set_gate};
use super::latest::{CreateFacts, ORIGINAL_PAIRS, PairFacts, exposure_create, staging_pairs};
use super::staged::{StagedFacts, staged_create, staged_pairing};
use super::query_records::{query_record_create, query_record_reader, set_facts, write_end_entry};
use super::producer::{group_dispatch_end, writer_end};
use enginehook_d3d12::texture::readback::NonWriter;
use super::slot_clear::slot_clear_end;
use super::slot_readback::{MAX_GROUPS, slot_gate, slot_readback_create, slot_write_end, write_end_stub};
use super::cpu_descriptor::{MAX_DESCRIPTORS, hook_for};
use super::cpu_source::{cpu_texel_call, cpu_texel_source, linear_computer, set_computer_callee};
use super::{SEAM_CREATE, SEAM_RELEASE};

#[path = "install_facts.rs"]
mod install_facts;
pub(super) use install_facts::{clear_facts, producer_facts, query_facts, slot_facts};

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/texture.toml");

pub const SKIP_SITES: usize = 3;
/// The three calls (6, 1 and 3 slices) of the light-depth slot create and of
/// its ray-traced-lights sibling.
pub const BACKING_SITES: usize = 3;
/// The three calls of an engine function (copied slots) on the same callee.
pub const COPIED_BACKING_SITES: usize = 3;
pub const BACKING_COMMON_SITES: usize = 2;
pub const BACKING_TEXTURE_SITES: usize = 3;
/// The call of the CPU address of a texture it just created and of an engine
/// function.
pub const CPU_ADDRESS_SITES: usize = 2;
/// The one call of the slot advance.
pub const GATE_SITES: usize = 1;
/// The call of the CPU texel readers not ported.
pub const CPU_TEXEL_READER_SITES: usize = 2;
/// The query records' three rows: the
/// create, the write end and the reader, one each.
pub const QUERY_RECORD_SITES: usize = 1;
/// The eight global texel-descriptor savers' call ([`super::cpu_descriptor`]).
pub const DESCRIPTOR_SITES: usize = 8;
/// The colour ramp: its call and its computer build.
pub const RAMP_SITES: usize = 1;
/// The engine's selector load: the fixed computers.
pub const SWIZZLE_SITES: usize = 1;
/// The call of the DirectStorage page-out.
pub const PAGE_OUT_SITES: usize = 1;
/// The engine's `call create_common` (the light grid's cell volume).
pub const CPU_WRITTEN_SITES: usize = 1;
/// The engine's two calls (the exposure readback pairs, [`super::latest`]).
pub const LATEST_SITES: usize = 2;
/// The entry of the reader's sibling pairs' stagings.
pub const LATEST_PAIR_SITES: usize = 1;
/// The three class-2 mask creates and their three calls ([`super::staged`]).
pub const STAGED_SITES: usize = 3;
pub const SLOT_CREATE_SITES: usize = 24;
/// The slot state stores after the Dispatch and the frame advance gate.
pub const SLOT_WRITE_END_SITES: usize = 3;
pub const SLOT_GATE_SITES: usize = 1;
/// Mode 0 of the pair writer: its two calls (bind and clear of `object_a` /
/// `object_b`), and the group clear arm of an engine function
/// ([`super::slot_clear`]).
pub const SLOT_CLEAR_SITES: usize = 3;
/// The two calls (the UAV writer, [`super::producer`]).
pub const WRITER_SITES: usize = 2;
/// The engine's call (the group Dispatch).
pub const GROUP_DISPATCH_SITES: usize = 1;
/// The known non-writers of the diagnostics cross-check: the first-use resolve
/// call and the async section end's flush call. Verified in every build,
/// patched in diagnostics builds.
#[cfg(test)]
pub const NON_WRITER_SITES: usize = 2;
pub(super) const CREATE_COMMON_RVA: usize = 0x34beb0;
pub(super) const CREATE_COMMON_PROLOGUE: [u8; 16] =
    [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x68];
/// The Bink plane creators' calls and the frame-ready call of an engine
/// function.
pub const PLANE_CALL_SITES: usize = 3;
pub const FRAME_READY_SITES: usize = 1;
/// The frame advance's five fetches of a decode import (three calls, two
/// register loads its loops call through): the decode gate
/// (`super::plane_gate`).
pub const DECODE_GATE_SITES: usize = 5;
/// The engine's computer build and its CPU source: one row each
/// ([`super::cpu_source`]).
pub const CPU_SOURCE_SITES: usize = 1;
const COMPUTER_BUILDER: usize = 0x979bc0;
/// The bytes `mov rax, [rcx]; call [rax+0x58]` the CPU-source row replaces.
const VIRTUAL_ADDRESS_CALL: [u8; 6] = [0x48, 0x8b, 0x01, 0xff, 0x50, 0x58];
/// `mov r13b, [rax+rcx]` (the selector from the {5, 9} table) the swizzle
/// row replaces, and `mov r13b, 0; nop` (linear; flags and the rest of r13
/// untouched, like the load).
const SWIZZLE_LOAD: [u8; 4] = [0x44, 0x8a, 0x2c, 0x08];
const LINEAR_SWIZZLE: [u8; 4] = [0x41, 0xb5, 0x00, 0x90];
/// The create_common thunk every plane creator calls.
const PLANE_CREATE_CALLEE: usize = 0x5204e60;
const TEXTURE_BACKING_CREATE_CALLEE: usize = 0xcc24a0;
const CPU_ADDRESS_CALLEE: usize = 0x4fd2940;

const BAD_TABLE: Refusal = Refusal::new("texture-site-table");
const BAD_IMAGE: Refusal = Refusal::new("texture-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("texture-site-row");
/// `mov rax, [rip+disp32]`: the create's load of the state-table pointer.
const STATE_LOAD: [u8; 3] = [0x48, 0x8b, 0x05];
const BAD_BYTES: Refusal = Refusal::new("texture-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("texture-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Form {
    /// The create entry; `state_table_rva` is the engine's state-table
    /// pointer its own clear-value read loads at `state_load_rva`
    /// (`mov rax, [rip+disp32]`, checked against the image at install;
    /// [`super::clear`]).
    Create { state_table_rva: usize, state_load_rva: usize },
    Release,
    Tripwire,
    /// The entry of the page-in arm: the engine's own direct create at
    /// `create_rva` ([`super::direct`]).
    QueuedArmDirect { create_rva: usize },
    Skip { resume_rva: usize },
    /// A `call rel32` to `callee_rva` whose window the caller states is
    /// backing only ([`super::backing`]).
    BackingCall { callee_rva: usize },
    /// The same on `create_common` for a texture the GPU only copies into.
    GpuCopiedCall { callee_rva: usize },
    CopiedBackingCall { callee_rva: usize },
    /// A `call rel32` to `callee_rva` that asks a texture's CPU address:
    /// becomes the readback child's mapped pointer ([`super::readback`]).
    CpuAddressReadback { callee_rva: usize },
    /// A `call rel32` to `callee_rva` (the slot advance): the readiness gate, then
    /// the engine's own advance.
    ReadinessGate {
        callee_rva: usize,
        states: usize,
        slots: usize,
        state_stride: usize,
        objects: [usize; 2],
        object_stride: usize,
        group: GroupFacts,
    },
    /// The query records' call (`callee_rva`): the engine's create, then the
    /// write-end readback child; `format` is the decoded DXGI format
    /// ([`super::query_records`]).
    QueryRecordCreate { callee_rva: usize, format: u32 },
    /// The call (`callee_rva`) after the records' Dispatch: the copy on the
    /// context's list, then the engine's state write.
    QueryRecordWriteEnd { callee_rva: usize, state: usize, texture: usize, context_device: usize, context_list: usize },
    /// The state-3 calls (`callee_rva`): the child's mapped pointer after the
    /// copy's fence; the reader's pitch is the computer wrapper (`computer`, image
    /// RVA of its pointer) at `computer_pitch`.
    QueryRecordReader { callee_rva: usize, computer: usize, computer_pitch: usize },
    /// A `call rel32` to `callee_rva` in a CPU texel reader: a named stop.
    CpuTexelReaderTripwire { callee_rva: usize },
    /// A `call rel32` to `callee_rva` in the DirectStorage page-out: a named stop.
    PageOutTripwire { callee_rva: usize },
    /// a call of the readback item: the description is made linear, then the
    /// engine's own builder runs.
    LinearComputerCall { callee_rva: usize },
    /// `mov rax, [rcx]; call [rax+0x58]` of the readback item (the source
    /// when record `+0x18` is 0): the CPU texel source.
    CpuTexelSource,
    /// A texel-descriptor saver's `call rel32` to `callee_rva`: the CPU
    /// texel source at the pitch of the computer at `computer_rva`; `index`
    /// is the row's hook (set at install, in table order).
    CpuTexelDescriptor { callee_rva: usize, computer_rva: usize, index: usize },
    /// The colour ramp's `call rel32` to `callee_rva`: the CPU texel source
    /// at the texture's own linear pitch.
    CpuTexelCall { callee_rva: usize },
    /// The engine's selector load becomes selector 0 (linear).
    LinearSwizzle,
    /// A `call rel32` to `callee_rva` stating `class` and `bind` (CPU read) for a
    /// GPU-written texture: the engine's create, then its latest-completed readback
    /// child ([`super::latest`]).
    LatestReadbackCreate { callee_rva: usize, class: u8, bind: u32 },
    /// The entry of an engine function, detoured: every create under it is a
    /// latest-completed readback staging; the pairs (`facts`) are checked after.
    LatestReadbackPairs { facts: PairFacts },
    /// A `call rel32` to `callee_rva` stating `class` and `bind` (CPU read): the
    /// engine's create with `staged_class`, so the engine pairs the target with
    /// its own readback staging ([`super::staged`]).
    StagedReadbackCreate { callee_rva: usize, class: u8, bind: u32, staged_class: u8 },
    /// A `call rel32` to `callee_rva`: the engine's pairing under the
    /// latest-readback statement; the entry's staging record sits at `staging`.
    StagedReadbackPairing { callee_rva: usize, staging: usize },
    /// A `call rel32` to `callee_rva` for a slot object the CPU reads: the
    /// engine's create under the write-end statement.
    SlotReadbackCreate { callee_rva: usize },
    /// A slot state store after the Dispatch (the row's bytes): the copy on
    /// the context (register `context`) list, then the store; the entry is
    /// the store's address minus `state`, its objects `+0` and `+detail`.
    SlotWriteEnd {
        context: u8,
        state: usize,
        detail: usize,
        context_device: usize,
        context_kind: usize,
        context_list: usize,
        context_list_kind0: usize,
    },
    /// Mode 0's `call rel32` to `callee_rva`: the bind and clear, then the copy of
    /// the cleared texture on the device context's list at `context_list` (kind
    /// byte at `context_kind`; the engine's state-tracking byte at
    /// `context_tracking`).
    SlotClearEnd { callee_rva: usize, context_kind: usize, context_list: usize, context_tracking: usize },
    /// A `call rel32` to the UAV writer `callee_rva`: the writer, then its views'
    /// writes are open ([`super::producer`]).
    WriterEnd { callee_rva: usize },
    /// The group's `call rel32` to `callee_rva`: the Dispatch, then the copy of
    /// the group view's texture.
    GroupDispatchEnd { callee_rva: usize },
    /// A known non-writer's `call rel32` to `callee_rva` (field `scope`):
    /// run inside `readback::non_writer` (diagnostics builds only).
    NonWriterScope { callee_rva: usize, which: NonWriter },
    /// The frame advance's `call rel32` to `callee_rva`: the advance, then
    /// the read slot's copies are waited.
    SlotGate {
        callee_rva: usize,
        index: usize,
        slots: usize,
        read_ahead: usize,
        state: usize,
        objects: [usize; MAX_GROUPS],
        strides: [usize; MAX_GROUPS],
        groups: usize,
    },
    /// A Bink plane creator's `call rel32` to create_common's thunk: the
    /// create under it takes the plane role ([`super::plane`]).
    PlaneCall { callee_rva: usize },
    /// The light grid's `call rel32` to create_common's thunk: the create
    /// under it takes the CPU-written statement ([`super::cpu_written`]).
    CpuWrittenCall { callee_rva: usize },
    /// The tiled lighting depth's `call rel32`: the create under it takes the
    /// whole-write statement ([`super::whole_write`]).
    WholeWriteCall { callee_rva: usize },
    /// The class target's `call rel32` of the same create: the held statement.
    HeldCall { callee_rva: usize },
    /// The output-size depth's `call rel32` of the same create: overwritten
    /// whole when it has a UAV.
    OutputDepthCall { callee_rva: usize },
    FrameReady { callee_rva: usize, facts: ReadyFacts },
    /// A fetch of the IAT slot `import_rva` of a Bink decode import in the
    /// frame advance (`fetch`): the decode gate, then the import.
    DecodeGate { import_rva: usize, which: Decode, fetch: Fetch },
    /// The photo capture's item create, copy and encode start ([`super::photo`]).
    Photo(PhotoRow),
    /// A CPU-decoded picture's statement and creates ([`super::linear_image`]).
    LinearImage(ImageRow),
}

pub(super) struct Row<'a> {
    /// The row's `name` (the stops of the CPU-address rows quote it).
    pub name: &'a str,
    pub rva: usize,
    pub bytes: &'a [u8],
    pub form: Form,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let text = |key: &str| entry.fields.get(key).and_then(|field| field.as_str());
    let bytes = &entry.bytes[..];
    let form = match (text("form"), entry.seam.as_str()) {
        (Some("create-replace"), SEAM_CREATE) if bytes.len() >= 5 => {
            Form::Create { state_table_rva: int_field(entry, "state_table")?, state_load_rva: int_field(entry, "state_load")? }
        }
        (Some("release-detour"), SEAM_RELEASE) if bytes.len() >= 5 => Form::Release,
        // `call [reg+disp32]`: FF /2 with a 32-bit displacement, six bytes.
        (Some("call-tripwire"), SEAM_CREATE) if bytes.len() == 6 && bytes[0] == 0xFF => {
            Form::Tripwire
        }
        // A function entry: whole instructions, the detour's displacement range.
        (Some("queued-arm-direct"), SEAM_CREATE) if (5..=19).contains(&bytes.len()) => {
            let create_rva = entry
                .fields
                .get("create")
                .and_then(|field| field.as_int())
                .and_then(|v| usize::try_from(v).ok())
                .ok_or(BAD_ROW)?;
            Form::QueuedArmDirect { create_rva }
        }
        (Some("skip"), SEAM_CREATE | SEAM_RELEASE) if bytes.len() >= 5 => {
            let resume_rva = entry
                .fields
                .get("resume_rva")
                .and_then(|field| field.as_int())
                .and_then(|v| usize::try_from(v).ok())
                .ok_or(BAD_ROW)?;
            if resume_rva < rva + bytes.len() {
                return Err(BAD_ROW);
            }
            Form::Skip { resume_rva }
        }
        (Some("backing-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::BackingCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("gpu-copied-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::GpuCopiedCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("copied-backing-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::CopiedBackingCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("cpu-address-readback"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::CpuAddressReadback { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("readiness-gate"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            let int = |key: &str| -> Result<usize, Refusal> {
                entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
            };
            let (slots, state_stride, object_stride) = (int("slots")?, int("state_stride")?, int("object_stride")?);
            if slots == 0 || state_stride == 0 || object_stride == 0 {
                return Err(BAD_ROW);
            }
            let group = GroupFacts {
                base: int("groups")?,
                stride: int("group_stride")?,
                object_stride: int("group_object_stride")?,
                count: int("group_count")?,
                most: int("groups_most")?,
                slot_flags: int("slot_flags")?,
                mask: u32::try_from(int("slot_flag_mask")?).map_err(|_| BAD_ROW)?,
            };
            if group.stride == 0 || group.object_stride == 0 || group.most == 0 || group.mask == 0 {
                return Err(BAD_ROW);
            }
            Form::ReadinessGate {
                callee_rva: call_callee(entry, rva, bytes)?,
                states: int("states")?,
                slots,
                state_stride,
                objects: [int("object_a")?, int("object_b")?],
                object_stride,
                group,
            }
        }
        (Some("query-record-create"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            let format = int_field(entry, "format")?;
            Form::QueryRecordCreate {
                callee_rva: call_callee(entry, rva, bytes)?,
                format: u32::try_from(format).map_err(|_| BAD_ROW)?,
            }
        }
        (Some("query-record-write-end"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::QueryRecordWriteEnd {
                callee_rva: call_callee(entry, rva, bytes)?,
                state: int_field(entry, "state")?,
                texture: int_field(entry, "texture")?,
                context_device: int_field(entry, "context_device")?,
                context_list: int_field(entry, "context_list")?,
            }
        }
        (Some("query-record-reader"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::QueryRecordReader {
                callee_rva: call_callee(entry, rva, bytes)?,
                computer: int_field(entry, "computer")?,
                computer_pitch: int_field(entry, "computer_pitch")?,
            }
        }
        (Some("latest-readback-create"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::LatestReadbackCreate {
                callee_rva: call_callee(entry, rva, bytes)?,
                class: u8::try_from(int_field(entry, "class")?).map_err(|_| BAD_ROW)?,
                bind: u32::try_from(int_field(entry, "bind")?).map_err(|_| BAD_ROW)?,
            }
        }
        (Some("staged-readback-create"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::StagedReadbackCreate {
                callee_rva: call_callee(entry, rva, bytes)?,
                class: u8::try_from(int_field(entry, "class")?).map_err(|_| BAD_ROW)?,
                bind: u32::try_from(int_field(entry, "bind")?).map_err(|_| BAD_ROW)?,
                staged_class: u8::try_from(int_field(entry, "staged_class")?).map_err(|_| BAD_ROW)?,
            }
        }
        (Some("staged-readback-pairing"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::StagedReadbackPairing { callee_rva: call_callee(entry, rva, bytes)?, staging: int_field(entry, "staging")? }
        }
        // A function entry: whole instructions without relative branches.
        (Some("latest-readback-pairs"), SEAM_CREATE) if (5..=19).contains(&bytes.len()) => {
            let facts = PairFacts {
                first: int_field(entry, "pair_first")?,
                stride: int_field(entry, "pair_stride")?,
                pairs: int_field(entry, "pairs")?,
                staging: int_field(entry, "staging")?,
            };
            if facts.stride == 0 || facts.pairs == 0 {
                return Err(BAD_ROW);
            }
            Form::LatestReadbackPairs { facts }
        }
        (Some("cpu-texel-reader-tripwire"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::CpuTexelReaderTripwire { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("page-out-cpu-address-tripwire"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::PageOutTripwire { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("linear-computer-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::LinearComputerCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("cpu-texel-source"), SEAM_CREATE) if bytes == VIRTUAL_ADDRESS_CALL => Form::CpuTexelSource,
        (Some("cpu-texel-descriptor"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            let computer_rva = entry
                .fields
                .get("computer")
                .and_then(|field| field.as_int())
                .and_then(|v| usize::try_from(v).ok())
                .ok_or(BAD_ROW)?;
            Form::CpuTexelDescriptor { callee_rva: call_callee(entry, rva, bytes)?, computer_rva, index: 0 }
        }
        (Some("cpu-texel-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::CpuTexelCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("linear-swizzle"), SEAM_CREATE) if bytes.len() >= 5 && bytes[..4] == SWIZZLE_LOAD => Form::LinearSwizzle,
        (Some("slot-readback-create"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::SlotReadbackCreate { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("slot-readback-write-end"), SEAM_CREATE) if (5..=12).contains(&bytes.len()) => {
            let context = u8::try_from(int_field(entry, "context")?).map_err(|_| BAD_ROW)?;
            write_end_stub(bytes, context, 0).map_err(|_| BAD_ROW)?;
            Form::SlotWriteEnd {
                context,
                state: int_field(entry, "state")?,
                detail: int_field(entry, "detail")?,
                context_device: int_field(entry, "context_device")?,
                context_kind: int_field(entry, "context_kind")?,
                context_list: int_field(entry, "context_list")?,
                context_list_kind0: int_field(entry, "context_list_kind0")?,
            }
        }
        (Some("slot-readback-gate"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => slot_gate_form(entry, rva, bytes)?,
        (Some("slot-clear-end"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => Form::SlotClearEnd {
            callee_rva: call_callee(entry, rva, bytes)?,
            context_kind: int_field(entry, "context_kind")?,
            context_list: int_field(entry, "context_list")?,
            context_tracking: int_field(entry, "context_tracking")?,
        },
        (Some("read-state-writer"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::WriterEnd { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("group-dispatch-end"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::GroupDispatchEnd { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("non-writer-scope"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            let which = match entry.fields.get("scope").and_then(|f| f.as_str()) {
                Some("first-use-resolve") => NonWriter::FirstUseResolve,
                Some("async-section-end") => NonWriter::AsyncSectionEnd,
                _ => return Err(BAD_ROW),
            };
            Form::NonWriterScope { callee_rva: call_callee(entry, rva, bytes)?, which }
        }
        (Some("plane-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::PlaneCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("cpu-written-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::CpuWrittenCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("whole-write-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::WholeWriteCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("held-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::HeldCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("output-depth-call"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::OutputDepthCall { callee_rva: call_callee(entry, rva, bytes)? }
        }
        (Some("frame-ready"), SEAM_CREATE) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            let int = |key: &str| -> Result<usize, Refusal> {
                entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
            };
            let facts = ReadyFacts {
                busy: int("busy")?,
                state: int("state")?,
                ready_state: u8::try_from(int("ready_state")?).map_err(|_| BAD_ROW)?,
                sets: int("sets")?,
                frame: int("frame")?,
                present: int("present")?,
                set_stride: int("set_stride")?,
                plane_stride: int("plane_stride")?,
                records: int("records")?,
                planes: int("planes")?,
                handle: int("handle")?,
            };
            if facts.planes == 0 || facts.planes > super::plane::MAX_PLANES || facts.set_stride == 0 || facts.plane_stride == 0 {
                return Err(BAD_ROW);
            }
            Form::FrameReady { callee_rva: call_callee(entry, rva, bytes)?, facts }
        }
        (Some("decode-gate"), SEAM_CREATE) => {
            let import_rva =
                entry.fields.get("import").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
            let (which, fetch) = plane_gate::decode_row(rva, bytes, import_rva, text("call")).ok_or(BAD_ROW)?;
            Form::DecodeGate { import_rva, which, fetch }
        }
        (Some(form), SEAM_CREATE) if form.starts_with("photo-") && bytes.len() == 5 => {
            Form::Photo(photo::decode(form, entry, call_callee(entry, rva, bytes)?).ok_or(BAD_ROW)?)
        }
        (Some(form), SEAM_CREATE) if form.starts_with("linear-") => {
            let callee = if bytes.len() == 5 && bytes[0] == 0xE8 { Some(call_callee(entry, rva, bytes)?) } else { None };
            Form::LinearImage(linear_image::decode(form, entry, callee).ok_or(BAD_ROW)?)
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row { name: &entry.name, rva, bytes, form })
}

/// The row's integer field `key`.
fn int_field(entry: &SiteEntry, key: &str) -> Result<usize, Refusal> {
    entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
}

/// The gate row's facts: groups `slot_object_<g>` / `slot_stride_<g>` from
/// 0 up to the first missing one (at least one, at most [`MAX_GROUPS`]).
fn slot_gate_form(entry: &SiteEntry, rva: usize, bytes: &[u8]) -> Result<Form, Refusal> {
    let (mut objects, mut strides, mut groups) = ([0; MAX_GROUPS], [0; MAX_GROUPS], 0);
    while groups < MAX_GROUPS {
        let Ok(object) = int_field(entry, &format!("slot_object_{groups}")) else { break };
        objects[groups] = object;
        strides[groups] = int_field(entry, &format!("slot_stride_{groups}"))?;
        groups += 1;
    }
    let (slots, read_ahead) = (int_field(entry, "slots")?, int_field(entry, "read_ahead")?);
    if groups == 0 || entry.fields.contains_key(&format!("slot_object_{groups}")) || slots == 0 || read_ahead >= slots
        || strides[..groups].contains(&0)
    {
        return Err(BAD_ROW);
    }
    Ok(Form::SlotGate {
        callee_rva: call_callee(entry, rva, bytes)?,
        index: int_field(entry, "index")?,
        slots,
        read_ahead,
        state: int_field(entry, "state")?,
        objects,
        strides,
        groups,
    })
}

/// The row's `callee` field, which must be the `call rel32`'s own target.
fn call_callee(entry: &SiteEntry, rva: usize, bytes: &[u8]) -> Result<usize, Refusal> {
    let callee_rva = entry
        .fields
        .get("callee")
        .and_then(|field| field.as_int())
        .and_then(|v| usize::try_from(v).ok())
        .ok_or(BAD_ROW)?;
    let rel = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    if (rva as i64 + 5 + i64::from(rel)) != callee_rva as i64 {
        return Err(BAD_ROW);
    }
    Ok(callee_rva)
}

/// The bytes a skip row writes: a 5-byte no-op when the resume point is the
/// next instruction, else `jmp rel32` to it; the rest of the window is no-ops.
pub(super) fn skip_bytes(rva: usize, len: usize, resume_rva: usize) -> Result<Vec<u8>, Refusal> {
    let mut new = vec![0x90u8; len];
    let disp = i32::try_from(resume_rva as i64 - (rva as i64 + 5)).map_err(|_| BAD_ROW)?;
    if disp == 0 && len == 5 {
        new.copy_from_slice(&[0x0F, 0x1F, 0x44, 0x00, 0x00]);
    } else {
        new[0] = 0xE9;
        new[1..5].copy_from_slice(&disp.to_le_bytes());
    }
    Ok(new)
}

/// The swizzle row's new bytes: the load becomes `mov r13b, 0; nop`, the
/// rest of the window is kept.
pub(super) fn linear_swizzle_bytes(old: &[u8]) -> Vec<u8> {
    let mut new = old.to_vec();
    new[..LINEAR_SWIZZLE.len()].copy_from_slice(&LINEAR_SWIZZLE);
    new
}

/// Numbers the descriptor rows in table order (one hook each).
pub(super) fn number_descriptors(rows: &mut [Row<'_>]) -> Result<(), Refusal> {
    let mut next = 0;
    for row in rows.iter_mut() {
        if let Form::CpuTexelDescriptor { index, .. } = &mut row.form {
            if next >= MAX_DESCRIPTORS {
                return Err(BAD_ROW);
            }
            *index = next;
            next += 1;
        }
    }
    Ok(())
}

fn far_jump(hook: usize) -> [u8; 14] {
    let mut stub = [0u8; 14];
    stub[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    stub[6..].copy_from_slice(&(hook as u64).to_le_bytes());
    stub
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
}

/// Patches one verified row; returns the bytes now at the site.
///
/// # Safety
/// `image_base + row.rva` holds `row.bytes` and no thread executes them.
unsafe fn apply(image_base: usize, row: &Row<'_>) -> Result<Vec<u8>, Refusal> {
    let at = image_base + row.rva;
    // SAFETY: by this function's contract.
    unsafe {
        match row.form {
            Form::Create { state_table_rva, state_load_rva } => {
                // The engine's own load of the table pointer must name the
                // row's global (the create's clear-value read).
                let load = std::slice::from_raw_parts((image_base + state_load_rva) as *const u8, STATE_LOAD.len() + 4);
                let disp = i32::from_le_bytes([load[3], load[4], load[5], load[6]]);
                let target = (state_load_rva + load.len()).checked_add_signed(disp as isize);
                if load[..STATE_LOAD.len()] != STATE_LOAD || target != Some(state_table_rva) {
                    return Err(BAD_BYTES);
                }
                super::clear::set_state_table(image_base + state_table_rva);
                replace(at, row.bytes, texture_create as *const () as usize)
                    .map_err(detour_failed)?;
            }
            Form::Release => {
                detour(
                    at,
                    row.bytes,
                    &[],
                    texture_release as *const () as usize,
                    &ORIGINAL_RELEASE,
                )
                .map_err(detour_failed)?;
            }
            Form::Tripwire => {
                call_stub(at, row.bytes, &far_jump(lazy_create_tripwire as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::QueuedArmDirect { create_rva } => {
                // The callee's own entry must be create_common's prologue.
                let live = std::slice::from_raw_parts((image_base + create_rva) as *const u8, CREATE_COMMON_PROLOGUE.len());
                if live != CREATE_COMMON_PROLOGUE {
                    return Err(BAD_BYTES);
                }
                set_create_common(image_base + create_rva);
                replace(at, row.bytes, queued_arm_create as *const () as usize)
                    .map_err(detour_failed)?;
            }
            Form::Skip { resume_rva } => {
                let new = skip_bytes(row.rva, row.bytes.len(), resume_rva)?;
                patch(at, row.bytes, &new).map_err(detour_failed)?;
            }
            // On create_common itself the ten-argument hook; on the light-depth slots the
            // seven-argument one.
            Form::BackingCall { callee_rva: PLANE_CREATE_CALLEE } => {
                set_create_common_thunk(image_base + PLANE_CREATE_CALLEE);
                call_stub(at, row.bytes, &far_jump(backing_create_common as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::GpuCopiedCall { callee_rva } => {
                set_create_common_thunk(image_base + callee_rva);
                call_stub(at, row.bytes, &far_jump(gpu_copied_create_common as *const () as usize)).map_err(detour_failed)?;
            }
            Form::BackingCall { callee_rva: TEXTURE_BACKING_CREATE_CALLEE } => {
                set_texture_backing_create(image_base + TEXTURE_BACKING_CREATE_CALLEE);
                call_stub(at, row.bytes, &far_jump(backing_texture_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::BackingCall { callee_rva } => {
                set_callee(image_base + callee_rva);
                call_stub(at, row.bytes, &far_jump(backing_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::CopiedBackingCall { callee_rva } => {
                set_callee(image_base + callee_rva);
                call_stub(at, row.bytes, &far_jump(copied_backing_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::CpuAddressReadback { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(cpu_address_readback as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::ReadinessGate { callee_rva, states, slots, state_stride, objects, object_stride, group } => {
                let facts = GateFacts { callee: callee_rva, states, slots, state_stride, objects, object_stride, group };
                set_gate(image_base, &facts);
                call_stub(at, row.bytes, &far_jump(readiness_gate as *const () as usize))
                    .map_err(detour_failed)?;
            }
            // The facts were published by `install_table` before any patch.
            Form::QueryRecordCreate { .. } => {
                call_stub(at, row.bytes, &far_jump(query_record_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::QueryRecordWriteEnd { .. } => {
                call_stub(at, row.bytes, &far_jump(write_end_entry as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::QueryRecordReader { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(query_record_reader as *const () as usize))
                    .map_err(detour_failed)?;
            }
            // The facts were published by `install_table` before any patch.
            Form::LatestReadbackCreate { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(exposure_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            // The facts were published by `install_table` before any patch.
            Form::StagedReadbackCreate { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(staged_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::StagedReadbackPairing { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(staged_pairing as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::LatestReadbackPairs { facts } => {
                super::latest::set_pairs(facts);
                detour(at, row.bytes, &[], staging_pairs as *const () as usize, &ORIGINAL_PAIRS)
                    .map_err(detour_failed)?;
            }
            Form::CpuTexelReaderTripwire { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(cpu_texel_reader_tripwire as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::PageOutTripwire { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(page_out_cpu_address_tripwire as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::LinearComputerCall { callee_rva } => {
                set_computer_callee(image_base + callee_rva);
                call_stub(at, row.bytes, &far_jump(linear_computer as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::CpuTexelSource => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(cpu_texel_source as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::CpuTexelDescriptor { computer_rva, index, .. } => {
                super::call_sites::name(row.rva, row.name);
                let hook = hook_for(index, image_base + computer_rva).ok_or(BAD_ROW)?;
                call_stub(at, row.bytes, &far_jump(hook)).map_err(detour_failed)?;
            }
            Form::CpuTexelCall { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(cpu_texel_call as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::LinearSwizzle => {
                patch(at, row.bytes, &linear_swizzle_bytes(row.bytes)).map_err(detour_failed)?;
            }
            // The facts were published by `install_table` before any patch.
            Form::SlotReadbackCreate { .. } => {
                call_stub(at, row.bytes, &far_jump(slot_readback_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::SlotWriteEnd { context, .. } => {
                let stub = write_end_stub(row.bytes, context, slot_write_end as *const () as usize)?;
                call_stub(at, row.bytes, &stub).map_err(detour_failed)?;
            }
            Form::SlotGate { .. } => {
                call_stub(at, row.bytes, &far_jump(slot_gate as *const () as usize)).map_err(detour_failed)?;
            }
            Form::SlotClearEnd { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(slot_clear_end as *const () as usize)).map_err(detour_failed)?;
            }
            Form::WriterEnd { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(writer_end as *const () as usize)).map_err(detour_failed)?;
            }
            Form::GroupDispatchEnd { .. } => {
                super::call_sites::name(row.rva, row.name);
                call_stub(at, row.bytes, &far_jump(group_dispatch_end as *const () as usize)).map_err(detour_failed)?;
            }
            // Product builds verify the row and leave the call as it is: the
            // scope only feeds the diagnostics cross-check.
            #[cfg(not(feature = "diagnostics"))]
            Form::NonWriterScope { .. } => {}
            #[cfg(feature = "diagnostics")]
            Form::NonWriterScope { callee_rva, which } => {
                super::producer::set_non_writer(image_base, which, callee_rva);
                let hook = match which {
                    NonWriter::FirstUseResolve => super::producer::first_use_resolve_scope as *const () as usize,
                    NonWriter::AsyncSectionEnd => super::producer::section_end_scope as *const () as usize,
                };
                call_stub(at, row.bytes, &far_jump(hook)).map_err(detour_failed)?;
            }
            Form::PlaneCall { callee_rva } => {
                set_create_common_thunk(image_base + callee_rva);
                call_stub(at, row.bytes, &far_jump(plane_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::CpuWrittenCall { callee_rva } => {
                set_create_common_thunk(image_base + callee_rva);
                call_stub(at, row.bytes, &far_jump(cpu_written_create_common as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::WholeWriteCall { callee_rva } => {
                whole_write::set_callee(image_base + callee_rva);
                call_stub(at, row.bytes, &far_jump(whole_write::whole_write_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::HeldCall { callee_rva } => {
                whole_write::set_callee(image_base + callee_rva);
                call_stub(at, row.bytes, &far_jump(whole_write::held_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::OutputDepthCall { callee_rva } => {
                whole_write::set_callee(image_base + callee_rva);
                call_stub(at, row.bytes, &far_jump(whole_write::output_create as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::DecodeGate { import_rva, which, fetch } => {
                set_import(which, image_base + import_rva);
                match fetch {
                    Fetch::Call => call_stub(at, row.bytes, &far_jump(which.hook())),
                    Fetch::Load(reg) => call_stub(at, row.bytes, &reg.load(which.hook())),
                }
                .map_err(detour_failed)?;
            }
            Form::Photo(photo_row) => {
                super::call_sites::name(row.rva, row.name);
                let hook = photo::publish(image_base, photo_row);
                let patched = if row.bytes[0] == 0xE8 {
                    call_stub(at, row.bytes, &far_jump(hook))
                } else {
                    photo::tail(at, row.bytes, hook)
                };
                patched.map_err(detour_failed)?;
            }
            Form::LinearImage(image) => {
                if let ImageRow::Create { callee } | ImageRow::Rows { callee } = image {
                    set_create_common_thunk(image_base + callee);
                }
                let stub = [image.displaced(), &far_jump(image.hook())].concat();
                call_stub(at, row.bytes, &stub).map_err(detour_failed)?;
            }
            // The engine's cache write-back is not run: the copy replaces it.
            Form::FrameReady { facts, .. } => {
                set_ready(facts);
                call_stub(at, row.bytes, &far_jump(frame_ready as *const () as usize))
                    .map_err(detour_failed)?;
            }
        }
        Ok(std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec())
    }
}

/// Installs the seams on the image loaded at `image_base`, whose measured
/// identity is `observed`. Every row is checked (table, image, bytes in
/// memory) before the first byte is written.
///
/// The SRV route rows ([`super::views`], seam `create/texture-view`) go in
/// first and are put back when a create/release row refuses.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let views = super::views::install(image_base, observed)?;
    let unlock = match super::lock_install::install(image_base, observed) {
        Ok(unlock) => unlock,
        Err(refusal) => {
            views.undo();
            return Err(refusal);
        }
    };
    install_table(&table, image_base, observed).inspect_err(|_| {
        unlock.undo();
        views.undo();
    })
}

/// [`install`] over a given table.
pub fn install_table(
    table: &SiteTable,
    image_base: usize,
    observed: &ImageIdentity,
) -> Result<(), Refusal> {
    let mut rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM_CREATE, SEAM_RELEASE], REFUSALS, decode)?;
    shape_ok(&rows)?;
    number_descriptors(&mut rows)?;
    set_facts(image_base, query_facts(&rows).ok_or(BAD_ROW)?);
    super::slot_readback::set_facts(image_base, slot_facts(&rows).ok_or(BAD_ROW)?);
    super::slot_clear::set_facts(image_base, clear_facts(&rows).ok_or(BAD_ROW)?);
    super::producer::set_facts(image_base, producer_facts(&rows).ok_or(BAD_ROW)?);
    super::latest::set_facts(latest_facts(image_base, &rows).ok_or(BAD_ROW)?);
    super::staged::set_facts(staged_facts(image_base, &rows).ok_or(BAD_ROW)?);
    // SAFETY: a caller-supplied loaded image; the window is the row's few
    // bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // The detour (the only row with state beyond its bytes) goes last, so a
    // refusal of any other row leaves nothing to undo there.
    rows.sort_by_key(|row| matches!(row.form, Form::Release | Form::LatestReadbackPairs { .. }));
    let mut done: Vec<(usize, &[u8], Vec<u8>)> = Vec::with_capacity(rows.len());
    for row in &rows {
        // SAFETY: the bytes were just compared with the image and the title
        // has not started (the patch writers refuse otherwise).
        match unsafe { apply(image_base, row) } {
            Ok(new) => done.push((image_base + row.rva, row.bytes, new)),
            Err(refusal) => {
                for (at, old, new) in done.iter().rev() {
                    // SAFETY: the bytes this function wrote, put back.
                    let _ = unsafe { patch(*at, new, old) };
                }
                return Err(refusal);
            }
        }
    }
    Ok(())
}

/// The table carries exactly the contract's rows: one create, one release, one lazy-create tripwire, one
/// page-in arm entry (on create_common), the two tracker skips and the release skip, the three backing
/// calls (one callee), the two CPU address readbacks and their readiness gate, the texel-reader and
/// page-out tripwires (the counts are the constants below), the 12 creates without a CPU address (one
/// callee, one create) and the slot readback rows.
pub(super) fn shape_ok(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let count = |want: fn(&Form) -> bool| rows.iter().filter(|row| want(&row.form)).count();
    if count(|f| matches!(f, Form::Create { .. })) != 1
        || count(|f| matches!(f, Form::Release)) != 1
        || count(|f| matches!(f, Form::Tripwire)) != 1
        || count(|f| matches!(f, Form::QueuedArmDirect { create_rva: CREATE_COMMON_RVA })) != 1
        || count(|f| matches!(f, Form::Skip { .. })) != SKIP_SITES
        || count(|f| matches!(f, Form::BackingCall { callee_rva } if !own_backing_callee(*callee_rva))) != BACKING_SITES
        || count(|f| matches!(f, Form::CopiedBackingCall { .. })) != COPIED_BACKING_SITES
        || count(|f| matches!(f, Form::BackingCall { callee_rva: PLANE_CREATE_CALLEE })) != BACKING_COMMON_SITES
        || count(|f| matches!(f, Form::GpuCopiedCall { callee_rva: PLANE_CREATE_CALLEE })) != 1
        || count(|f| matches!(f, Form::BackingCall { callee_rva: TEXTURE_BACKING_CREATE_CALLEE })) != BACKING_TEXTURE_SITES
        || count(|f| matches!(f, Form::CpuAddressReadback { .. })) != CPU_ADDRESS_SITES
        || count(|f| matches!(f, Form::ReadinessGate { .. })) != GATE_SITES
        || count(|f| matches!(f, Form::CpuTexelReaderTripwire { .. })) != CPU_TEXEL_READER_SITES
        || count(|f| matches!(f, Form::QueryRecordCreate { .. })) != QUERY_RECORD_SITES
        || count(|f| matches!(f, Form::QueryRecordWriteEnd { .. })) != QUERY_RECORD_SITES
        || count(|f| matches!(f, Form::QueryRecordReader { .. })) != QUERY_RECORD_SITES
        || count(|f| matches!(f, Form::PageOutTripwire { .. })) != PAGE_OUT_SITES
        || count(|f| matches!(f, Form::SlotReadbackCreate { .. })) != SLOT_CREATE_SITES
        || count(|f| matches!(f, Form::SlotWriteEnd { .. })) != SLOT_WRITE_END_SITES
        || count(|f| matches!(f, Form::SlotGate { .. })) != SLOT_GATE_SITES
        || count(|f| matches!(f, Form::SlotClearEnd { .. })) != SLOT_CLEAR_SITES
        || count(|f| matches!(f, Form::WriterEnd { .. })) != WRITER_SITES
        || count(|f| matches!(f, Form::GroupDispatchEnd { .. })) != GROUP_DISPATCH_SITES
        || count(|f| matches!(f, Form::NonWriterScope { which: NonWriter::FirstUseResolve, .. })) != 1
        || count(|f| matches!(f, Form::NonWriterScope { which: NonWriter::AsyncSectionEnd, .. })) != 1
        || count(|f| matches!(f, Form::PlaneCall { callee_rva: PLANE_CREATE_CALLEE })) != PLANE_CALL_SITES
        || count(|f| matches!(f, Form::CpuWrittenCall { callee_rva: PLANE_CREATE_CALLEE })) != CPU_WRITTEN_SITES
        || count(|f| matches!(f, Form::CpuWrittenCall { .. })) != CPU_WRITTEN_SITES
        || count(|f| matches!(f, Form::WholeWriteCall { callee_rva: whole_write::CALLEE })) != 1
        || count(|f| matches!(f, Form::WholeWriteCall { .. })) != 1
        || count(|f| matches!(f, Form::HeldCall { callee_rva: whole_write::CALLEE })) != 1
        || count(|f| matches!(f, Form::HeldCall { .. })) != 1
        || count(|f| matches!(f, Form::OutputDepthCall { callee_rva: whole_write::CALLEE })) != 1
        || count(|f| matches!(f, Form::OutputDepthCall { .. })) != 1
        || count(|f| matches!(f, Form::FrameReady { .. })) != FRAME_READY_SITES
        || count(|f| matches!(f, Form::DecodeGate { .. })) != DECODE_GATE_SITES
        || count(|f| matches!(f, Form::DecodeGate { which: Decode::DoFrame, .. })) != 1
        || count(|f| matches!(f, Form::DecodeGate { fetch: Fetch::Load(_), .. })) != plane_gate::LOAD_SITES
        || count(|f| matches!(f, Form::Photo(_))) != photo::SITES
        || count(|f| matches!(f, Form::Photo(PhotoRow::Item { .. }))) != 2
        || count(|f| matches!(f, Form::Photo(PhotoRow::Copy { .. }))) != 2
        || count(|f| matches!(f, Form::LinearImage(ImageRow::State { .. }))) != linear_image::STATE_SITES
        || count(|f| matches!(f, Form::LinearImage(ImageRow::Create { callee: PLANE_CREATE_CALLEE }))) != linear_image::CREATE_SITES
        || count(|f| matches!(f, Form::LinearImage(ImageRow::Rows { callee: PLANE_CREATE_CALLEE }))) != linear_image::ROWS_SITES
        || count(|f| matches!(f, Form::LinearImage(_))) != linear_image::STATE_SITES + linear_image::CREATE_SITES + linear_image::ROWS_SITES
        || count(|f| matches!(f, Form::LinearComputerCall { callee_rva: COMPUTER_BUILDER })) != CPU_SOURCE_SITES + RAMP_SITES
        || count(|f| matches!(f, Form::CpuTexelDescriptor { .. })) != DESCRIPTOR_SITES
        || count(|f| matches!(f, Form::CpuTexelCall { .. })) != RAMP_SITES
        || count(|f| matches!(f, Form::LinearSwizzle)) != SWIZZLE_SITES
        || count(|f| matches!(f, Form::CpuTexelSource)) != CPU_SOURCE_SITES
        || count(|f| matches!(f, Form::LatestReadbackCreate { .. })) != LATEST_SITES
        || count(|f| matches!(f, Form::LatestReadbackPairs { .. })) != LATEST_PAIR_SITES
        || count(|f| matches!(f, Form::StagedReadbackCreate { .. })) != STAGED_SITES
        || count(|f| matches!(f, Form::StagedReadbackPairing { .. })) != STAGED_SITES
    {
        return Err(BAD_ROW);
    }
    let address_callees_ok = rows.iter().all(|row| match row.form {
        Form::CpuAddressReadback { callee_rva }
        | Form::QueryRecordReader { callee_rva, .. }
        | Form::CpuTexelReaderTripwire { callee_rva }
        | Form::PageOutTripwire { callee_rva }
        | Form::CpuTexelDescriptor { callee_rva, .. }
        | Form::CpuTexelCall { callee_rva } => callee_rva == CPU_ADDRESS_CALLEE,
        _ => true,
    });
    if !address_callees_ok || slot_facts(rows).is_none()
        || clear_facts(rows).is_none()
        || producer_facts(rows).is_none()
    {
        return Err(BAD_ROW);
    }
    let mut callees = rows.iter().filter_map(|row| match row.form {
        Form::BackingCall { callee_rva } if !own_backing_callee(callee_rva) => Some(callee_rva),
        Form::CopiedBackingCall { callee_rva } => Some(callee_rva),
        _ => None,
    });
    let first = callees.next();
    if callees.any(|callee| Some(callee) != first) {
        return Err(BAD_ROW);
    }
    let mut latest = rows.iter().filter_map(|row| match row.form {
        Form::LatestReadbackCreate { callee_rva, class, bind } => Some((callee_rva, class, bind)),
        _ => None,
    });
    let first = latest.next();
    if latest.any(|facts| Some(facts) != first) {
        return Err(BAD_ROW);
    }
    let mut creates = rows.iter().filter_map(|row| match row.form {
        Form::StagedReadbackCreate { callee_rva, class, bind, staged_class } => Some((callee_rva, class, bind, staged_class)),
        _ => None,
    });
    let first = creates.next();
    let mut pairings = rows.iter().filter_map(|row| match row.form {
        Form::StagedReadbackPairing { callee_rva, staging } => Some((callee_rva, staging)),
        _ => None,
    });
    let first_pairing = pairings.next();
    if creates.any(|facts| Some(facts) != first) || pairings.any(|facts| Some(facts) != first_pairing) {
        return Err(BAD_ROW);
    }
    Ok(())
}

/// The masks' facts (absolute callees), from its rows (one statement
/// per form: `shape_ok` checked).
pub(super) fn staged_facts(image_base: usize, rows: &[Row<'_>]) -> Option<StagedFacts> {
    let (create, class, bind, staged_class) = rows.iter().find_map(|row| match row.form {
        Form::StagedReadbackCreate { callee_rva, class, bind, staged_class } => Some((callee_rva, class, bind, staged_class)),
        _ => None,
    })?;
    let (pairing, staging) = rows.iter().find_map(|row| match row.form {
        Form::StagedReadbackPairing { callee_rva, staging } => Some((callee_rva, staging)),
        _ => None,
    })?;
    Some(StagedFacts {
        create: image_base + create,
        pairing: image_base + pairing,
        class,
        bind,
        staged_class,
        staging,
    })
}

/// A backing-call callee with its own hook (create_common's thunk, the
/// texture backing create); every other backing row shares one callee.
const fn own_backing_callee(callee_rva: usize) -> bool {
    callee_rva == PLANE_CREATE_CALLEE || callee_rva == TEXTURE_BACKING_CREATE_CALLEE
}

/// The exposure creates' facts (absolute callee), from their rows (one
/// callee, one statement: `shape_ok` checked).
pub(super) fn latest_facts(image_base: usize, rows: &[Row<'_>]) -> Option<CreateFacts> {
    rows.iter().find_map(|row| match row.form {
        Form::LatestReadbackCreate { callee_rva, class, bind } => {
            Some(CreateFacts { callee: image_base + callee_rva, class, bind })
        }
        _ => None,
    })
}

/// Offline audit of the compiled-in rows against `image` (read-only): the
/// same decode, shape and byte checks as [`install_table`], no patch.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("texture", BAD_TABLE);
    };
    crate::audit::run(
        "texture",
        &table,
        image,
        observed,
        &[SEAM_CREATE, SEAM_RELEASE],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        shape_ok,
    )
}
