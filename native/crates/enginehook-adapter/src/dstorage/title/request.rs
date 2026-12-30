//! The console `DSTORAGE_REQUEST` (72 bytes) the engine's request builder
//! hands the queue, decoded once into the read the queue performs. The options
//! are the engine's own statement of the codec (it sets them from the range
//! entry); nothing here looks at the bytes being read.

use std::ffi::c_void;

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;

/// The request as the engine lays it out.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ConsoleRequest {
    /// `DSTORAGE_REQUEST_OPTIONS`.
    pub options: u64,
    /// Destination pointer (or page array when bit 21 is set).
    pub destination: *mut u8,
    /// Page offset of the page-array form; unused for a pointer destination.
    pub page_offset: u64,
    pub destination_size: u32,
    /// `IDStorageFileX*`.
    pub file: *mut c_void,
    pub offset: u64,
    pub source_size: u32,
    /// BCPack bytes after zlib; only with zlib + BCPack.
    pub intermediate_size: u32,
    pub tag: u64,
    pub name: *const u8,
}

const _: () = assert!(size_of::<ConsoleRequest>() == 0x48);
const _: () = assert!(std::mem::offset_of!(ConsoleRequest, destination_size) == 0x18);
const _: () = assert!(std::mem::offset_of!(ConsoleRequest, file) == 0x20);
const _: () = assert!(std::mem::offset_of!(ConsoleRequest, source_size) == 0x30);
const _: () = assert!(std::mem::offset_of!(ConsoleRequest, intermediate_size) == 0x34);

/// Option bits.
pub mod options {
    pub const ZLIB: u64 = 1;
    pub const BCPACK: u64 = 0xF << 1;
    pub const SWIZZLE: u64 = 0xFFFF << 5;
    pub const PAGE_DESTINATION: u64 = 1 << 21;
    /// Bits 22 and 23: the title sets neither.
    pub const BITS_22_23: u64 = 0b11 << 22;
    pub const RESERVED: u64 = !((1 << 24) - 1);
}

/// `BcpackMode` outside BC1..BC7 (the builder writes only the entry nibble
/// `T < 8`; `0` is no BCPack).
pub const BCPACK_MODE: Refusal = Refusal::new("dstorage-bcpack-mode-unknown");
/// A BCPack destination that is not a whole number of its BC blocks.
pub const BCPACK_DESTINATION_SIZE: Refusal = Refusal::new("dstorage-bcpack-destination-size");
pub const SWIZZLE_UNPORTED: Refusal = Refusal::new("dstorage-swizzle-mode-unported");
pub const PAGE_DESTINATION_UNPORTED: Refusal = Refusal::new("dstorage-page-destination-unported");
pub const BITS_22_23_UNPORTED: Refusal = Refusal::new("dstorage-options-bits-22-23-unported");
pub const RESERVED_OPTIONS: Refusal = Refusal::new("dstorage-reserved-options");
pub const INTERMEDIATE_SIZE: Refusal = Refusal::new("dstorage-intermediate-size");
pub const PLAIN_SIZE_MISMATCH: Refusal = Refusal::new("dstorage-plain-size-mismatch");
pub const NULL_DESTINATION: Refusal = Refusal::new("dstorage-null-destination");

/// How the source bytes become the destination bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// The source lands in the destination as read.
    Plain,
    /// RFC 1950 stream inflated into the destination.
    Zlib,
    /// BCPack stream of BC format `bc` (1..=7) unpacked into the destination
    /// as plain BCn blocks ([`super::bcpack`]).
    Bcpack { bc: u8 },
    /// RFC 1950 stream whose inflated bytes are a BCPack stream of BC format
    /// `bc`, unpacked into the destination (the console's order).
    ZlibBcpack { bc: u8 },
    /// One LZ4 block of a re-encoded archive piece, decoded into the
    /// destination (never stated by the title: the `pieces` store's entry,
    /// [`crate::dstorage::piece_store::pieces`]).
    Lz4,
}

impl Codec {
    /// The codec's stable code in the converted-asset key: plain `0` and
    /// zlib `1` (the former key byte), BCPack `0x10 | bc`, zlib + BCPack
    /// `0x20 | bc`.
    pub fn code(self) -> u8 {
        match self {
            Codec::Plain => 0,
            Codec::Zlib => 1,
            Codec::Bcpack { bc } => 0x10 | bc,
            Codec::ZlibBcpack { bc } => 0x20 | bc,
            Codec::Lz4 => 2,
        }
    }

    /// The codec of a [`Self::code`] (the converted-asset list's byte), or
    /// `None` for a code no codec has.
    pub fn of_code(code: u8) -> Option<Codec> {
        match code {
            0 => Some(Codec::Plain),
            1 => Some(Codec::Zlib),
            0x11..=0x17 => Some(Codec::Bcpack { bc: code & 0xF }),
            0x21..=0x27 => Some(Codec::ZlibBcpack { bc: code & 0xF }),
            _ => None,
        }
    }
}

/// One read, decoded once at `EnqueueRequest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    pub codec: Codec,
    pub offset: u64,
    pub source_size: u32,
    pub destination: *mut u8,
    pub destination_size: u32,
}

/// Decodes `request` (its file is checked by the caller). Every shape this
/// phase does not port is a named refusal.
pub fn decode(request: &ConsoleRequest) -> Result<Read, Refusal> {
    let o = request.options;
    if o & options::PAGE_DESTINATION != 0 {
        return Err(PAGE_DESTINATION_UNPORTED);
    }
    if o & options::BITS_22_23 != 0 {
        return Err(BITS_22_23_UNPORTED);
    }
    if o & options::RESERVED != 0 {
        return Err(RESERVED_OPTIONS);
    }
    if o & options::SWIZZLE != 0 {
        return Err(SWIZZLE_UNPORTED);
    }
    if request.destination.is_null() || request.destination_size == 0 || request.source_size == 0 {
        return Err(NULL_DESTINATION);
    }
    // The builder never writes `+0x34` (zeroed): the intermediate BCPack stream
    // ends where its zlib stream ends. A stated size is a shape this build does
    // not produce.
    if request.intermediate_size != 0 {
        return Err(INTERMEDIATE_SIZE);
    }
    let zlib = o & options::ZLIB != 0;
    let codec = match ((o & options::BCPACK) >> 1) as u8 {
        0 if zlib => Codec::Zlib,
        0 => Codec::Plain,
        bc @ 1..=7 => {
            let block = if matches!(bc, 1 | 4) { 8 } else { 16 };
            if request.destination_size % block != 0 {
                return Err(BCPACK_DESTINATION_SIZE);
            }
            if zlib { Codec::ZlibBcpack { bc } } else { Codec::Bcpack { bc } }
        }
        _ => return Err(BCPACK_MODE),
    };
    if codec == Codec::Plain && request.source_size != request.destination_size {
        return Err(PLAIN_SIZE_MISMATCH);
    }
    Ok(Read {
        codec,
        offset: request.offset,
        source_size: request.source_size,
        destination: request.destination,
        destination_size: request.destination_size,
    })
}

/// Stops `request` at `EnqueueRequest` with `refusal` and every field the
/// engine stated, plus the engine chain that built it: the log alone names
/// the request and its call site.
#[cold]
#[inline(never)]
#[track_caller]
pub fn refuse_request(request: &ConsoleRequest, refusal: Refusal) -> ! {
    count!(crate::dstorage::REFUSED);
    let o = request.options;
    let frames = enginehook_seam::stack::title_chain_here(10);
    let file = super::com::our_file(request.file).map(super::com::File::identity);
    stop_with(
        crate::dstorage::SEAM_READ,
        refusal,
        &[
            ("options", hex(o)),
            ("zlib", Value::Bool(o & options::ZLIB != 0)),
            ("bcpack_mode", Value::U((o & options::BCPACK) >> 1)),
            ("swizzle_mode", Value::U((o & options::SWIZZLE) >> 5)),
            ("file", hex(request.file as u64)),
            ("file_identity", file.map_or(Value::Name("foreign"), hex)),
            ("source_offset", hex(request.offset)),
            ("source_size", Value::U(u64::from(request.source_size))),
            ("intermediate_size", Value::U(u64::from(request.intermediate_size))),
            ("destination", hex(request.destination as u64)),
            ("destination_size", Value::U(u64::from(request.destination_size))),
            ("page_offset", hex(request.page_offset)),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}

/// Stops a decoded `read` of the archive `file_identity` that failed to land
/// with `refusal` and its fields (the batch did not complete).
#[cold]
#[inline(never)]
#[track_caller]
pub fn refuse_read(read: &Read, file_identity: Option<u64>, refusal: Refusal) -> ! {
    count!(crate::dstorage::REFUSED);
    let frames = enginehook_seam::stack::title_chain_here(10);
    let (codec, bc) = match read.codec {
        Codec::Plain => ("plain", 0),
        Codec::Zlib => ("zlib", 0),
        Codec::Bcpack { bc } => ("bcpack", bc),
        Codec::ZlibBcpack { bc } => ("zlib-bcpack", bc),
        Codec::Lz4 => ("lz4", 0),
    };
    stop_with(
        crate::dstorage::SEAM_READ,
        refusal,
        &[
            ("codec", Value::Name(codec)),
            ("bc", Value::U(u64::from(bc))),
            ("file_identity", file_identity.map_or(Value::Name("none"), hex)),
            ("source_offset", hex(read.offset)),
            ("source_size", Value::U(u64::from(read.source_size))),
            ("destination", hex(read.destination as u64)),
            ("destination_size", Value::U(u64::from(read.destination_size))),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}
