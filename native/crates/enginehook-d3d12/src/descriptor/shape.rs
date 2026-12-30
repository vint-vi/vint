//! The one view decode table: (view kind, dimension) -> the resource kind a
//! D3D12 view needs and the words of its desc that name the array slices,
//! mips and plane; (format family) -> the host format and, for a buffer view,
//! its element. Every view create decodes through it: the SRV/UAV/RTV/DSV
//! slots ([`super::view`]), the arena node views ([`super::node_view`],
//! [`super::node_uav`]), the view words ([`super::view_word`]) and the
//! resource check ([`super::compat`]).
//!
//! The rows are the D3D12 desc unions (`D3D12_*_VIEW_DESC_0`): a row says
//! which `u32` word of the union holds the first mip, the mip count, the
//! first slice, the slice count and the plane. Decoding is one index into a
//! `const` row and a few word loads: no allocation, no hashing, no lookup
//! beyond the row. Views are created when the engine creates or updates a
//! resource, never per draw.
//!
//! Every dimension D3D12 defines has a row. A dimension with no row is
//! `descriptor-view-dimension`; every other inexact shape keeps its own name
//! (format, flags, mapping, raw shape, structured format, buffer element,
//! counter here; mips, slices, plane, samples and format family against the
//! resource in [`super::compat`]).

use enginehook_contract::texture::{buffer_view_format, host_format};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC_0, D3D12_RENDER_TARGET_VIEW_DESC,
    D3D12_RENDER_TARGET_VIEW_DESC_0, D3D12_RESOURCE_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// A format with no `host_format` row (incl. UNKNOWN), or for a typed buffer
/// SRV no `buffer_view_format` row.
pub const VIEW_FORMAT: &str = "descriptor-view-format";
/// A structured buffer view (stride != 0) with a typed format: D3D12 rejects it.
pub const VIEW_STRUCTURED_FORMAT: &str = "descriptor-view-structured-format";
/// A raw buffer view with a stride or a format other than `R32_TYPELESS`:
/// D3D12 rejects it.
pub const VIEW_RAW: &str = "descriptor-view-raw-shape";
/// A typed buffer view whose format has no buffer element (block, depth,
/// packed, video, typeless and sRGB formats): no typed buffer view of it exists.
pub const BUFFER_FORMAT: &str = "descriptor-view-buffer-format";
/// A view dimension D3D12 does not define for the view kind (no row).
pub const VIEW_DIMENSION: &str = "descriptor-view-dimension";
/// An SRV component mapping D3D12 rejects.
pub const VIEW_MAPPING: &str = "descriptor-view-mapping";
/// Buffer or DSV flags outside the D3D12 set.
pub const VIEW_FLAGS: &str = "descriptor-view-flags";
/// A UAV counter (resource or offset): the engine passes none.
pub const UAV_COUNTER: &str = "descriptor-uav-counter";

/// `D3D12_RESOURCE_DIMENSION`.
pub const RES_BUFFER: i32 = 1;
pub const RES_1D: i32 = 2;
pub const RES_2D: i32 = 3;
pub const RES_3D: i32 = 4;

/// "Every remaining" in a D3D12 mip or slice count.
pub const REST: u32 = u32::MAX;

/// The engine's "every slice" array count: the request builder stamps the
/// all-subresources mask `0xFFF` into the request's slice count and the view
/// record carries it into the desc's `ArraySize`. D3D12 has no all-slices
/// sentinel for `ArraySize`, so the count is computed ([`all_slices`]).
pub const ALL_SLICES: u32 = 0xFFF;

/// `D3D12_BUFFER_SRV_FLAG_RAW` / `D3D12_BUFFER_UAV_FLAG_RAW`.
pub const BUFFER_RAW: i32 = 1;
/// `DXGI_FORMAT_R32_TYPELESS`: the format of a raw view.
pub const R32_TYPELESS: i32 = 39;
/// `D3D12_SHADER_COMPONENT_MAPPING_ALWAYS_SET_BIT_AVOIDING_ZEROMEM_MISTAKES`.
const MAPPING_ALWAYS_SET: u32 = 1 << 12;
/// `D3D12_DSV_FLAG_READ_ONLY_DEPTH | D3D12_DSV_FLAG_READ_ONLY_STENCIL`.
const DSV_FLAGS: i32 = 3;

/// The four view kinds, each with its own dimension enumeration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Srv,
    Uav,
    Rtv,
    Dsv,
}

/// A row field that is absent.
pub const NO: u8 = u8::MAX;

/// One dimension of one view kind: the resource kind it needs and the union
/// words (index in `u32`s) that hold its subresource range. An absent mip
/// count with a first mip is a single mip; an absent slice range is every
/// slice; a cube row counts its slices in cubes (6 faces each; with no count
/// word it is one cube).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub resource: i32,
    pub ms: bool,
    pub cube: bool,
    pub mip_first: u8,
    pub mip_count: u8,
    pub slice_first: u8,
    pub slice_count: u8,
    pub plane: u8,
}

impl Row {
    const fn of(resource: i32) -> Self {
        Row { resource, ms: false, cube: false, mip_first: NO, mip_count: NO, slice_first: NO, slice_count: NO, plane: NO }
    }
    const fn mips(mut self, first: u8, count: u8) -> Self {
        self.mip_first = first;
        self.mip_count = count;
        self
    }
    const fn slices(mut self, first: u8, count: u8) -> Self {
        self.slice_first = first;
        self.slice_count = count;
        self
    }
    const fn plane(mut self, word: u8) -> Self {
        self.plane = word;
        self
    }
    const fn ms(mut self) -> Self {
        self.ms = true;
        self
    }
    const fn cube(mut self) -> Self {
        self.cube = true;
        self
    }
}

const BUFFER: Row = Row::of(RES_BUFFER);

/// `D3D12_SRV_DIMENSION` 0..=10 (11, the acceleration structure, names no
/// resource: `view::rtas_srv_desc`).
pub const SRV: [Option<Row>; 11] = [
    None,
    Some(BUFFER),
    Some(Row::of(RES_1D).mips(0, 1)),
    Some(Row::of(RES_1D).mips(0, 1).slices(2, 3)),
    Some(Row::of(RES_2D).mips(0, 1).plane(2)),
    Some(Row::of(RES_2D).mips(0, 1).slices(2, 3).plane(4)),
    Some(Row::of(RES_2D).ms()),
    Some(Row::of(RES_2D).ms().slices(0, 1)),
    Some(Row::of(RES_3D).mips(0, 1)),
    Some(Row::of(RES_2D).mips(0, 1).cube()),
    Some(Row::of(RES_2D).mips(0, 1).slices(2, 3).cube()),
];

/// `D3D12_UAV_DIMENSION` 0..=8; the 3D row's slices are the W slices at the
/// mip.
pub const UAV: [Option<Row>; 9] = [
    None,
    Some(BUFFER),
    Some(Row::of(RES_1D).mips(0, NO)),
    Some(Row::of(RES_1D).mips(0, NO).slices(1, 2)),
    Some(Row::of(RES_2D).mips(0, NO).plane(1)),
    Some(Row::of(RES_2D).mips(0, NO).slices(1, 2).plane(3)),
    Some(Row::of(RES_2D).ms()),
    Some(Row::of(RES_2D).ms().slices(0, 1)),
    Some(Row::of(RES_3D).mips(0, NO).slices(1, 2)),
];

/// `D3D12_RTV_DIMENSION` 0..=8: the UAV union's layout.
pub const RTV: [Option<Row>; 9] = UAV;

/// `D3D12_DSV_DIMENSION` 0..=6; a DSV binds every plane.
pub const DSV: [Option<Row>; 7] = [
    None,
    Some(Row::of(RES_1D).mips(0, NO)),
    Some(Row::of(RES_1D).mips(0, NO).slices(1, 2)),
    Some(Row::of(RES_2D).mips(0, NO)),
    Some(Row::of(RES_2D).mips(0, NO).slices(1, 2)),
    Some(Row::of(RES_2D).ms()),
    Some(Row::of(RES_2D).ms().slices(0, 1)),
];

/// The row of `kind`'s `dimension`.
#[inline]
pub fn row(kind: Kind, dimension: i32) -> Option<&'static Row> {
    let table: &'static [Option<Row>] = match kind {
        Kind::Srv => &SRV,
        Kind::Uav => &UAV,
        Kind::Rtv => &RTV,
        Kind::Dsv => &DSV,
    };
    usize::try_from(dimension).ok().and_then(|d| table.get(d)).and_then(Option::as_ref)
}

/// One view decoded: the resource kind it needs and the subresources it
/// names. `count == u32::MAX` is every remaining one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub resource: i32,
    pub format: i32,
    pub multisampled: bool,
    pub mip_first: u32,
    pub mip_count: u32,
    /// Array slices, or for a 3D view the depth slices at `mip_first`.
    pub slice_first: u32,
    pub slice_count: u32,
    pub plane: u32,
}

/// A D3D12 view desc: its kind, format, dimension and union words.
pub trait ViewDesc: Copy {
    const KIND: Kind;
    /// The union's size in `u32` words.
    const WORDS: u8;
    fn format(&self) -> i32;
    fn dimension(&self) -> i32;
    fn set_format(&mut self, format: i32);
    /// The union's first word.
    fn union(&self) -> *const u32;
    fn union_mut(&mut self) -> *mut u32;
}

macro_rules! view_desc {
    ($desc:ty, $union:ty, $kind:expr) => {
        impl ViewDesc for $desc {
            const KIND: Kind = $kind;
            const WORDS: u8 = (core::mem::size_of::<$union>() / 4) as u8;
            #[inline]
            fn format(&self) -> i32 {
                self.Format.0
            }
            #[inline]
            fn dimension(&self) -> i32 {
                self.ViewDimension.0
            }
            #[inline]
            fn set_format(&mut self, format: i32) {
                self.Format = DXGI_FORMAT(format);
            }
            #[inline]
            fn union(&self) -> *const u32 {
                core::ptr::addr_of!(self.Anonymous).cast()
            }
            #[inline]
            fn union_mut(&mut self) -> *mut u32 {
                core::ptr::addr_of_mut!(self.Anonymous).cast()
            }
        }
    };
}

view_desc!(D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, Kind::Srv);
view_desc!(D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0, Kind::Uav);
view_desc!(D3D12_RENDER_TARGET_VIEW_DESC, D3D12_RENDER_TARGET_VIEW_DESC_0, Kind::Rtv);
view_desc!(D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC_0, Kind::Dsv);

/// Union word `i` of `d` (0 past the union: no row names one).
#[inline]
pub fn word<D: ViewDesc>(d: &D, i: u8) -> u32 {
    if i >= D::WORDS {
        return 0;
    }
    // SAFETY: `i` is inside the union, which is at least 4-byte aligned.
    unsafe { d.union().add(usize::from(i)).read() }
}

#[inline]
fn set_word<D: ViewDesc>(d: &mut D, i: u8, value: u32) {
    if i < D::WORDS {
        // SAFETY: as in [`word`].
        unsafe { d.union_mut().add(usize::from(i)).write(value) }
    }
}

/// The row of a desc.
#[inline]
pub fn row_of<D: ViewDesc>(d: &D) -> Option<&'static Row> {
    row(D::KIND, d.dimension())
}

/// The span of a view desc (`None`: a dimension with no row).
pub fn span<D: ViewDesc>(d: &D) -> Option<Span> {
    let row = row_of(d)?;
    let mut s = Span { resource: row.resource, format: d.format(), multisampled: row.ms, mip_count: 1, slice_count: REST, ..Default::default() };
    if row.mip_first != NO {
        s.mip_first = word(d, row.mip_first);
        if row.mip_count != NO {
            s.mip_count = word(d, row.mip_count);
        }
    }
    match (row.cube, row.slice_count) {
        (true, NO) => (s.slice_first, s.slice_count) = (0, 6),
        (true, count) => {
            let cubes = word(d, count);
            s.slice_first = word(d, row.slice_first);
            s.slice_count = if cubes == REST { REST } else { cubes.saturating_mul(6) };
        }
        (false, NO) => {}
        (false, count) => (s.slice_first, s.slice_count) = (word(d, row.slice_first), word(d, count)),
    }
    if row.plane != NO {
        s.plane = word(d, row.plane);
    }
    Some(s)
}

/// `count`, or for [`ALL_SLICES`] the slices from `first` to the end of
/// `total` (0 when `first` is past it: the check names it).
fn rest(first: u32, count: u32, total: u16) -> u32 {
    if count == ALL_SLICES { u32::from(total.max(1)).saturating_sub(first) } else { count }
}

/// Resolves [`ALL_SLICES`] in an array view's slice count against the
/// resource's own desc (cube arrays: the remaining whole cubes). 3D views
/// count W slices and are left as they are. Device-free.
pub fn all_slices<D: ViewDesc>(d: &mut D, res: &D3D12_RESOURCE_DESC) {
    let Some(row) = row_of(d) else { return };
    if row.slice_count == NO || row.resource == RES_3D || word(d, row.slice_count) != ALL_SLICES {
        return;
    }
    let left = rest(word(d, row.slice_first), ALL_SLICES, res.DepthOrArraySize);
    set_word(d, row.slice_count, if row.cube { left / 6 } else { left });
}

/// View-specific bits of a format (the family and element size are
/// [`super::compat::class`]): a typed buffer element, the numeric class the
/// view word carries, and the plane a depth-stencil plane format reads.
const F_BUFFER: u8 = 1;
const F_UINT: u8 = 2;
const F_SINT: u8 = 4;
const F_PLANE0: u8 = 8;
const F_PLANE1: u8 = 16;

const FORMATS: usize = 116;

const fn format_bits() -> [u8; FORMATS] {
    let mut t = [0u8; FORMATS];
    // DXGI buffer formats: 1..=18, 23..=43, 48..=65, without the typeless
    // ones and R8G8B8A8_UNORM_SRGB (29), which no typed buffer view takes. A
    // raw view's R32_TYPELESS (39) is not a typed element.
    let mut c = 1;
    while c < 66 {
        let none = matches!(c, 1 | 5 | 9 | 15 | 23 | 27 | 29 | 33 | 39 | 48 | 53 | 60);
        if (c <= 18 || (c >= 23 && c <= 43) || c >= 48) && !none {
            t[c] = F_BUFFER;
        }
        c += 1;
    }
    let uint = [3, 7, 12, 17, 25, 30, 36, 42, 50, 57, 62];
    let mut i = 0;
    while i < uint.len() {
        t[uint[i]] |= F_UINT;
        i += 1;
    }
    let sint = [4, 8, 14, 18, 32, 38, 43, 52, 59, 64];
    i = 0;
    while i < sint.len() {
        t[sint[i]] |= F_SINT;
        i += 1;
    }
    // R32_FLOAT_X8X24_TYPELESS, R24_UNORM_X8_TYPELESS: depth plane;
    // X32_TYPELESS_G8X24_UINT, X24_TYPELESS_G8_UINT: stencil plane.
    t[21] |= F_PLANE0;
    t[46] |= F_PLANE0;
    t[22] |= F_PLANE1;
    t[47] |= F_PLANE1;
    t
}

static FORMAT_BITS: [u8; FORMATS] = format_bits();

#[inline]
fn bits(format: i32) -> u8 {
    usize::try_from(format).ok().and_then(|f| FORMAT_BITS.get(f)).copied().unwrap_or(0)
}

/// Bytes per element of a typed buffer view's DXGI format.
#[inline]
pub fn element_bytes(format: i32) -> Option<u64> {
    if bits(format) & F_BUFFER == 0 {
        return None;
    }
    super::compat::class(format).map(|(_, bytes)| u64::from(bytes))
}

/// The numeric class of a typed buffer format: (integer, signed).
#[inline]
pub fn numeric(format: i32) -> (bool, bool) {
    let b = bits(format);
    (b & (F_UINT | F_SINT) != 0, b & F_SINT != 0)
}

/// The plane a depth-stencil plane format reads (`None`: not a plane format).
#[inline]
pub fn format_plane(format: i32) -> Option<u32> {
    match bits(format) & (F_PLANE0 | F_PLANE1) {
        F_PLANE0 => Some(0),
        F_PLANE1 => Some(1),
        _ => None,
    }
}

/// One buffer view's element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    /// A typed view of this many bytes per element.
    Typed(u64),
    /// `R32_TYPELESS` + RAW: 4-byte words.
    Raw,
    /// `UNKNOWN` + a stride.
    Structured(u32),
}

impl Element {
    /// The bytes one element covers.
    pub fn bytes(self) -> u64 {
        match self {
            Element::Typed(bytes) => bytes,
            Element::Raw => 4,
            Element::Structured(stride) => u64::from(stride),
        }
    }
}

/// The element of a buffer view's (format, flags, stride). Device-free.
#[inline]
pub fn buffer_element(format: i32, flags: i32, stride: u32) -> Result<Element, &'static str> {
    if flags & !BUFFER_RAW != 0 {
        return Err(VIEW_FLAGS);
    }
    match (flags & BUFFER_RAW != 0, stride) {
        (true, 0) if format == R32_TYPELESS => Ok(Element::Raw),
        (true, _) => Err(VIEW_RAW),
        (false, 0) => element_bytes(format).map(Element::Typed).ok_or(BUFFER_FORMAT),
        (false, stride) if format == 0 => Ok(Element::Structured(stride)),
        (false, _) => Err(VIEW_STRUCTURED_FORMAT),
    }
}

/// The host format of a texture view (or an RTV/DSV): the portable row.
#[inline]
pub fn host(format: i32) -> Result<i32, &'static str> {
    u32::try_from(format).ok().and_then(host_format).map(|f| f as i32).ok_or(VIEW_FORMAT)
}

/// The host format of a buffer view of `kind` and its element: typed SRVs
/// take the buffer-view row (the 96-bit `R32G32B32` family), every other
/// typed view the portable row; raw views keep `R32_TYPELESS`, structured
/// ones `UNKNOWN`.
#[inline]
pub fn buffer(kind: Kind, format: i32, flags: i32, stride: u32) -> Result<(i32, Element), &'static str> {
    let structured = flags & BUFFER_RAW == 0 && stride != 0;
    let host = match (structured, kind) {
        (true, _) => format,
        (false, Kind::Srv) => {
            u32::try_from(format).ok().and_then(buffer_view_format).map(|f| f as i32).ok_or(VIEW_FORMAT)?
        }
        (false, _) => host(format)?,
    };
    Ok((host, buffer_element(format, flags, stride)?))
}

/// Whether D3D12 accepts an SRV component mapping.
#[inline]
pub fn mapping_ok(mapping: u32) -> bool {
    mapping & !0x1FFF == 0 && mapping & MAPPING_ALWAYS_SET != 0 && (0..4).all(|c| (mapping >> (3 * c)) & 7 <= 5)
}

/// The checked native SRV desc of the engine's desc. Device-free.
pub fn srv_desc(raw: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> Result<D3D12_SHADER_RESOURCE_VIEW_DESC, &'static str> {
    row_of(raw).ok_or(VIEW_DIMENSION)?;
    let mut desc = *raw;
    if let Some(arm) = raw.arm() {
        desc.Format = DXGI_FORMAT(raw.native_format(&arm)?);
        return Ok(desc);
    }
    desc.Format = DXGI_FORMAT(host(raw.Format.0)?);
    if !mapping_ok(raw.Shader4ComponentMapping) {
        return Err(VIEW_MAPPING);
    }
    Ok(desc)
}

/// The checked native UAV desc. Device-free.
pub fn uav_desc(raw: &D3D12_UNORDERED_ACCESS_VIEW_DESC) -> Result<D3D12_UNORDERED_ACCESS_VIEW_DESC, &'static str> {
    row_of(raw).ok_or(VIEW_DIMENSION)?;
    let mut desc = *raw;
    desc.Format = DXGI_FORMAT(match raw.arm() {
        Some(arm) => raw.native_format(&arm)?,
        None => uav_texture_format(host(raw.Format.0)?),
    });
    Ok(desc)
}

/// The format of a texture UAV. D3D12 has no typed UAV in an sRGB format; the
/// title asks for one where it means the linear member. The UNORM member of
/// the cast set is a legal view of the fully typed target on a device with
/// typed format casting, which the open requires.
pub(crate) const fn uav_texture_format(format: i32) -> i32 {
    match format {
        29 => 28, // R8G8B8A8_UNORM_SRGB -> R8G8B8A8_UNORM
        91 => 87, // B8G8R8A8_UNORM_SRGB -> B8G8R8A8_UNORM
        93 => 88, // B8G8R8X8_UNORM_SRGB -> B8G8R8X8_UNORM
        other => other,
    }
}

/// The checked native RTV desc (a buffer RTV is typed). Device-free.
pub fn rtv_desc(raw: &D3D12_RENDER_TARGET_VIEW_DESC) -> Result<D3D12_RENDER_TARGET_VIEW_DESC, &'static str> {
    let row = row_of(raw).ok_or(VIEW_DIMENSION)?;
    let mut desc = *raw;
    desc.Format = DXGI_FORMAT(if row.resource == RES_BUFFER {
        buffer(Kind::Rtv, raw.Format.0, 0, 0)?.0
    } else {
        host(raw.Format.0)?
    });
    Ok(desc)
}

/// The checked native DSV desc. Device-free.
pub fn dsv_desc(raw: &D3D12_DEPTH_STENCIL_VIEW_DESC) -> Result<D3D12_DEPTH_STENCIL_VIEW_DESC, &'static str> {
    row_of(raw).ok_or(VIEW_DIMENSION)?;
    let mut desc = *raw;
    desc.Format = DXGI_FORMAT(host(raw.Format.0)?);
    if raw.Flags.0 & !DSV_FLAGS != 0 {
        return Err(VIEW_FLAGS);
    }
    Ok(desc)
}

/// The buffer arm of an SRV or UAV desc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arm {
    pub first: u64,
    pub count: u32,
    pub stride: u32,
    pub flags: i32,
    pub counter: u64,
}

/// An SRV or UAV desc with a buffer arm (the arena node views).
pub trait BufferDesc: ViewDesc {
    /// The buffer arm (`None` unless the dimension is the buffer).
    fn arm(&self) -> Option<Arm>;
    /// Sets the buffer arm's `FirstElement` (a buffer view only).
    fn set_first(&mut self, first: u64);
    /// The native format of this buffer view whose buffer arm is `arm`: the
    /// buffer arm of [`srv_desc`] / [`uav_desc`] (same checks, same order),
    /// read as scalars so no desc is copied.
    fn native_format(&self, arm: &Arm) -> Result<i32, &'static str>;
}

impl BufferDesc for D3D12_SHADER_RESOURCE_VIEW_DESC {
    #[inline]
    fn arm(&self) -> Option<Arm> {
        (row_of(self)?.resource == RES_BUFFER).then(|| {
            // SAFETY: the row names the buffer arm.
            let b = unsafe { self.Anonymous.Buffer };
            Arm { first: b.FirstElement, count: b.NumElements, stride: b.StructureByteStride, flags: b.Flags.0, counter: 0 }
        })
    }
    #[inline]
    fn set_first(&mut self, first: u64) {
        if self.arm().is_some() {
            self.Anonymous.Buffer.FirstElement = first;
        }
    }
    #[inline]
    fn native_format(&self, arm: &Arm) -> Result<i32, &'static str> {
        let format = buffer(Kind::Srv, self.Format.0, arm.flags, arm.stride)?.0;
        if !mapping_ok(self.Shader4ComponentMapping) {
            return Err(VIEW_MAPPING);
        }
        Ok(format)
    }
}

impl BufferDesc for D3D12_UNORDERED_ACCESS_VIEW_DESC {
    #[inline]
    fn arm(&self) -> Option<Arm> {
        (row_of(self)?.resource == RES_BUFFER).then(|| {
            // SAFETY: the row names the buffer arm.
            let b = unsafe { self.Anonymous.Buffer };
            Arm {
                first: b.FirstElement,
                count: b.NumElements,
                stride: b.StructureByteStride,
                flags: b.Flags.0,
                counter: b.CounterOffsetInBytes,
            }
        })
    }
    #[inline]
    fn set_first(&mut self, first: u64) {
        if self.arm().is_some() {
            self.Anonymous.Buffer.FirstElement = first;
        }
    }
    #[inline]
    fn native_format(&self, arm: &Arm) -> Result<i32, &'static str> {
        if arm.counter != 0 {
            return Err(UAV_COUNTER);
        }
        Ok(buffer(Kind::Uav, self.Format.0, arm.flags, arm.stride)?.0)
    }
}

#[cfg(test)]
#[path = "tests_shape.rs"]
mod tests;
