//! Run the adapter and the signed SDK on synthetic surfaces, without a title.
use super::*;
use crate::host::{Host, transition};
use crate::hostmem::Pool;

const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const FROM: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;
const TO: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;

/// Finite values within the normal range of a half, or zero.
fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    if v.abs() < 6.2e-5 {
        return 0;
    }
    (((bits >> 16) & 0x8000) + (((bits & 0x7fff_ffff) + 0x1000 - 0x3800_0000) >> 13)) as u16
}

fn unhalf(h: u16) -> f32 {
    if h & 0x7c00 == 0 {
        return 0.;
    }
    f32::from_bits((u32::from(h & 0x8000) << 16) | ((u32::from(h & 0x7fff) << 13) + 0x3800_0000))
}

fn halves(v: [f32; 4]) -> Vec<u8> {
    v.iter().flat_map(|&v| half(v).to_le_bytes()).collect()
}

fn location(
    r: &ID3D12Resource,
    f: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed for recording while the resource is live.
        pResource: unsafe { std::mem::transmute_copy(r) },
        Type: if f.is_some() {
            D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT
        } else {
            D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX
        },
        Anonymous: match f {
            Some(f) => D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f },
            None => D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        },
    }
}

fn footprint(h: &Host, r: &ID3D12Resource) -> (D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u64) {
    let (mut at, mut total) = (D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(), 0);
    // SAFETY: a live one-mip texture and outputs for one subresource.
    unsafe {
        h.device.GetCopyableFootprints(&r.GetDesc(), 0, 1, 0, Some(&mut at), None, None, Some(&mut total))
    };
    (at, total)
}

/// Fills a texture in the read state. The list holds the upload.
fn fill(h: &Host, list: &HostList, r: &ID3D12Resource, texel: impl Fn(u32, u32) -> Vec<u8>) {
    let (at, total) = footprint(h, r);
    let f = at.Footprint;
    let (upload, mapped) = h.upload_buffer(Pool::Upload, total).unwrap();
    // SAFETY: each row lies within its pitch in the mapped upload.
    unsafe {
        for y in 0..f.Height {
            let row: Vec<u8> = (0..f.Width).flat_map(|x| texel(x, y)).collect();
            assert!(row.len() <= f.RowPitch as usize);
            let to = mapped.add((y * f.RowPitch) as usize);
            std::ptr::copy_nonoverlapping(row.as_ptr(), to, row.len());
        }
        upload.Unmap(0, None);
        list.list.ResourceBarrier(&[transition(r, READ, TO)]);
        list.list.CopyTextureRegion(&location(r, None), 0, 0, 0, &location(&upload, Some(at)), None);
        list.list.ResourceBarrier(&[transition(r, TO, READ)]);
    }
    list.hold(Box::new(upload));
}

fn run(h: &Host, list: HostList) {
    list.close();
    h.execute(&[&list]);
    // SAFETY: a live device.
    unsafe { h.device.GetDeviceRemovedReason() }.unwrap();
}

/// The texels of a half-float texture in the read state.
fn read(h: &Host, r: &ID3D12Resource) -> Vec<[f32; 4]> {
    let (at, total) = footprint(h, r);
    let f = at.Footprint;
    let back = h.read_back_buffer(Pool::ReadBack, total).unwrap();
    let list = h.new_list().unwrap();
    // SAFETY: execution completes before the mapped rows are read.
    unsafe {
        list.list.ResourceBarrier(&[transition(r, READ, FROM)]);
        list.list.CopyTextureRegion(&location(&back, Some(at)), 0, 0, 0, &location(r, None), None);
        list.list.ResourceBarrier(&[transition(r, FROM, READ)]);
        run(h, list);
        let mut data = null_mut();
        back.Map(0, None, Some(&mut data)).unwrap();
        let mut out = Vec::new();
        for y in 0..f.Height {
            let row = data.cast::<u8>().add((y * f.RowPitch) as usize).cast::<[u16; 4]>();
            out.extend((0..f.Width as usize).map(|x| row.add(x).read().map(unhalf)));
        }
        back.Unmap(0, None);
        out
    }
}

fn camera() -> Camera {
    let unit = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    Camera {
        view: unit,
        projection: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 0., -1.], [0., 0., 0.1, 0.]],
        position: [0.; 3],
        jitter: [0.; 2],
    }
}

#[test]
#[ignore = "requires a D3D12 device"]
fn adapter_supplies_true_normals_and_glass_object_motion() {
    let h = crate::host::host().expect("D3D12 device");
    let full = [64, 64];
    let texture = |size, format| gpu::image(&h.device, size, format, READ).unwrap();
    let floats = |v: &[f32]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    let pair = |v: [f32; 2]| v.iter().flat_map(|&v| half(v).to_le_bytes()).collect::<Vec<_>>();
    // 12-bit octahedral pairs: +Z, and a facet about 25 degrees away from it.
    let (straight, facet) = (0x80_0800u32, 0x80_0a00u32);
    let camera = camera();
    let prepare = |channel: Surface, bound: u32, sources: &[&ID3D12Resource], list: HostList| {
        let kernels = gpu::Kernels::create(&h.device, channel).unwrap();
        let images = gpu::Images::create(&h.device, full, channel, false).unwrap();
        let bindings = gpu::Bindings::new(&h.device, &images).unwrap();
        let mut constants = camera.constants(&camera, full);
        constants[23] = bound;
        bindings.prepare(&list, &kernels, &images, &constants, sources);
        // `prepare` leaves the denoiser's output ready to write.
        // SAFETY: a private image on this list.
        unsafe { list.list.ResourceBarrier(&[transition(&images.filtered, WRITE, READ)]) };
        run(h, list);
        let [_, motion, normal, albedo, ..] = &images.inputs;
        [read(h, motion), read(h, normal), read(h, albedo)]
    };

    // A rough floor 5 units away, with rays sampled far from its normal.
    let list = h.new_list().unwrap();
    let rays = [32, 32];
    let radiance = texture(rays, DXGI_FORMAT_R11G11B10_FLOAT);
    let distances = texture(rays, DXGI_FORMAT_R16G16_FLOAT);
    let metadata = texture(rays, DXGI_FORMAT_R32_UINT);
    let depth = texture(rays, DXGI_FORMAT_R32_FLOAT);
    let velocity = texture(full, DXGI_FORMAT_R16G16_FLOAT);
    let surface = texture(full, DXGI_FORMAT_R8G8B8A8_UNORM);
    let reflectance = texture(full, DXGI_FORMAT_R8G8B8A8_UNORM);
    let geometry = texture(full, DXGI_FORMAT_R32_FLOAT);
    fill(h, &list, &radiance, |_, _| 0x7803_c01eu32.to_le_bytes().to_vec());
    fill(h, &list, &distances, |_, _| pair([3., 0.]));
    fill(h, &list, &metadata, |_, _| (0x8000_0000 | facet).to_le_bytes().to_vec());
    fill(h, &list, &depth, |_, _| floats(&[5.]));
    fill(h, &list, &velocity, |_, _| pair([2., 0.]));
    fill(h, &list, &surface, |_, _| vec![0x00, 0x08, 0x80, 128]);
    fill(h, &list, &reflectance, |_, _| vec![51; 4]);
    fill(h, &list, &geometry, |_, _| floats(&[0.1 / 5.]));
    let sources =
        [&radiance, &distances, &metadata, &depth, &velocity, &surface, &reflectance, &geometry];
    let [motion, normal, albedo] = prepare(Surface::Opaque, 0, &sources, list);
    let at = 16 * 32 + 16;
    assert!((normal[at][0] - 0.5).abs() < 0.002, "the surface's own normal: {:?}", normal[at]);
    assert!((normal[at][2] - 128. / 255.).abs() < 0.002, "{:?}", normal[at]);
    assert!((motion[at][0] - 2. / 64.).abs() < 1.0e-4, "{:?}", motion[at]);
    assert!(albedo[at][3] == 1. && (0.02..0.2).contains(&albedo[at][0]), "{:?}", albedo[at]);

    // A pane at 5 units, with one ray in each block. The right half has a
    // surface just behind it and the left half one far away.
    let list = h.new_list().unwrap();
    let pane = texture(full, DXGI_FORMAT_R32G32_UINT);
    // The title keeps this depth in a texture with a stencil plane.
    let mut behind: Option<ID3D12Resource> = None;
    // SAFETY: a valid one-mip depth texture description and output slot.
    unsafe {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut desc = velocity.GetDesc();
        desc.Format = DXGI_FORMAT_R32G8X24_TYPELESS;
        desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        h.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, READ, None, &mut behind)
            .unwrap();
    }
    let behind = behind.unwrap();
    fill(h, &list, &metadata, |x, y| {
        let code = if (x | y) & 1 == 0 { 0x8000_0000 | straight } else { u32::MAX };
        code.to_le_bytes().to_vec()
    });
    fill(h, &list, &pane, |_, _| {
        [(1 << 24) | straight, (0.1f32 / 5.).to_bits()].map(u32::to_le_bytes).concat()
    });
    fill(h, &list, &behind, |x, _| floats(&[0.1 / if x < 32 { 20. } else { 5.2 }]));
    let sources = [&radiance, &distances, &metadata, &pane, &velocity, &behind];
    let [motion, normal, _] = prepare(Surface::Glass, 1, &sources, list);
    let row = 8 * 16;
    assert!(normal[row + 2][0] > 0.49 && motion[row + 2][0].abs() < 1.0e-4, "{:?}", motion[row + 2]);
    assert!((motion[row + 13][0] - 2. / 64.).abs() < 1.0e-4, "{:?}", motion[row + 13]);

    let list = h.new_list().unwrap();
    let sources = [&radiance, &distances, &metadata, &pane, &radiance, &radiance];
    let [motion, ..] = prepare(Surface::Glass, 0, &sources, list);
    assert!(motion[row + 13][0].abs() < 1.0e-4, "camera motion without velocity");
}

/// Error against the clean reflection, then the change from frame to frame.
fn score(h: &Host, stability: Option<f32>, drift: u32, noise: f32) -> [f32; 2] {
    let full = [1024, 576];
    let setup = Setup { flags: 0, stability };
    let work = Work::with(full, Surface::Opaque, setup, 0).expect("signed SDK in VINT_FSR_PATH");
    let camera = camera();
    let clean = |x: u32, frame: u32| {
        if ((x + frame * drift / 4) / 4).is_multiple_of(2) { 0.2f32 } else { 0.8 }
    };
    let (mut error, mut flicker, mut count) = (0f64, 0f64, 0f64);
    let mut before: Vec<[f32; 4]> = Vec::new();
    for frame in 0..40u32 {
        let list = h.new_list().unwrap();
        let [z, motion, normal, albedo, noisy, _] = &work.images.inputs;
        if frame == 0 {
            fill(h, &list, z, |_, _| (-5f32).to_le_bytes().to_vec());
            fill(h, &list, motion, |_, _| halves([0.; 4]));
            fill(h, &list, normal, |_, _| halves([0.5, 0.5, 0.08, 0.]));
            fill(h, &list, albedo, |_, _| halves([0.05, 0.05, 0.05, 1.]));
        }
        fill(h, &list, noisy, |x, y| {
            let mut r = (x + y * 512 + frame * 512 * 288 + 1).wrapping_mul(0x9e37_79b9);
            r = (r ^ (r >> 15)).wrapping_mul(0x85eb_ca6b);
            r = (r ^ (r >> 13)).wrapping_mul(0xc2b2_ae35);
            let random = (r ^ (r >> 16)) as f32 / u32::MAX as f32;
            let v = clean(x, frame) * (1. + noise * (2. * random - 1.));
            halves([v, v, v, 3.])
        });
        // SAFETY: a private image, in the state `prepare` gives it.
        unsafe { list.list.ResourceBarrier(&[transition(&work.images.filtered, READ, WRITE)]) };
        assert_eq!(work.denoise(&list, frame.into(), &camera, &camera, frame == 0), ffx::OK);
        run(h, list);
        if frame < 23 {
            continue;
        }
        let now = read(h, &work.images.filtered);
        if frame > 23 {
            for y in 40..248 {
                for x in 40..472 {
                    let i = y * 512 + x;
                    let truth = clean(x as u32, frame);
                    error += f64::from(now[i][0] - truth).powi(2);
                    let step = now[i][0] - before[i][0];
                    flicker += f64::from(step - truth + clean(x as u32, frame - 1)).powi(2);
                    count += 1.;
                }
            }
        }
        before = now;
    }
    [error, flicker].map(|v| (v / count).sqrt() as f32)
}

#[test]
#[ignore = "requires VINT_FSR_PATH and a supported Radeon"]
fn stability_zero_follows_reflections_best() {
    let h = crate::host::host().expect("D3D12 device");
    // Still and moving stripes, with light and heavy ray noise.
    for (drift, noise) in [(0, 0.1), (0, 0.6), (4, 0.1), (4, 0.6)] {
        let scores = [Some(0.), Some(0.5), None].map(|s| score(h, s, drift, noise));
        println!("drift {drift}/4, noise {noise}, [error, flicker] at 0, 0.5, default: {scores:?}");
        assert!(scores[1..].iter().all(|s| scores[0][0] < s[0]), "{scores:?}");
    }
}

#[test]
#[ignore = "requires VINT_FSR_PATH and a supported Radeon"]
fn sdk_debug_view_writes_its_target() {
    let h = crate::host::host().expect("D3D12 device");
    let setup = Setup { flags: ENABLE_DEBUGGING | ENABLE_VALIDATION, stability: Some(0.) };
    let work = Work::with([1024, 576], Surface::Opaque, setup, AMD_VIEW).expect("signed SDK");
    let camera = camera();
    for frame in 0..3u64 {
        let list = h.new_list().unwrap();
        let [z, motion, normal, albedo, noisy, _] = &work.images.inputs;
        fill(h, &list, z, |_, _| (-5f32).to_le_bytes().to_vec());
        fill(h, &list, motion, |_, _| halves([0.; 4]));
        fill(h, &list, normal, |_, _| halves([0.5, 0.5, 0.08, 0.]));
        fill(h, &list, albedo, |_, _| halves([0.05, 0.05, 0.05, 1.]));
        fill(h, &list, noisy, |x, _| halves([x as f32 / 512.; 4]));
        // SAFETY: as in `score`.
        unsafe { list.list.ResourceBarrier(&[transition(&work.images.filtered, READ, WRITE)]) };
        assert_eq!(work.denoise(&list, frame, &camera, &camera, frame == 0), ffx::OK);
        run(h, list);
    }
    let view = read(h, work.images.debug.as_ref().unwrap());
    let drawn = view.iter().filter(|p| p[3] > 0. && p[..3].iter().any(|&c| c > 0.)).count();
    assert!(drawn > view.len() / 20, "{drawn} of {} pixels", view.len());
}
