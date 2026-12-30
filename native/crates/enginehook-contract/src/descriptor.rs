//! The portable per-view descriptor plan and its named validation.
//!
//! The adapter decodes one engine view creation record into a
//! [`DescriptorViewPlan`]; the D3D12 backend executes that plan against a
//! booked host buffer or texture. This module carries data only: no engine
//! record, heap id, descriptor index, frame tag, title address or GPU type
//! appears here. Every field documents the adapter fact that fills it, and an
//! invalid or unported shape is a named `&'static str` refusal.
//!
//! The plan covers shader-visible resource views only:
//!
//! - [`DescriptorViewKind::Srv`] — `CreateShaderResourceView`;
//! - [`DescriptorViewKind::Uav`] — `CreateUnorderedAccessView`;
//! - [`DescriptorViewKind::Cbv`] — `CreateConstantBufferView`.
//!
//! A sampler view is not representable in this plan: the adapter's portable
//! kind tag answers [`refusal::SAMPLER_UNPORTED`]. A placed or console view
//! record and a CBV twin view are refused by the adapter with their own named
//! refusals ([`refusal::PLACED_UNPORTED`], [`refusal::VIEW_KIND`]); none of
//! them is silently rewritten into a plan.

/// The portable view kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DescriptorViewKind {
    /// A shader resource view (`CreateShaderResourceView`).
    Srv,
    /// An unordered access view (`CreateUnorderedAccessView`).
    Uav,
    /// A constant buffer view (`CreateConstantBufferView`).
    Cbv,
}

/// The portable kind tag: `0` SRV, `1` UAV, `2` CBV, `3` sampler.
///
/// The adapter decodes its creation record's kind word once through this
/// function. A sampler is the named refusal `descriptor-sampler-unported`; a
/// tag outside the four is `descriptor-view-kind`.
pub const KIND_TAG_SRV: u32 = 0;
pub const KIND_TAG_UAV: u32 = 1;
pub const KIND_TAG_CBV: u32 = 2;
pub const KIND_TAG_SAMPLER: u32 = 3;

impl DescriptorViewKind {
    /// Decodes a portable view kind tag, refusing a sampler and an unknown
    /// kind by name.
    pub fn from_portable_tag(tag: u32) -> Result<Self, &'static str> {
        match tag {
            KIND_TAG_SRV => Ok(DescriptorViewKind::Srv),
            KIND_TAG_UAV => Ok(DescriptorViewKind::Uav),
            KIND_TAG_CBV => Ok(DescriptorViewKind::Cbv),
            KIND_TAG_SAMPLER => Err(refusal::SAMPLER_UNPORTED),
            _ => Err(refusal::VIEW_KIND),
        }
    }
}

/// Buffer / texture view dimension numbers. They are the portable dimension
/// values the plan carries; the D3D12 executor maps each to its own
/// `D3D12_SRV_DIMENSION` or `D3D12_UAV_DIMENSION` constant.
pub const VIEW_DIMENSION_BUFFER: u32 = 1;
pub const VIEW_DIMENSION_TEXTURE1D: u32 = 2;
pub const VIEW_DIMENSION_TEXTURE1D_ARRAY: u32 = 3;
pub const VIEW_DIMENSION_TEXTURE2D: u32 = 4;
pub const VIEW_DIMENSION_TEXTURE2D_ARRAY: u32 = 5;
pub const VIEW_DIMENSION_TEXTURE2D_MS: u32 = 6;
pub const VIEW_DIMENSION_TEXTURE2D_MS_ARRAY: u32 = 7;
pub const VIEW_DIMENSION_TEXTURE3D: u32 = 8;

/// Host resource dimension tags, matching the D3D12 resource dimension values:
/// `1` buffer, `2` texture 1D, `3` texture 2D, `4` texture 3D.
pub const RESOURCE_DIMENSION_BUFFER: u32 = 1;
pub const RESOURCE_DIMENSION_TEXTURE1D: u32 = 2;
pub const RESOURCE_DIMENSION_TEXTURE2D: u32 = 3;
pub const RESOURCE_DIMENSION_TEXTURE3D: u32 = 4;

/// The one host format a raw buffer view may name
/// (`DXGI_FORMAT_R32_TYPELESS`): raw views count 32-bit units.
pub const FORMAT_R32_TYPELESS: u32 = 39;

/// The CBV `BufferLocation` / `SizeInBytes` alignment D3D12 requires: a CBV's
/// byte offset and size are nonzero multiples of 256.
pub const CBV_ALIGNMENT: u64 = 256;

/// The exact refusal names the adapter and executor answer.
pub mod refusal {
    pub const SAMPLER_UNPORTED: &str = "descriptor-sampler-unported";
    pub const PLACED_UNPORTED: &str = "descriptor-placed-unported";
    pub const VIEW_KIND: &str = "descriptor-view-kind";
    pub const RESOURCE_MISSING: &str = "descriptor-resource-missing";
    pub const BUFFER_GPU_VA: &str = "descriptor-buffer-gpu-va";
    pub const CBV_NO_EXTENT: &str = "descriptor-cbv-no-extent";
    pub const FORMAT_UNKNOWN: &str = "descriptor-format-unknown";
    pub const DIMENSION: &str = "descriptor-dimension";
    pub const STRIDE: &str = "descriptor-stride";
    pub const ARRAY_OUT_OF_RESOURCE: &str = "descriptor-array-out-of-resource";
    pub const TEXTURE_UNPROVEN: &str = "descriptor-texture-unproven";
    pub const UAV_COUNTER_UNPORTED: &str = "descriptor-uav-counter-unported";
    pub const CBV_SIZE: &str = "descriptor-cbv-size";
    /// A CBV whose byte offset from the booked buffer's GPU base is not a
    /// 256-byte multiple (`D3D12_CONSTANT_BUFFER_VIEW_DESC::BufferLocation`
    /// alignment), or an engine address below that base.
    pub const CBV_OFFSET: &str = "descriptor-cbv-offset";
    /// A raw buffer view that is not `DXGI_FORMAT_R32_TYPELESS` with a zero
    /// stride, or a structured view that also carries the raw flag: typed,
    /// structured and raw are mutually exclusive and each has one format and
    /// stride rule.
    pub const BUFFER_VIEW_KIND: &str = "descriptor-buffer-view-kind";
}

/// The host resource facts a plan is validated against.
///
/// The adapter/executor decodes these once from the booked host object: a
/// buffer answers its committed byte size, a texture answers its committed
/// description (dimension, mip count, array/depth extent, sample count). The
/// plan validator never reads a host record, size or flag to choose a case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptorResourceShape {
    /// Whether the booked host object is a texture (otherwise a buffer).
    pub texture: bool,
    /// The host resource dimension tag ([`RESOURCE_DIMENSION_BUFFER`], etc.).
    pub resource_dimension: u32,
    /// Buffer byte size; `0` for a texture.
    pub buffer_bytes: u64,
    /// Texture mip count; `0` for a buffer.
    pub mips: u32,
    /// Texture array/depth extent (D3D12 `DepthOrArraySize`); `0` for a buffer.
    pub array_size: u32,
    /// Texture sample count; `0` for a buffer, `1` for single-sampled.
    pub sample_count: u32,
}

/// One portable per-view descriptor plan.
///
/// Every field is decoded once by the adapter from the engine view creation
/// decision; the executor reads only these fields and the booked host object's
/// shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptorViewPlan {
    /// The view kind ([`DescriptorViewKind`]); decoded from the creation
    /// record's view kind tag.
    pub kind: DescriptorViewKind,
    /// Host DXGI format number for an SRV/UAV view or texture view; `0` for a
    /// structured buffer view (D3D12 requires `DXGI_FORMAT_UNKNOWN`) and
    /// unused for a CBV. Decoded from the creation record's format word.
    pub format: u32,
    /// The view dimension ([`VIEW_DIMENSION_BUFFER`], etc.). Decoded from the
    /// creation record's view-dimension field; buffers carry the buffer value.
    pub dimension: u32,
    /// Whether the parent resource is a texture (`true`) or a buffer (`false`).
    /// Decoded from the parent resource record's class.
    pub texture: bool,

    /// Buffer views: first element index. Raw views count 32-bit units; typed
    /// and structured views count elements. Decoded from the creation record.
    pub first_element: u64,
    /// Buffer views: element count. Raw views count 32-bit units. Decoded from
    /// the creation record.
    pub num_elements: u32,
    /// Buffer views: structured element stride in bytes; `0` for typed and raw
    /// buffer views. Decoded from the creation record.
    pub stride: u32,
    /// Buffer views: raw buffer flag. Decoded from the creation record's flag
    /// word. A raw view is `DXGI_FORMAT_R32_TYPELESS` with a zero stride; it
    /// is mutually exclusive with a typed (`format`) and a structured
    /// (`stride`) view.
    pub raw: bool,

    /// Texture views: most-detailed mip (SRV) or mip slice (UAV). An SRV
    /// covers all remaining mips from this mip to the resource's last mip.
    /// Decoded from the creation record.
    pub mip: u32,
    /// Texture views: plane slice (`0` for the only plane or colour plane, `1`
    /// for the stencil plane). Decoded from the creation record.
    pub plane: u32,
    /// Texture views: first array slice of the view (`D3D12
    /// TEX*ARRAY_*::FirstArraySlice`). `0` for a single-slice view (1D, 2D,
    /// 3D, 2DMS) — a non-zero value there is `descriptor-array-out-of-resource`
    /// — and the record's first-slice word for an array view. Decoded from the
    /// creation record's array words (1D/2D array word 6, 2DMS array word 4).
    pub first_array_slice: u32,
    /// Texture views: array slice count of the view; `1` for a single-slice
    /// view (1D, 2D, 3D, 2DMS) and the slice count for an array view. Decoded
    /// from the creation record. With [`first_array_slice`] it must fit the
    /// resource's array extent: `first + count <= resource.array_size`.
    ///
    /// [`first_array_slice`]: DescriptorViewPlan::first_array_slice
    pub array_size: u32,
    /// 3D texture views: first W slice and W slice count
    /// (`D3D12 TEX3D_*::{FirstWSlice, WSize}`). Both come from the resource's
    /// own depth at the view's mip for a whole-volume view (`FirstWSlice 0`,
    /// `WSize depth_at_mip`); the console 3D record carries no depth window.
    /// Decoded from the creation record's dimension and the booked resource
    /// shape; `0` for every non-3D plan. Read only when `dimension` is
    /// [`VIEW_DIMENSION_TEXTURE3D`].
    pub first_w_slice: u32,
    /// See [`first_w_slice`](DescriptorViewPlan::first_w_slice).
    pub w_size: u32,

    /// CBV: constant buffer byte offset from the booked buffer's GPU base
    /// (`engine address - booked base`). `0` is the buffer base itself; `0`
    /// for every non-CBV plan. `check_cbv` requires [`CBV_ALIGNMENT`]
    /// alignment and `buffer_offset + cbv_size <= resource.buffer_bytes`.
    pub buffer_offset: u64,
    /// CBV: constant buffer byte extent. The adapter clamps the creation
    /// record's extent to the bytes remaining after [`buffer_offset`]
    /// (`resource.buffer_bytes - buffer_offset`); `0` means no extent was
    /// decoded.
    ///
    /// [`buffer_offset`]: DescriptorViewPlan::buffer_offset
    pub cbv_size: u32,

    /// UAV: whether the creation asked for a counter view. A counter UAV needs
    /// a second counter resource and is the named
    /// `descriptor-uav-counter-unported` refusal today. Decoded from the
    /// creation record.
    pub counter: bool,
}

impl DescriptorViewPlan {
    /// Validates the plan against the booked host resource's shape.
    ///
    /// Every failure is one of the exact [`refusal`] names; nothing is
    /// clamped, guessed or defaulted.
    pub fn check(&self, resource: &DescriptorResourceShape) -> Result<(), &'static str> {
        if self.counter {
            return Err(if self.kind == DescriptorViewKind::Uav {
                refusal::UAV_COUNTER_UNPORTED
            } else {
                refusal::VIEW_KIND
            });
        }
        if self.texture != resource.texture {
            return Err(refusal::RESOURCE_MISSING);
        }
        if self.texture {
            if self.kind == DescriptorViewKind::Cbv {
                return Err(refusal::VIEW_KIND);
            }
            self.check_texture(resource)
        } else {
            if self.dimension != VIEW_DIMENSION_BUFFER {
                return Err(refusal::DIMENSION);
            }
            if resource.resource_dimension != RESOURCE_DIMENSION_BUFFER {
                return Err(refusal::RESOURCE_MISSING);
            }
            if self.mip != 0 || self.plane != 0 || self.array_size != 0 || self.first_array_slice != 0 {
                return Err(refusal::DIMENSION);
            }
            self.check_no_w_slice()?;
            if self.kind != DescriptorViewKind::Cbv && self.buffer_offset != 0 {
                // Only a CBV carries an offset from the buffer base.
                return Err(refusal::DIMENSION);
            }
            match self.kind {
                DescriptorViewKind::Cbv => self.check_cbv(resource),
                DescriptorViewKind::Srv | DescriptorViewKind::Uav => self.check_buffer(resource),
            }
        }
    }

    fn check_cbv(&self, resource: &DescriptorResourceShape) -> Result<(), &'static str> {
        if self.first_element != 0 || self.num_elements != 0 || self.stride != 0 || self.raw {
            return Err(refusal::DIMENSION);
        }
        if self.cbv_size == 0 {
            return Err(refusal::CBV_NO_EXTENT);
        }
        // D3D12 requires the CBV's BufferLocation and SizeInBytes to be
        // nonzero multiples of 256.
        if self.buffer_offset % CBV_ALIGNMENT != 0 {
            return Err(refusal::CBV_OFFSET);
        }
        if u64::from(self.cbv_size) % CBV_ALIGNMENT != 0 || self.cbv_size > 65_536 {
            return Err(refusal::CBV_SIZE);
        }
        // The view window `[buffer_offset, buffer_offset + cbv_size)` must fit
        // the booked buffer; the add is checked, nothing is narrowed. An
        // offset that leaves the buffer (or wraps) is the offset's own
        // refusal; a size that runs past the buffer's end is the size's.
        let end = self
            .buffer_offset
            .checked_add(u64::from(self.cbv_size))
            .ok_or(refusal::CBV_OFFSET)?;
        if self.buffer_offset >= resource.buffer_bytes {
            return Err(refusal::CBV_OFFSET);
        }
        if end > resource.buffer_bytes {
            return Err(refusal::CBV_SIZE);
        }
        Ok(())
    }

    fn check_buffer(&self, resource: &DescriptorResourceShape) -> Result<(), &'static str> {
        let structured = self.stride != 0;
        if self.cbv_size != 0 {
            return Err(refusal::DIMENSION);
        }
        // Typed, structured and raw are mutually exclusive: a raw view is
        // R32_TYPELESS with no stride, a structured view is UNKNOWN with a
        // stride, a typed view is a format element with no stride.
        if self.raw && structured {
            return Err(refusal::BUFFER_VIEW_KIND);
        }
        if self.raw && self.format != FORMAT_R32_TYPELESS {
            return Err(refusal::BUFFER_VIEW_KIND);
        }
        if structured {
            if !matches!(self.stride, 1 | 2 | 4 | 8 | 12 | 16) {
                return Err(refusal::STRIDE);
            }
            // D3D12 structured buffer views carry DXGI_FORMAT_UNKNOWN.
            if self.format != 0 {
                return Err(refusal::FORMAT_UNKNOWN);
            }
        } else if self.format == 0 || crate::texture::format(self.format).is_none() {
            return Err(refusal::FORMAT_UNKNOWN);
        }
        if self.num_elements == 0 {
            return Err(refusal::ARRAY_OUT_OF_RESOURCE);
        }
        let element_bytes = if structured {
            u64::from(self.stride)
        } else if self.raw {
            4
        } else {
            u64::from(
                crate::texture::format(self.format)
                    .map(|facts| facts.bytes)
                    .ok_or(refusal::FORMAT_UNKNOWN)?,
            )
        };
        let first = self
            .first_element
            .checked_mul(element_bytes)
            .ok_or(refusal::ARRAY_OUT_OF_RESOURCE)?;
        let count = u64::from(self.num_elements)
            .checked_mul(element_bytes)
            .ok_or(refusal::ARRAY_OUT_OF_RESOURCE)?;
        let end = first
            .checked_add(count)
            .ok_or(refusal::ARRAY_OUT_OF_RESOURCE)?;
        if end > resource.buffer_bytes {
            return Err(refusal::ARRAY_OUT_OF_RESOURCE);
        }
        Ok(())
    }

    fn check_texture(&self, resource: &DescriptorResourceShape) -> Result<(), &'static str> {
        if self.first_element != 0
            || self.num_elements != 0
            || self.stride != 0
            || self.raw
            || self.buffer_offset != 0
            || self.cbv_size != 0
        {
            return Err(refusal::DIMENSION);
        }
        let Some(format) = (if self.format == 0 {
            None
        } else {
            crate::texture::format(self.format)
        }) else {
            return Err(refusal::FORMAT_UNKNOWN);
        };
        if resource.mips == 0 || resource.array_size == 0 || resource.sample_count == 0 {
            return Err(refusal::TEXTURE_UNPROVEN);
        }
        let (expected_dim, multisampled, array) = match self.dimension {
            VIEW_DIMENSION_TEXTURE1D => (RESOURCE_DIMENSION_TEXTURE1D, false, false),
            VIEW_DIMENSION_TEXTURE1D_ARRAY => (RESOURCE_DIMENSION_TEXTURE1D, false, true),
            VIEW_DIMENSION_TEXTURE2D => (RESOURCE_DIMENSION_TEXTURE2D, false, false),
            VIEW_DIMENSION_TEXTURE2D_ARRAY => (RESOURCE_DIMENSION_TEXTURE2D, false, true),
            VIEW_DIMENSION_TEXTURE2D_MS => (RESOURCE_DIMENSION_TEXTURE2D, true, false),
            VIEW_DIMENSION_TEXTURE2D_MS_ARRAY => (RESOURCE_DIMENSION_TEXTURE2D, true, true),
            VIEW_DIMENSION_TEXTURE3D => (RESOURCE_DIMENSION_TEXTURE3D, false, false),
            _ => return Err(refusal::DIMENSION),
        };
        if resource.resource_dimension != expected_dim {
            return Err(refusal::DIMENSION);
        }
        if multisampled {
            if resource.sample_count <= 1 {
                return Err(refusal::DIMENSION);
            }
        } else if resource.sample_count != 1 {
            return Err(refusal::DIMENSION);
        }
        if array {
            if self.array_size == 0 {
                return Err(refusal::ARRAY_OUT_OF_RESOURCE);
            }
            // The view window `[first, first + count)` must fit the resource's
            // own array extent; nothing is narrowed to make it fit.
            let end = self
                .first_array_slice
                .checked_add(self.array_size)
                .ok_or(refusal::ARRAY_OUT_OF_RESOURCE)?;
            if end > resource.array_size {
                return Err(refusal::ARRAY_OUT_OF_RESOURCE);
            }
        } else {
            if self.array_size != 1 || self.first_array_slice != 0 {
                return Err(refusal::ARRAY_OUT_OF_RESOURCE);
            }
            // A volume view's depth is its own slice path, never the array's:
            // array extent 1 or 0 otherwise.
            if self.dimension == VIEW_DIMENSION_TEXTURE3D && resource.array_size < 1 {
                return Err(refusal::ARRAY_OUT_OF_RESOURCE);
            }
        }
        if self.mip >= resource.mips {
            return Err(refusal::ARRAY_OUT_OF_RESOURCE);
        }
        // The plane rule is a dimension rule, so it is decided before the
        // view's own window: a plane on a 1D/3D view is `descriptor-dimension`
        // whatever its W slice says. A 3D view must carry its depth window
        // (`check_w_slice`), and a 1D/2D/array view must not carry one
        // (`check_no_w_slice`); neither is required of a buffer view.
        let plane_dimension = matches!(
            self.dimension,
            VIEW_DIMENSION_TEXTURE2D | VIEW_DIMENSION_TEXTURE2D_ARRAY
        );
        if self.plane != 0 {
            if !plane_dimension {
                return Err(refusal::DIMENSION);
            }
            let planes = if format.stencil { 2 } else { 1 };
            if self.plane >= planes {
                return Err(refusal::ARRAY_OUT_OF_RESOURCE);
            }
        }
        if self.dimension == VIEW_DIMENSION_TEXTURE3D {
            self.check_w_slice(resource)?;
        } else {
            self.check_no_w_slice()?;
        }
        Ok(())
    }

    /// A 3D view's `[first_w_slice, first_w_slice + w_size)` must span exactly
    /// the resource's depth at the view's mip (`DepthOrArraySize >> mip`), the
    /// whole volume the console record names. The plan carries the values the
    /// executor writes; nothing is derived or clamped at the write.
    fn check_w_slice(&self, resource: &DescriptorResourceShape) -> Result<(), &'static str> {
        if self.w_size == 0 {
            return Err(refusal::ARRAY_OUT_OF_RESOURCE);
        }
        let depth = u64::from(resource.array_size) >> self.mip;
        if depth == 0 {
            return Err(refusal::ARRAY_OUT_OF_RESOURCE);
        }
        let end = u64::from(self.first_w_slice) + u64::from(self.w_size);
        if end != depth {
            return Err(refusal::ARRAY_OUT_OF_RESOURCE);
        }
        Ok(())
    }

    /// A plan that is not a 3D view carries no W slice: a non-zero
    /// `first_w_slice` or `w_size` there is `descriptor-dimension`.
    fn check_no_w_slice(&self) -> Result<(), &'static str> {
        if self.first_w_slice != 0 || self.w_size != 0 {
            return Err(refusal::DIMENSION);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(bytes: u64) -> DescriptorResourceShape {
        DescriptorResourceShape {
            texture: false,
            resource_dimension: RESOURCE_DIMENSION_BUFFER,
            buffer_bytes: bytes,
            mips: 0,
            array_size: 0,
            sample_count: 0,
        }
    }

    fn texture(
        resource_dimension: u32,
        mips: u32,
        array_size: u32,
        sample_count: u32,
    ) -> DescriptorResourceShape {
        DescriptorResourceShape {
            texture: true,
            resource_dimension,
            buffer_bytes: 0,
            mips,
            array_size,
            sample_count,
        }
    }

    fn buffer_plan(kind: DescriptorViewKind) -> DescriptorViewPlan {
        DescriptorViewPlan {
            kind,
            format: 28, // DXGI_FORMAT_R8G8B8A8_UNORM
            dimension: VIEW_DIMENSION_BUFFER,
            texture: false,
            first_element: 0,
            num_elements: 4,
            stride: 0,
            raw: false,
            mip: 0,
            plane: 0,
            first_array_slice: 0,
            array_size: 0,
            first_w_slice: 0,
            w_size: 0,
            buffer_offset: 0,
            cbv_size: 0,
            counter: false,
        }
    }

    fn texture_plan(kind: DescriptorViewKind) -> DescriptorViewPlan {
        DescriptorViewPlan {
            kind,
            format: 28,
            dimension: VIEW_DIMENSION_TEXTURE2D,
            texture: true,
            first_element: 0,
            num_elements: 0,
            stride: 0,
            raw: false,
            mip: 0,
            plane: 0,
            first_array_slice: 0,
            array_size: 1,
            first_w_slice: 0,
            w_size: 0,
            buffer_offset: 0,
            cbv_size: 0,
            counter: false,
        }
    }

    #[test]
    fn buffer_srv_uav_typed_structured_and_raw_are_valid() {
        let shape = buffer(64);
        let typed = buffer_plan(DescriptorViewKind::Srv);
        assert_eq!(typed.check(&shape), Ok(()));
        assert_eq!(buffer_plan(DescriptorViewKind::Uav).check(&shape), Ok(()));

        let structured = DescriptorViewPlan {
            format: 0,
            stride: 16,
            num_elements: 4,
            ..buffer_plan(DescriptorViewKind::Uav)
        };
        assert_eq!(structured.check(&buffer(64)), Ok(()));
        let raw = DescriptorViewPlan {
            format: 39, // DXGI_FORMAT_R32_TYPELESS
            raw: true,
            num_elements: 16,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(raw.check(&buffer(64)), Ok(()));
    }

    #[test]
    fn cbv_size_rules_are_named() {
        let shape = buffer(1024);
        let valid = DescriptorViewPlan {
            kind: DescriptorViewKind::Cbv,
            format: 0,
            num_elements: 0,
            cbv_size: 512,
            ..buffer_plan(DescriptorViewKind::Cbv)
        };
        assert_eq!(valid.check(&shape), Ok(()));

        let no_extent = DescriptorViewPlan {
            buffer_offset: 0,
            cbv_size: 0,
            ..valid
        };
        assert_eq!(no_extent.check(&shape), Err(refusal::CBV_NO_EXTENT));
        let unaligned = DescriptorViewPlan {
            cbv_size: 300,
            ..valid
        };
        assert_eq!(unaligned.check(&shape), Err(refusal::CBV_SIZE));
        let too_large = DescriptorViewPlan {
            cbv_size: 65_792,
            ..valid
        };
        assert_eq!(too_large.check(&buffer(70_000)), Err(refusal::CBV_SIZE));
        let past_buffer = DescriptorViewPlan {
            cbv_size: 1024,
            ..valid
        };
        assert_eq!(past_buffer.check(&buffer(512)), Err(refusal::CBV_SIZE));
    }

    /// A CBV plan at `offset` with `size` bytes over a buffer-only shape.
    fn cbv_plan(offset: u64, size: u32) -> DescriptorViewPlan {
        DescriptorViewPlan {
            kind: DescriptorViewKind::Cbv,
            format: 0,
            num_elements: 0,
            buffer_offset: offset,
            cbv_size: size,
            ..buffer_plan(DescriptorViewKind::Cbv)
        }
    }

    #[test]
    fn cbv_offset_is_aligned_and_its_window_fits_the_buffer() {
        let shape = buffer(1024);
        // Offset 0, the buffer base itself.
        assert_eq!(cbv_plan(0, 512).check(&shape), Ok(()));
        // Offset 256 with a 256-byte window: 256 + 256 == 512 fits.
        assert_eq!(cbv_plan(256, 256).check(&shape), Ok(()));
        // The last full window: 768 + 256 == 1024 ends exactly at the buffer.
        assert_eq!(cbv_plan(768, 256).check(&shape), Ok(()));
        // A misaligned offset is the offset's own refusal, whatever the size.
        for offset in [1, 16, 128, 255, 257, 1000] {
            assert_eq!(
                cbv_plan(offset, 256).check(&shape),
                Err(refusal::CBV_OFFSET),
                "offset {offset}"
            );
        }
        // offset + size past the buffer end, with a checked add.
        assert_eq!(cbv_plan(768, 512).check(&shape), Err(refusal::CBV_SIZE));
        assert_eq!(cbv_plan(1024, 256).check(&shape), Err(refusal::CBV_OFFSET));
        assert_eq!(
            cbv_plan(u64::MAX & !255, 256).check(&shape),
            Err(refusal::CBV_OFFSET),
            "a window that wraps is never in bounds"
        );
        assert_eq!(
            cbv_plan(256, 256).check(&buffer(511)),
            Err(refusal::CBV_SIZE),
            "the window end crosses the 511-byte buffer"
        );
        assert_eq!(cbv_plan(256, 256).check(&buffer(512)), Ok(()));
        // A non-CBV plan carries no offset and no extent.
        for kind in [DescriptorViewKind::Srv, DescriptorViewKind::Uav] {
            let plan = DescriptorViewPlan {
                buffer_offset: 256,
                ..buffer_plan(kind)
            };
            assert_eq!(plan.check(&buffer(64)), Err(refusal::DIMENSION));
        }
        assert_eq!(refusal::CBV_OFFSET, "descriptor-cbv-offset");
        assert_eq!(CBV_ALIGNMENT, 256);
    }

    #[test]
    fn texture_srv_uav_forms_are_valid() {
        let two_d = texture(RESOURCE_DIMENSION_TEXTURE2D, 4, 1, 1);
        assert_eq!(texture_plan(DescriptorViewKind::Srv).check(&two_d), Ok(()));
        let uav = DescriptorViewPlan {
            mip: 2,
            ..texture_plan(DescriptorViewKind::Uav)
        };
        assert_eq!(uav.check(&two_d), Ok(()));
        let plane = DescriptorViewPlan {
            format: 20, // combined depth/stencil with a second plane
            plane: 1,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(plane.check(&two_d), Ok(()));

        let array = texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 8, 1);
        let array_plan = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE2D_ARRAY,
            array_size: 4,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(array_plan.check(&array), Ok(()));

        let cube_like = texture(RESOURCE_DIMENSION_TEXTURE3D, 1, 4, 1);
        let three_d = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE3D,
            // A 3D view carries its depth window: the console record has no
            // depth span, so the seam writes the parent's whole depth at the
            // view's mip. An unset W size is the shape
            // `three_d_view_carries_its_depth_window` refuses, not a valid form.
            w_size: 4,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(three_d.check(&cube_like), Ok(()));

        let ms = texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 1, 4);
        let ms_plan = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE2D_MS,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(ms_plan.check(&ms), Ok(()));
    }

    #[test]
    fn stride_and_format_rules_are_named() {
        let shape = buffer(1024);
        for stride in [3, 5, 7, 9, 15, 32] {
            let plan = DescriptorViewPlan {
                format: 0,
                stride,
                ..buffer_plan(DescriptorViewKind::Srv)
            };
            assert_eq!(plan.check(&shape), Err(refusal::STRIDE));
        }
        let raw_stride = DescriptorViewPlan {
            format: 39,
            raw: true,
            stride: 4,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        // Raw and structured are exclusive: the raw view's exact format makes
        // the view kind, not a stride, the first rule it breaks.
        assert_eq!(raw_stride.check(&shape), Err(refusal::BUFFER_VIEW_KIND));

        let zero_format = DescriptorViewPlan {
            format: 0,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(zero_format.check(&shape), Err(refusal::FORMAT_UNKNOWN));
        let unknown_format = DescriptorViewPlan {
            format: 9999,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(unknown_format.check(&shape), Err(refusal::FORMAT_UNKNOWN));
        let structured_format = DescriptorViewPlan {
            format: 28,
            stride: 4,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            structured_format.check(&shape),
            Err(refusal::FORMAT_UNKNOWN)
        );
        let texture_zero = DescriptorViewPlan {
            format: 0,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            texture_zero.check(&texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 1, 1)),
            Err(refusal::FORMAT_UNKNOWN)
        );
    }

    #[test]
    fn buffer_range_must_fit_resource() {
        let shape = buffer(16);
        let past_end = DescriptorViewPlan {
            num_elements: 5,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            past_end.check(&shape),
            Err(refusal::ARRAY_OUT_OF_RESOURCE)
        );
        let bad_first = DescriptorViewPlan {
            first_element: 4,
            num_elements: 1,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(bad_first.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        let empty = DescriptorViewPlan {
            num_elements: 0,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(empty.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        let overflow = DescriptorViewPlan {
            first_element: u64::MAX,
            num_elements: 16,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(overflow.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
    }

    #[test]
    fn texture_mip_array_plane_and_sample_rules_are_named() {
        let two_d = texture(RESOURCE_DIMENSION_TEXTURE2D, 2, 1, 1);
        let bad_mip = DescriptorViewPlan {
            mip: 2,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(bad_mip.check(&two_d), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        let bad_plane = DescriptorViewPlan {
            plane: 1,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(bad_plane.check(&two_d), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        let plane_3d = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE3D,
            plane: 1,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            plane_3d.check(&texture(RESOURCE_DIMENSION_TEXTURE3D, 1, 4, 1)),
            Err(refusal::DIMENSION)
        );
        let bad_array = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE2D_ARRAY,
            array_size: 2,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            bad_array.check(&texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 1, 1)),
            Err(refusal::ARRAY_OUT_OF_RESOURCE)
        );
        let zero_array = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE2D_ARRAY,
            array_size: 0,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            zero_array.check(&texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 4, 1)),
            Err(refusal::ARRAY_OUT_OF_RESOURCE)
        );
        let single_array_gt_one = DescriptorViewPlan {
            array_size: 2,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            single_array_gt_one.check(&texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 4, 1)),
            Err(refusal::ARRAY_OUT_OF_RESOURCE)
        );
        let ms_no_samples = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE2D_MS,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            ms_no_samples.check(&texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 1, 1)),
            Err(refusal::DIMENSION)
        );
        let non_ms_multisampled = texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 1, 4);
        assert_eq!(
            texture_plan(DescriptorViewKind::Srv).check(&non_ms_multisampled),
            Err(refusal::DIMENSION)
        );
        assert_eq!(
            texture_plan(DescriptorViewKind::Srv).check(&texture(
                RESOURCE_DIMENSION_TEXTURE2D,
                0,
                1,
                1
            )),
            Err(refusal::TEXTURE_UNPROVEN)
        );
        assert_eq!(
            texture_plan(DescriptorViewKind::Srv).check(&texture(
                RESOURCE_DIMENSION_TEXTURE2D,
                1,
                0,
                1
            )),
            Err(refusal::TEXTURE_UNPROVEN)
        );
    }

    #[test]
    fn kind_dimension_resource_and_counter_refusals_are_named() {
        let buffer_shape = buffer(64);
        let texture_shape = texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 1, 1);

        let cbv_texture = DescriptorViewPlan {
            kind: DescriptorViewKind::Cbv,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(cbv_texture.check(&texture_shape), Err(refusal::VIEW_KIND));

        assert_eq!(
            buffer_plan(DescriptorViewKind::Srv).check(&texture_shape),
            Err(refusal::RESOURCE_MISSING)
        );
        assert_eq!(
            texture_plan(DescriptorViewKind::Srv).check(&buffer_shape),
            Err(refusal::RESOURCE_MISSING)
        );

        let bad_dimension = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE2D,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(bad_dimension.check(&buffer_shape), Err(refusal::DIMENSION));

        let bad_texture_dimension = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE3D,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            bad_texture_dimension.check(&texture_shape),
            Err(refusal::DIMENSION)
        );

        let unknown_dimension = DescriptorViewPlan {
            dimension: 99,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            unknown_dimension.check(&texture_shape),
            Err(refusal::DIMENSION)
        );

        let counter = DescriptorViewPlan {
            counter: true,
            ..buffer_plan(DescriptorViewKind::Uav)
        };
        assert_eq!(
            counter.check(&buffer_shape),
            Err(refusal::UAV_COUNTER_UNPORTED)
        );
        let srv_counter = DescriptorViewPlan {
            counter: true,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(srv_counter.check(&buffer_shape), Err(refusal::VIEW_KIND));

        let nonzero_texture_field = DescriptorViewPlan {
            mip: 1,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            nonzero_texture_field.check(&buffer_shape),
            Err(refusal::DIMENSION)
        );
    }

    #[test]
    fn array_view_first_slice_is_a_window_inside_the_resource() {
        let shape = texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 8, 1);
        let base = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE2D_ARRAY,
            array_size: 4,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        // First slice zero: the original whole-front window.
        assert_eq!(base.check(&shape), Ok(()));
        // A non-zero first slice with an in-bounds count.
        let window = DescriptorViewPlan {
            first_array_slice: 3,
            array_size: 5,
            ..base
        };
        assert_eq!(window.check(&shape), Ok(()), "3 + 5 == 8 fits");
        let last = DescriptorViewPlan {
            first_array_slice: 7,
            array_size: 1,
            ..base
        };
        assert_eq!(last.check(&shape), Ok(()), "the last slice alone");
        // Past the resource end, and a count of zero.
        let past = DescriptorViewPlan {
            first_array_slice: 4,
            array_size: 5,
            ..base
        };
        assert_eq!(past.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        let at_end = DescriptorViewPlan {
            first_array_slice: 8,
            array_size: 1,
            ..base
        };
        assert_eq!(at_end.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        let empty = DescriptorViewPlan {
            first_array_slice: 2,
            array_size: 0,
            ..base
        };
        assert_eq!(empty.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        let overflow = DescriptorViewPlan {
            first_array_slice: u32::MAX,
            array_size: 2,
            ..base
        };
        assert_eq!(overflow.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));

        // 1D and 2DMS arrays use the same window rule.
        let one_d = texture(RESOURCE_DIMENSION_TEXTURE1D, 1, 4, 1);
        let one_d_window = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE1D_ARRAY,
            first_array_slice: 1,
            array_size: 3,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(one_d_window.check(&one_d), Ok(()));
        let one_d_past = DescriptorViewPlan {
            array_size: 4,
            ..one_d_window
        };
        assert_eq!(one_d_past.check(&one_d), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        let ms = texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 4, 4);
        let ms_window = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE2D_MS_ARRAY,
            first_array_slice: 2,
            array_size: 2,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(ms_window.check(&ms), Ok(()));
        let ms_past = DescriptorViewPlan {
            array_size: 3,
            ..ms_window
        };
        assert_eq!(ms_past.check(&ms), Err(refusal::ARRAY_OUT_OF_RESOURCE));

        // A single-slice view names no first slice: not slice 1 of the
        // resource.
        let single = DescriptorViewPlan {
            first_array_slice: 1,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            single.check(&texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 4, 1)),
            Err(refusal::ARRAY_OUT_OF_RESOURCE)
        );
        // A buffer carries no first slice either.
        let buffer_slice = DescriptorViewPlan {
            first_array_slice: 1,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(buffer_slice.check(&buffer(64)), Err(refusal::DIMENSION));
    }

    #[test]
    fn three_d_view_carries_its_depth_window() {
        let shape = texture(RESOURCE_DIMENSION_TEXTURE3D, 2, 8, 1);
        let base = DescriptorViewPlan {
            dimension: VIEW_DIMENSION_TEXTURE3D,
            w_size: 8,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(base.check(&shape), Ok(()), "mip 0 spans all 8 W slices");
        // The mip 1 depth is 8 >> 1 == 4: no clamp, no zero.
        let mip_one = DescriptorViewPlan {
            mip: 1,
            w_size: 4,
            ..base
        };
        assert_eq!(mip_one.check(&shape), Ok(()));

        // A zero W size is not the whole volume; the old `.max(1)` would have
        // written 1 here.
        let zero = DescriptorViewPlan { w_size: 0, ..base };
        assert_eq!(zero.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        // A depth past the resource's own.
        let too_deep = DescriptorViewPlan {
            w_size: 9,
            ..base
        };
        assert_eq!(too_deep.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        let mip_too_deep = DescriptorViewPlan {
            mip: 1,
            w_size: 8,
            ..base
        };
        assert_eq!(mip_too_deep.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        // A window that does not end at the volume edge is not the volume the
        // record names.
        let short = DescriptorViewPlan {
            first_w_slice: 2,
            w_size: 4,
            ..base
        };
        assert_eq!(short.check(&shape), Err(refusal::ARRAY_OUT_OF_RESOURCE));
        // A depth whose shifted value is zero.
        let deep_mip = DescriptorViewPlan {
            mip: 4,
            w_size: 1,
            ..base
        };
        assert_eq!(
            deep_mip.check(&texture(RESOURCE_DIMENSION_TEXTURE3D, 8, 8, 1)),
            Err(refusal::ARRAY_OUT_OF_RESOURCE)
        );
        // A volume over a volume-less resource is refused by the depth check,
        // never given a fabricated size.
        assert_eq!(
            DescriptorViewPlan {
                w_size: 0,
                ..base
            }
            .check(&texture(RESOURCE_DIMENSION_TEXTURE3D, 1, 0, 1)),
            Err(refusal::TEXTURE_UNPROVEN)
        );

        // A non-3D plan carries no W slice.
        let two_d_w = DescriptorViewPlan {
            w_size: 4,
            ..texture_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(
            two_d_w.check(&texture(RESOURCE_DIMENSION_TEXTURE2D, 1, 1, 1)),
            Err(refusal::DIMENSION)
        );
    }

    #[test]
    fn buffer_view_kinds_are_exclusive_and_raw_is_r32_typeless() {
        let shape = buffer(64);
        // Raw: R32_TYPELESS and no stride.
        let raw = DescriptorViewPlan {
            format: FORMAT_R32_TYPELESS,
            raw: true,
            num_elements: 16,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(raw.check(&shape), Ok(()));
        assert_eq!(
            DescriptorViewPlan {
                kind: DescriptorViewKind::Uav,
                ..raw
            }
            .check(&shape),
            Ok(())
        );
        // A raw view of any other format is not a raw view.
        for format in [0, 28, 38, 40] {
            let wrong = DescriptorViewPlan { format, ..raw };
            assert_eq!(
                wrong.check(&shape),
                Err(refusal::BUFFER_VIEW_KIND),
                "raw format {format}"
            );
        }
        // Raw with a stride.
        let raw_stride = DescriptorViewPlan { stride: 4, ..raw };
        assert_eq!(raw_stride.check(&shape), Err(refusal::BUFFER_VIEW_KIND));
        // Structured: UNKNOWN format and a stride.
        let structured = DescriptorViewPlan {
            format: 0,
            stride: 8,
            num_elements: 8,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(structured.check(&shape), Ok(()));
        // Structured with a real format is not structured.
        let structured_typed = DescriptorViewPlan { format: 28, ..structured };
        assert_eq!(
            structured_typed.check(&shape),
            Err(refusal::FORMAT_UNKNOWN)
        );
        // Structured and raw together.
        let both = DescriptorViewPlan { raw: true, ..structured_typed };
        assert_eq!(both.check(&shape), Err(refusal::BUFFER_VIEW_KIND));
        // Typed: a format and no stride.
        assert_eq!(buffer_plan(DescriptorViewKind::Srv).check(&shape), Ok(()));
        let typed_raw = DescriptorViewPlan {
            raw: true,
            ..buffer_plan(DescriptorViewKind::Srv)
        };
        assert_eq!(typed_raw.check(&shape), Err(refusal::BUFFER_VIEW_KIND));
        assert_eq!(FORMAT_R32_TYPELESS, 39);
        assert_eq!(refusal::BUFFER_VIEW_KIND, "descriptor-buffer-view-kind");
    }

    #[test]
    fn kind_tag_decode_refuses_sampler_and_unknown() {
        assert_eq!(
            DescriptorViewKind::from_portable_tag(0),
            Ok(DescriptorViewKind::Srv)
        );
        assert_eq!(
            DescriptorViewKind::from_portable_tag(1),
            Ok(DescriptorViewKind::Uav)
        );
        assert_eq!(
            DescriptorViewKind::from_portable_tag(2),
            Ok(DescriptorViewKind::Cbv)
        );
        assert_eq!(
            DescriptorViewKind::from_portable_tag(3),
            Err(refusal::SAMPLER_UNPORTED)
        );
        assert_eq!(
            DescriptorViewKind::from_portable_tag(9),
            Err(refusal::VIEW_KIND)
        );
    }
}
