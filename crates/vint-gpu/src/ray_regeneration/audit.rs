//! Bench-only spot checks. No wait on the renderer. A sample describes
//! one full-resolution lighting pixel per 8x8 block. The counters are
//! evidence of signal changes, not a judgement of visual quality.
use super::*;
use crate::host::transition;
const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const COPY: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;

struct Samples {
    channel: Surface,
    frame: u64,
    texture: ID3D12Resource,
    width: usize,
    height: usize,
    pitch: usize,
    consumers: Arc<AtomicU64>,
}

impl Drop for Samples {
    fn drop(&mut self) {
        let bindings = self.consumers.load(Ordering::Acquire);
        if bindings == 0 {
            tracing::info!(channel=?self.channel,frame=self.frame,"RR GPU sample has no lighting bindings");
            return;
        }
        let mut ptr = null_mut();
        // SAFETY: the list retains this allocation until fence retirement.
        // The texture copy writes width * 16 bytes per row.
        if unsafe { self.texture.Map(0, None, Some(&mut ptr)) }.is_err() || ptr.is_null() {
            return;
        }
        let mut used = 0_u64;
        let mut filtered = 0_u64;
        let mut changed = 0_u64;
        let mut invalid = 0_u64;
        let mut centre = 0_u64;
        let mut native = 0.0_f64;
        let mut output = 0.0_f64;
        let mut error = 0.0_f64;
        for y in 0..self.height {
            // SAFETY: rows are 256-byte aligned and in bounds of the mapped buffer.
            let row = unsafe {
                std::slice::from_raw_parts(
                    ptr.cast::<u8>().add(y * self.pitch).cast::<[f32; 4]>(),
                    self.width,
                )
            };
            for (x, &[from_input, from_native, a, b]) in row.iter().enumerate() {
                if ![from_input, from_native, a, b]
                    .into_iter()
                    .all(f32::is_finite)
                {
                    invalid += 1;
                } else if from_input >= 0. {
                    used += 1;
                    filtered += u64::from(from_input > 1e-5);
                    changed += u64::from(from_native > 1e-5);
                    native += f64::from(a);
                    output += f64::from(b);
                    error += f64::from(from_native);
                    if from_native > 1e-5
                        && (self.width * 2 / 5..self.width * 3 / 5).contains(&x)
                        && (self.height * 2 / 5..self.height * 3 / 5).contains(&y)
                    {
                        centre += 1;
                    }
                }
            }
        }
        // SAFETY: no references into the mapping escape above, read only.
        unsafe {
            self.texture
                .Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }))
        };
        tracing::info!(channel=?self.channel,frame=self.frame,bindings,grid=self.width*self.height,used,filtered,changed,centre,invalid,
            mean_delta=error/(used.max(1) as f64),ratio=output/native.max(1e-10),"RR GPU sample");
    }
}

pub(super) fn copy(list: &HostList, work: &Work, frame: u64, consumers: Arc<AtomicU64>) {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var("VINT_PICTURE_CAPTURES").as_deref() == Ok("1"))
        || !(frame.is_multiple_of(30) || crate::capture::picture_due(frame))
    {
        return;
    }
    let [w, h] = work.full.map(|s| s.div_ceil(8));
    let pitch = (w * 16).next_multiple_of(256);
    let Some(texture) = crate::host::host().and_then(|host| {
        host.read_back_buffer(crate::hostmem::Pool::ReadBack, u64::from(pitch * h))
    }) else {
        return;
    };
    let source = &work.images.samples;
    // SAFETY: the footprint describes the entire private, single-mip audit
    // surface. The list owns both resources through GPU completion.
    unsafe {
        let dest = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&texture),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                        Width: w,
                        Height: h,
                        Depth: 1,
                        RowPitch: pitch,
                    },
                },
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(source),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        list.list.ResourceBarrier(&[transition(source, READ, COPY)]);
        list.list.CopyTextureRegion(&dest, 0, 0, 0, &from, None);
        list.list.ResourceBarrier(&[transition(source, COPY, READ)]);
    }
    list.hold(Box::new(Samples {
        channel: work.channel,
        frame,
        texture,
        width: w as usize,
        height: h as usize,
        pitch: pitch as usize,
        consumers,
    }));
}
