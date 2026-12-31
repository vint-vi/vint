//! The plan vocabulary: what a PC title would ask the graphics API for.
//!
//! The adapter decodes the engine record **once**, at the engine decision that
//! knows the object and its purpose, into one of these plans. After that
//! nobody reads the engine record again: the core books the plan, the backend
//! executes it.
//!
//! Rules:
//! - Data only. No engine number (usage word, pool kind, class bits, RVA) and
//!   no address of any kind: not a source, not a placement, not a backing.
//!   Where the engine wanted the resource is the engine's business; where it
//!   lives is decided here, from [`Purpose`].
//! - Every field is a PC fact (`D3D12`/DXGI vocabulary), already final.
//! - An unknown shape never becomes a plan: the adapter refuses it by name.

use crate::texture::Swizzle;

/// Who reads and writes the memory. This alone picks the heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Purpose {
    /// GPU reads/writes only. Default heap (VRAM). Content arrives by upload
    /// or by a GPU producer, never by a CPU pointer.
    GpuOnly,
    /// CPU writes, GPU reads. One GPU-upload (ReBAR) allocation: the CPU
    /// writes video memory directly, the GPU reads it at full speed, no copy.
    /// ReBAR is required. The CPU never reads it
    /// (write-combined). `persistent_map`: the engine keeps the CPU pointer
    /// for the resource's whole life. ([`Plan::Arena`] reports this purpose
    /// over cached system memory instead of ReBAR.)
    Upload { persistent_map: bool },
    /// GPU writes, CPU reads. One readback-heap allocation, mapped.
    Readback,
    /// No GPU consumer: plain host RAM, no D3D12 object. Must be proven per decode
    /// row, never assumed because a create "looks" CPU-side.
    CpuOnly,
}

impl Purpose {
    /// Whether the published value carries a CPU pointer.
    pub const fn mapped(self) -> bool {
        !matches!(self, Purpose::GpuOnly)
    }
}

/// PC buffer flags (`D3D12_RESOURCE_FLAGS` subset).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BufferFlags {
    pub unordered_access: bool,
    pub deny_shader_resource: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BufferPlan {
    /// Bytes. Never zero (the adapter refuses `zero-size`).
    pub size: u64,
    /// Element stride for structured views; 0 when the buffer has none.
    pub stride: u32,
    pub flags: BufferFlags,
    pub purpose: Purpose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dimension {
    Texture1D,
    Texture2D,
    Texture3D,
}

/// The host texture's shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureShape {
    pub dimension: Dimension,
    pub width: u32,
    pub height: u32,
    /// Volume depth (3D) or array/face count (1D/2D).
    pub depth_or_array: u16,
    pub mips: u16,
    pub samples: u32,
}

/// PC texture flags (`D3D12_RESOURCE_FLAGS` subset, plus the display heap flag).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextureFlags {
    pub render_target: bool,
    pub depth_stencil: bool,
    pub unordered_access: bool,
    pub deny_shader_resource: bool,
    /// `D3D12_HEAP_FLAG_ALLOW_DISPLAY`: the engine said this is a displayable
    /// target (decoded at the seam, never inferred from format or size).
    pub display: bool,
    /// The engine writes this depth-stencil target's planes through UAVs
    /// (bind DS + UAV, decoded at the create seam): the texture is DS + SRV
    /// and its UAV companions of the same size are created and owned with it.
    pub uav_companion: UavCompanion,
    /// The engine's CPU-access create (arm B: bind `0x100`, class 1) with no view
    /// bind: the engine writes rows into it through its lock and copies from it by
    /// placed footprint, so the console object is a linear upload buffer, never a
    /// texture. The host resource is one GPU-upload buffer in the texture's
    /// footprint; no GPU texture exists. Decoded at the create seam only.
    pub copy_source: bool,
    /// A readback texture (`Purpose::Readback`) whose creator states the CPU
    /// reads the newest completed copy with no wait (decoded at the create
    /// seam from the stating row): its buffer holds several copy targets.
    pub latest_readback: bool,
    /// The plan's format is not the title's own but the wider one its targets
    /// are made in on a card that refuses it (decoded at the create seam): the texels have
    /// another size, so no console bytes go in and none are read out.
    pub stand_in: bool,
}

/// The UAV companions of a depth-stencil target the engine writes through
/// UAVs (D3D12 has no DS + UAV resource). Decoded once at the create seam
/// from the engine's format and bind; the views and barriers read only this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UavCompanion {
    #[default]
    None,
    /// Console D32S8 (20): one depth-plane UAV, `R32_FLOAT` (41), mip 0,
    /// plane 0. The mirror reflection's depth: a draw list writes only the
    /// texels the mirror covers, and the rest keeps the engine's clear, so
    /// each enter copies the plane in (content preserved).
    Depth,
    /// The same D32S8 target where the one pass between enter and leave
    /// writes every texel (the tiled lighting's depth), stated by the target's
    /// create call, never by its shape: the companion starts undefined at
    /// each enter.
    DepthOverwritten,
    /// Console D16S8 (118, host D32S8): a depth-plane UAV the engine makes as
    /// `R16_UNORM` (56) plane 0 and a stencil-plane UAV `R8_UINT` (62) plane 1.
    /// The depth companion is `R32_FLOAT` (copyable into the D32 plane), the
    /// stencil one `R8_UINT`. Not every pass writes every plane, so each enter
    /// copies both planes in (content preserved).
    DepthStencil,
    /// The same D16S8 target where nothing but those two UAVs ever writes it
    /// (the tiled lighting's classes), stated by the target's create call,
    /// never by its shape: the companions hold the planes' content from the
    /// create on, so an enter copies nothing in.
    DepthStencilHeld,
    /// Console D16 (55, host typeless R16_TYPELESS), 2D or 2D array, one mip
    /// (slices 6/1/3, bind 0x48 | 0x80): one depth UAV the engine makes as
    /// `R16_UNORM` (56) over the whole array. The companion is `R16_UNORM` with
    /// the same slices (the R16 typeless family: copyable into the D16 target).
    /// The writer dispatches over a slice count it is given; a whole-array
    /// overwrite is not proven, so each enter copies the slices in (content
    /// preserved).
    Depth16,
    /// The same D16 targets where every write through that UAV is one pass the
    /// console layer knows by its call site: the title's 1:1 depth copy of a
    /// cached light map. It is recorded as `CopyTextureRegion` between the two
    /// depth targets (`console::list::depth_copy`), so the target needs no
    /// companion: its UAV layout is the copy-destination one and the UAV desc is a
    /// null descriptor nothing reads.
    Depth16Copied,
    /// Console D32 (40, host typeless R32_TYPELESS), 2D, one mip, one slice (the
    /// output-size depth target of a run whose output is larger than its render
    /// size, bind 0x1C8): one depth-plane UAV the engine makes as `R32_FLOAT` (41)
    /// plane 0, the same arm as 20. The companion is `R32_FLOAT` (the R32 typeless
    /// family). The shape does not say what its writer covers, so each enter
    /// copies the plane in (content preserved).
    Depth32,
    /// The same D32 target where the one pass between enter and leave writes
    /// every texel (the title's depth upscale), stated by the target's create
    /// call, never by its shape: the companion starts undefined at each enter.
    Depth32Overwritten,
}

impl UavCompanion {
    /// `DXGI_FORMAT_R32_FLOAT`: the depth companion's format.
    pub const DEPTH_FORMAT: u32 = 41;
    /// `DXGI_FORMAT_R8_UINT`: the stencil companion's format (and the
    /// engine's stencil-plane UAV format).
    pub const STENCIL_FORMAT: u32 = 62;

    pub const fn any(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Whether a stencil companion exists.
    pub const fn stencil(self) -> bool {
        matches!(self, Self::DepthStencil | Self::DepthStencilHeld)
    }

    /// Whether each enter copies the target's planes into the companions.
    pub const fn loads(self) -> bool {
        matches!(self, Self::Depth | Self::DepthStencil | Self::Depth16 | Self::Depth32)
    }

    /// Whether the companions hold the planes' content at every enter: they
    /// rest between two uses, in the copy-source layout, and nothing else
    /// writes the target.
    pub const fn held(self) -> bool {
        matches!(self, Self::DepthStencilHeld)
    }

    /// The host format of the depth target the companions belong to
    /// (`R32G8X24_TYPELESS` 19 for the D32S8 hosts, `R16_TYPELESS` 53 for D16,
    /// `R32_TYPELESS` 39 for D32).
    pub const fn target_format(self) -> Option<u32> {
        match self {
            Self::None => None,
            Self::Depth | Self::DepthOverwritten | Self::DepthStencil | Self::DepthStencilHeld => Some(19),
            Self::Depth16 | Self::Depth16Copied => Some(53),
            Self::Depth32 | Self::Depth32Overwritten => Some(39),
        }
    }

    /// The depth companion's format: `R32_FLOAT` for the D32 plane, `R16_UNORM`
    /// for D16. `None` without a companion.
    pub const fn companion_format(self) -> Option<u32> {
        match self {
            Self::None | Self::Depth16Copied => None,
            Self::Depth
            | Self::DepthOverwritten
            | Self::DepthStencil
            | Self::DepthStencilHeld
            | Self::Depth32
            | Self::Depth32Overwritten => Some(Self::DEPTH_FORMAT),
            Self::Depth16 => Some(56),
        }
    }

    /// Whether the target may be a 2D array (else one slice).
    pub const fn arrays(self) -> bool {
        matches!(self, Self::Depth16 | Self::Depth16Copied)
    }

    /// Whether the target's UAV writes are recorded as depth copies, without
    /// a companion.
    pub const fn copied(self) -> bool {
        matches!(self, Self::Depth16Copied)
    }

    /// The format of the engine's depth-plane UAV desc (see the arms).
    pub const fn depth_view(self) -> Option<u32> {
        match self {
            Self::None => None,
            Self::Depth | Self::DepthOverwritten | Self::Depth32 | Self::Depth32Overwritten => Some(41),
            Self::DepthStencil | Self::DepthStencilHeld | Self::Depth16 | Self::Depth16Copied => Some(56),
        }
    }
}

/// How source bytes become host texels. Applied once, when content arrives;
/// never again for the same content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Decode {
    /// Bytes are already in the host layout (linear rows).
    None,
    /// Console tiling, undone once at upload. `swizzle` is the console mode
    /// the engine's builder chose (linear, `SW_4KB_S`, `SW_64KB_D`, ...),
    /// resolved once at the create seam. No pipe/packer configuration rides
    /// along: the proven content modes are pipe-independent, and an XOR mode
    /// with content is refused at the seam (`texture-detile-xor-content`);
    /// the backend refuses one by name too.
    Detile { swizzle: Swizzle },
    /// The console stores depth and stencil as two planes; the host format is
    /// one resource with two planes.
    DepthStencilSplit,
}

/// The engine's first barrier on the texture names this layout as
/// `LayoutBefore`, so the host texture is created in it. Decoded once at the
/// create seam.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InitialLayout {
    /// States 0 and 6..13: `COMMON`.
    Common,
    /// State 1 (bind SRV): `SHADER_RESOURCE`.
    ShaderResource,
    /// State 5 (bind UAV): `UNORDERED_ACCESS`.
    UnorderedAccess,
    /// State 14 (bind RT): `RENDER_TARGET`.
    RenderTarget,
    /// State 15 (bind DS): `DEPTH_STENCIL_WRITE`.
    DepthStencilWrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TexturePlan {
    pub shape: TextureShape,
    /// Final host `DXGI_FORMAT`, never `UNKNOWN` (0).
    pub format: u32,
    pub flags: TextureFlags,
    /// `GpuOnly` for nearly every texture.
    pub purpose: Purpose,
    pub decode: Decode,
    /// A second host `DXGI_FORMAT` the engine declared its views read the
    /// texture as (castable format, relaxed casting), or 0 for none.
    pub cast: u32,
    /// The layout the engine's own barriers start the texture from.
    pub layout: InitialLayout,
    /// The optimized clear value the engine stored for a render or depth
    /// target at its create decision, or `None` (not a target, or no value
    /// known there). Created with it, the title's clears of that value take
    /// the fast-clear path.
    pub clear: Option<ClearValue>,
}

/// A target's optimized clear value (`D3D12_CLEAR_VALUE`), read at the create
/// decision from the engine's state entry. Floats are kept as their bits so the plan stays `Eq + Hash`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClearValue {
    /// A render target: the typed host `DXGI_FORMAT` and four float colours.
    Color { format: u32, rgba: [u32; 4] },
    /// A depth target: the typed host depth `DXGI_FORMAT`, the float depth
    /// and the stencil byte.
    DepthStencil { format: u32, depth: u32, stencil: u8 },
}

impl ClearValue {
    /// The typed host format the value is given in.
    pub const fn format(&self) -> u32 {
        match *self {
            Self::Color { format, .. } | Self::DepthStencil { format, .. } => format,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccelKind {
    BottomLevel,
    TopLevel,
}

/// A ray-tracing acceleration structure's storage (always GPU-only).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AccelPlan {
    pub kind: AccelKind,
    /// Result buffer bytes from the prebuild info.
    pub size: u64,
}

/// How long the arena lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lifetime {
    /// The engine never releases it: the book holds it until the book itself
    /// is dropped (device teardown), never `mem::forget`.
    Process,
}

/// The title's descriptor and node arena: a
/// heap of cached system memory and one of card memory, each made by the
/// device and mapped once. `before` bytes only the CPU uses, then `ram` bytes
/// the CPU writes (and reads back) and the GPU reads and writes over PCIe,
/// then `video` bytes of card memory the CPU may write and never reads.
/// The GPU sees `ram` and `video` as one buffer. The
/// published CPU pointer is the first byte of `ram`; `before` lies right ahead
/// of it, `video` at its own address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ArenaPlan {
    before: u64,
    ram: u64,
    video: u64,
    flags: BufferFlags,
    lifetime: Lifetime,
}

impl ArenaPlan {
    /// The granule of every size: where D3D12 places a buffer in a heap, and
    /// the bytes of one tile of a buffer.
    pub const GRANULE: u64 = 0x1_0000;

    /// `None` for a size that is not whole granules, no `ram`, or a sum past
    /// the address space.
    pub fn new(before: u64, ram: u64, flags: BufferFlags, lifetime: Lifetime) -> Option<Self> {
        let whole = before % Self::GRANULE == 0 && ram % Self::GRANULE == 0;
        let fits = before.checked_add(ram).is_some_and(|size| usize::try_from(size).is_ok());
        (whole && ram != 0 && fits).then_some(Self { before, ram, video: 0, flags, lifetime })
    }

    /// The same arena with `video` bytes of card memory after `ram`; `None`
    /// for a size that is not whole granules or a sum past the address space.
    pub fn with_video(self, video: u64) -> Option<Self> {
        let fits = self.ram_heap().checked_add(video).is_some_and(|size| usize::try_from(size).is_ok());
        (video % Self::GRANULE == 0 && fits).then_some(Self { video, ..self })
    }

    /// Bytes ahead of the arena buffer that only the CPU uses.
    pub const fn before(&self) -> u64 {
        self.before
    }

    /// Bytes of the arena buffer in system memory, from its start.
    pub const fn ram(&self) -> u64 {
        self.ram
    }

    /// Bytes of the arena buffer in card memory, after [`Self::ram`].
    pub const fn video(&self) -> u64 {
        self.video
    }

    /// Bytes of the heap in system memory.
    pub const fn ram_heap(&self) -> u64 {
        self.before + self.ram
    }

    /// Bytes of the arena buffer.
    pub const fn buffer(&self) -> u64 {
        self.ram + self.video
    }

    /// Bytes of both heaps.
    pub const fn size(&self) -> u64 {
        self.ram_heap() + self.video
    }

    pub const fn flags(&self) -> BufferFlags {
        self.flags
    }

    pub const fn lifetime(&self) -> Lifetime {
        self.lifetime
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Plan {
    Buffer(BufferPlan),
    Texture(TexturePlan),
    Acceleration(AccelPlan),
    Arena(ArenaPlan),
}

impl Plan {
    /// Who reads and writes the memory. An [`ArenaPlan`] is CPU-written,
    /// GPU-read and mapped for its life (`Upload { persistent_map: true }`);
    /// its heap is cached system memory, but for the part in card memory.
    pub const fn purpose(&self) -> Purpose {
        match self {
            Plan::Buffer(b) => b.purpose,
            Plan::Texture(t) => t.purpose,
            Plan::Acceleration(_) => Purpose::GpuOnly,
            Plan::Arena(_) => Purpose::Upload { persistent_map: true },
        }
    }
}

/// What the engine gets back from a create. The adapter writes these into the
/// record fields the engine reads; nothing else flows back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Published {
    /// The host object pointer (`ID3D12Resource*`), 0 for [`Purpose::CpuOnly`].
    pub resource: usize,
    /// GPU virtual address, 0 for textures and `CpuOnly`.
    pub gpu_va: u64,
    /// CPU pointer: non-zero exactly when [`Purpose::mapped`].
    pub mapped: usize,
}

/// Where an upload's bytes land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dst {
    /// A byte range of a buffer.
    Buffer { offset: u64 },
    /// Whole subresources of a texture, `first..first+count`. `top` names
    /// the source image of an upload: the console image of the chain from
    /// mip `top` on (the descriptor with its extent shifted by `top` and
    /// `mips - top` mips, the engine's reduced cube view), 0 for the whole chain. A load's bytes
    /// are host footprints: its `top` is 0.
    Texture { first: u32, count: u32, top: u32 },
}

/// VINT, 2026-12-30. Converted content is GDeflate. Direct geometry
/// retains the archive's codec and uses the same destination and proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoredCodec {
    GDeflate,
    Zlib,
    Plain,
    // VINT, 2026-12-31. A Direct texture load names a retained memory
    // recipe. Each class has an independent queue and proof clock.
    Texture,
    TextureBc,
}

/// Content the backend reads from a stored file straight into a booked
/// resource. After decompression the bytes are in the destination's host layout
/// (a buffer range, or the `GetCopyableFootprints` image of the texture
/// subresources `first..first+count` at base offset 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Load {
    /// A file opened by the backend, or u32::MAX for a Direct texture.
    /// A texture's offset names its retained recipe, stored_len its ID size.
    pub file: u32,
    /// Byte offset of the stored bytes in `file`.
    pub offset: u64,
    /// Stored (compressed) length.
    pub stored_len: u32,
    /// Length after decompression: the destination bytes written.
    pub raw_len: u32,
    pub codec: StoredCodec,
    pub dst: Dst,
}

/// The DirectStorage queue a [`Load`] goes to. Textures and buffers have their
/// own: a queue signals in order, so a load on a shared one is proven only
/// after every load of the other kind ahead of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadLane {
    Textures,
    Buffers,
    TextureBc,
}

impl Load {
    pub fn lane(&self) -> LoadLane {
        match self.codec {
            StoredCodec::TextureBc => LoadLane::TextureBc,
            _ => LoadLane::of(self.dst),
        }
    }
}

impl LoadLane {
    pub const COUNT: usize = 3;
    /// Every lane, at its own index.
    pub const ALL: [LoadLane; Self::COUNT] = [LoadLane::Textures, LoadLane::Buffers, LoadLane::TextureBc];

    /// The lane of a load into `dst`.
    pub fn of(dst: Dst) -> Self {
        match dst {
            Dst::Texture { .. } => LoadLane::Textures,
            Dst::Buffer { .. } => LoadLane::Buffers,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            LoadLane::Textures => "textures",
            LoadLane::Buffers => "buffers",
            LoadLane::TextureBc => "textures-bc",
        }
    }
}
