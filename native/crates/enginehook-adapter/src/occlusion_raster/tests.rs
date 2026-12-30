use super::*;

/// A small generator of the tests' own: the same triangles on every machine.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number in `low..high`.
    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// A number no set-up would give on purpose.
    fn odd(&mut self) -> f32 {
        [f32::NAN, -f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -0.0, 1.0e30, -1.0e30, f32::MIN_POSITIVE / 4.0, 3.0e9][self.below(10) as usize]
    }
}

/// The record of a triangle through three points, with a depth plane; the
/// form the rasterisers read: value at a pixel = `a + b * y - c * x`.
fn triangle(points: [[f32; 2]; 3], depth: [f32; 3]) -> Record {
    let [mut p, mut q, r] = points;
    if (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]) < 0.0 {
        std::mem::swap(&mut p, &mut q);
    }
    let mut record = Record::default();
    for (k, (from, to)) in [(p, q), (q, r), (r, p)].into_iter().enumerate() {
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        (record.a[k], record.b[k], record.c[k]) = (from[0] * dy - from[1] * dx, dx, dy);
    }
    (record.a[3], record.b[3], record.c[3]) = (depth[0], depth[1], depth[2]);
    let (xs, ys) = (points.map(|p| p[0]), points.map(|p| p[1]));
    let (least, most) = (|v: [f32; 3]| v.into_iter().fold(f32::MAX, f32::min), |v: [f32; 3]| v.into_iter().fold(f32::MIN, f32::max));
    record.d = [least(xs).floor(), most(xs), least(ys).floor(), most(ys)];
    record
}

/// Triangles around a tile at `origin`: most as a set-up would leave them,
/// `reach` pixels across at most, some with a field no set-up would give.
fn records(dice: &mut Dice, origin: [f32; 2], reach: f32, n: usize) -> Vec<Record> {
    (0..n)
        .map(|_| {
            let centre = [origin[0] + dice.between(-6.0, 38.0), origin[1] + dice.between(-6.0, 30.0)];
            let mut record = triangle(std::array::from_fn(|_| [centre[0] + dice.between(0.0, reach), centre[1] + dice.between(0.0, reach)]), [dice.between(0.0, 1.0), dice.between(-0.01, 0.01), dice.between(-0.01, 0.01)]);
            match dice.below(12) {
                0 => {
                    let (field, place, odd) = (dice.below(4), dice.below(4) as usize, dice.odd());
                    match field {
                        0 => record.a[place] = odd,
                        1 => record.b[place] = odd,
                        2 => record.c[place] = odd,
                        _ => record.d[place] = odd,
                    }
                }
                1 => record = Record { a: std::array::from_fn(|_| dice.between(-50.0, 50.0)), b: std::array::from_fn(|_| dice.between(-2.0, 2.0)), c: std::array::from_fn(|_| dice.between(-2.0, 2.0)), d: record.d },
                _ => {}
            }
            record
        })
        .collect()
}

/// A tile with something in every sample, among it what a `max` treats specially.
fn tile(dice: &mut Dice) -> Box<[f32; TILE]> {
    let mut tile = Box::new([0.0; TILE]);
    for sample in tile.iter_mut() {
        *sample = match dice.below(40) {
            0 => -0.0,
            1 => f32::NAN,
            2 => -1.5,
            _ => dice.between(-0.25, 0.75),
        };
    }
    tile
}

/// The same bits, or a NaN in both.
fn same(a: &[f32; TILE], b: &[f32; TILE]) -> Result<(), String> {
    match a.iter().zip(b.iter()).position(|(a, b)| a.to_bits() != b.to_bits() && !(a.is_nan() && b.is_nan())) {
        None => Ok(()),
        Some(at) => Err(format!("sample {at} (row {}, pixel {}, sample {}): {:#010x} and {:#010x}", at / ROW, at % ROW / 4, at % 4, a[at].to_bits(), b[at].to_bits())),
    }
}

#[test]
fn a_triangle_writes_its_depth_where_it_covers_and_plus_zero_where_it_does_not() {
    // Every edge holds everywhere (or nowhere), depth 0.75 flat.
    let flat = |edge: f32, d: [f32; 4]| Record { a: [edge, edge, edge, 0.75], b: [0.0; 4], c: [0.0; 4], d };
    let origin = [32.0, 24.0];
    // Small: the 4 x 4 pixels at the box's corner, clamped into the tile.
    let mut tile = Box::new([-2.0f32; TILE]);
    scalar::small(&[0], &[flat(1.0, [37.0, 39.0, 29.0, 31.0])], &mut tile, origin);
    for (at, sample) in tile.iter().enumerate() {
        let (row, pixel) = (at / ROW, at % ROW / 4);
        let inside = (5..9).contains(&row) && (5..9).contains(&pixel);
        assert_eq!(*sample, if inside { 0.75 } else { -2.0 }, "row {row} pixel {pixel}");
    }
    // A corner past the tile's end is clamped to its last block; a test that
    // fails still writes: a sample below zero becomes +0.0.
    scalar::small(&[0], &[flat(-1.0, [500.0, 501.0, -9.0, -8.0])], &mut tile, origin);
    for (at, sample) in tile.iter().enumerate() {
        let (row, pixel) = (at / ROW, at % ROW / 4);
        let expected = if row < 4 && pixel >= 28 { 0.0 } else if (5..9).contains(&row) && (5..9).contains(&pixel) { 0.75 } else { -2.0 };
        assert_eq!(sample.to_bits(), f32::to_bits(expected), "row {row} pixel {pixel}");
    }
    // Whatever the bounds hold, at each of the driver's twelve origins the
    // block stays inside the tile.
    for origin in (0..12).map(|tile| [32.0 * (tile % 4) as f32, 24.0 * (tile / 4) as f32]) {
        for bound in [f32::NAN, -f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0e30, 3.0e9, -0.0, 1.0e-40, origin[0] + 27.999, origin[1] + 31.0] {
            let (x, y, ..) = scalar::corner([bound; 4], origin);
            assert!(x <= 28 && y <= 20, "{origin:?} {bound}");
        }
    }

    // Large: the cells of 8 x 6 pixels the box reaches, whole.
    let mut tile = Box::new([-2.0f32; TILE]);
    let record = flat(1.0, [41.0, 50.0, 25.0, 37.0]);
    assert_eq!(scalar::cells(&record, origin), 0b0000_0110_0110_0110);
    scalar::large(&[0], &[record], &mut tile, origin);
    for (at, sample) in tile.iter().enumerate() {
        let (row, pixel) = (at / ROW, at % ROW / 4);
        assert_eq!(*sample, if row < 18 && (8..24).contains(&pixel) { 0.75 } else { -2.0 }, "row {row} pixel {pixel}");
    }
    // Edges that hold nowhere: no cell, nothing written, not even +0.0.
    scalar::large(&[0], &[flat(-1.0, [32.0, 64.0, 24.0, 48.0])], &mut tile, origin);
    assert_eq!(tile.iter().filter(|s| **s == 0.0).count(), 0);
    // A real triangle: its inside is written, a far corner is not.
    let mut tile = Box::new([0.0f32; TILE]);
    scalar::large(&[0], &[triangle([[34.0, 26.0], [60.0, 28.0], [36.0, 46.0]], [0.5, 0.0, 0.0])], &mut tile, origin);
    assert_eq!((tile[10 * ROW + 10 * 4], tile[20 * ROW + 30 * 4]), (0.5, 0.0));
}

/// One of our forms: list, count, records, tile, origin.
#[cfg(target_arch = "x86_64")]
type Draw = unsafe fn(*const u16, usize, *const Record, *mut f32, [f32; 2]);

/// 400 generated lists through the reference and through a form of ours.
#[cfg(target_arch = "x86_64")]
fn the_reference_s_bits(draw_small: Draw, draw_large: Draw) {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let (mut written, mut cells_seen) = (0usize, 0u32);
    for round in 0..400 {
        let origin = [32.0 * dice.below(4) as f32, 24.0 * dice.below(3) as f32];
        let large = round % 2 == 1;
        let records = records(&mut dice, origin, if large { 40.0 } else { 4.0 }, 48);
        let list: Vec<u16> = (0..40).map(|_| dice.below(48) as u16).collect();
        let start = tile(&mut dice);
        let (mut reference, mut ours) = (start.clone(), start.clone());
        if large {
            scalar::large(&list, &records, &mut reference, origin);
            // SAFETY: the caller checked the processor; the list's numbers are inside the records.
            unsafe { draw_large(list.as_ptr(), list.len(), records.as_ptr(), ours.as_mut_ptr(), origin) };
            cells_seen |= list.iter().fold(0, |all, &n| all | u32::from(scalar::cells(&records[usize::from(n)], origin)));
        } else {
            scalar::small(&list, &records, &mut reference, origin);
            // SAFETY: as above.
            unsafe { draw_small(list.as_ptr(), list.len(), records.as_ptr(), ours.as_mut_ptr(), origin) };
        }
        same(&reference, &ours).unwrap_or_else(|what| panic!("round {round} (large: {large}): {what}"));
        written += reference.iter().zip(start.iter()).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
    }
    // The rounds did draw: samples changed, and every cell was reached.
    assert!(written > 100_000, "{written}");
    assert_eq!(cells_seen, 0xFFFF);
}

#[cfg(target_arch = "x86_64")]
#[test]
fn the_wide_form_gives_the_reference_s_bits() {
    if !wide_here() {
        println!("occlusion_raster: no AVX-512 on this processor, the wide form was NOT run");
        return;
    }
    the_reference_s_bits(wide::small, wide::large);
}

#[cfg(target_arch = "x86_64")]
#[test]
fn the_form_of_256_bits_gives_the_reference_s_bits() {
    assert!(half_here(), "a processor without AVX2 and FMA runs neither the title nor these tests");
    the_reference_s_bits(half::small, half::large);
}

/// The processor's "in use" word for the extended state.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "xsave")]
unsafe fn state_in_use() -> u64 {
    // SAFETY: the caller checked that the processor reads this word.
    unsafe { core::arch::x86_64::_xgetbv(1) }
}

/// Whether this processor reports a register set to zero as not in use: one
/// of the high registers and a mask register are set, then zeroed.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,xsave")]
unsafe fn zero_is_rest() -> bool {
    // SAFETY: registers only; the caller checked AVX-512 and the state word.
    unsafe {
        core::arch::asm!("vpternlogd zmm20, zmm20, zmm20, 0xff", "kxnorw k3, k3, k3", out("zmm20") _, out("k3") _);
        let set = state_in_use();
        core::arch::asm!("vpxord xmm20, xmm20, xmm20", "kxorw k3, k3, k3", out("zmm20") _, out("k3") _);
        set & 0xA0 == 0xA0 && state_in_use() & 0xA0 == 0
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn the_wide_form_leaves_the_state_as_256_bit_code_does() {
    // Bits of the word: 2 the upper halves of the 256-bit registers, 5 the
    // mask registers, 6 the upper halves of the first sixteen 512-bit
    // registers, 7 the other sixteen. Readable where leaf 0xD, sub-leaf 1 says so.
    let readable = std::arch::is_x86_feature_detected!("xsave") && core::arch::x86_64::__cpuid_count(0xD, 1).eax & 0b100 != 0;
    if !wide_here() || !readable {
        println!("occlusion_raster: the state check was NOT run (AVX-512: {}, state word readable: {readable})", wide_here());
        return;
    }
    // SAFETY: both checked above.
    let tracked = unsafe { zero_is_rest() };
    let mut dice = Dice(7);
    let records = records(&mut dice, [0.0, 0.0], 30.0, 16);
    let list: Vec<u16> = (0..16).collect();
    let mut ours = tile(&mut dice);
    // SAFETY: AVX-512 is here; the list's numbers are inside the records.
    let after_large = unsafe {
        wide::large(list.as_ptr(), list.len(), records.as_ptr(), ours.as_mut_ptr(), [0.0, 0.0]);
        state_in_use()
    };
    // SAFETY: as above.
    let after_small = unsafe {
        wide::small(list.as_ptr(), list.len(), records.as_ptr(), ours.as_mut_ptr(), [0.0, 0.0]);
        state_in_use()
    };
    // The upper halves always; the registers only AVX-512 has where the
    // processor says when they are at rest.
    let must = if tracked { 0b1110_0100 } else { 0b0100_0100 };
    if !tracked {
        println!("occlusion_raster: this processor does not report zeroed registers as at rest, bits 5 and 7 were NOT checked");
    }
    assert_eq!((after_large & must, after_small & must), (0, 0), "{after_large:#x} {after_small:#x}");
}

#[cfg(target_arch = "x86_64")]
#[test]
fn the_form_of_256_bits_leaves_the_state_as_it_found_it() {
    let readable = std::arch::is_x86_feature_detected!("xsave") && core::arch::x86_64::__cpuid_count(0xD, 1).eax & 0b100 != 0;
    if !half_here() || !readable {
        println!("occlusion_raster: the state check of the 256-bit form was NOT run (state word readable: {readable})");
        return;
    }
    let mut dice = Dice(7);
    let records = records(&mut dice, [0.0, 0.0], 30.0, 16);
    let list: Vec<u16> = (0..16).collect();
    let mut ours = tile(&mut dice);
    // SAFETY: AVX2 and FMA are here, the word is readable; the list's numbers are inside the records.
    let (before, after_large, after_small) = unsafe {
        let before = state_in_use();
        half::large(list.as_ptr(), list.len(), records.as_ptr(), ours.as_mut_ptr(), [0.0, 0.0]);
        let after_large = state_in_use();
        half::small(list.as_ptr(), list.len(), records.as_ptr(), ours.as_mut_ptr(), [0.0, 0.0]);
        (before, after_large, state_in_use())
    };
    // The upper halves at rest, and nothing of AVX-512 in use that was not before.
    for after in [after_large, after_small] {
        assert_eq!((after & 0b100, after & 0xE0 & !before), (0, 0), "{before:#x} {after:#x}");
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod installed {
    use std::sync::atomic::Ordering::Relaxed;

    use enginehook_seam::sitetable::{Field, SiteTable};
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

    use super::super::install::{Form, Mode, decode, form, install_table};
    use super::super::{Record, TILE, direct, scalar};
    use super::{Dice, records, tile};

    const ROWS: &str = include_str!("../../sites/occlusion-raster.toml");
    const SMALL: usize = 0x528_35CF;
    const LARGE: usize = 0x528_3601;

    fn table() -> SiteTable {
        SiteTable::parse(ROWS).expect("the rows parse")
    }

    struct FakeImage(usize);

    impl FakeImage {
        fn new(table: &SiteTable) -> Self {
            // SAFETY: a fresh read-write allocation.
            let base = unsafe { VirtualAlloc(std::ptr::null(), 0x529_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
            assert_ne!(base, 0);
            for site in &table.sites {
                // SAFETY: inside the allocation.
                unsafe { std::ptr::copy_nonoverlapping(site.bytes.as_ptr(), (base + site.rva.unwrap() as usize) as *mut u8, site.bytes.len()) };
            }
            FakeImage(base)
        }

        fn at(&self, rva: usize) -> &[u8] {
            // SAFETY: inside the allocation.
            unsafe { std::slice::from_raw_parts((self.0 + rva) as *const u8, 5) }
        }
    }

    impl Drop for FakeImage {
        fn drop(&mut self) {
            // SAFETY: the allocation made in `new`.
            unsafe { VirtualFree(self.0 as *mut _, 0, MEM_RELEASE) };
        }
    }

    #[test]
    fn the_rows_decode_and_other_facts_are_refused() {
        let table = table();
        assert!(table.verify_sites().is_empty());
        let rows: Vec<_> = table.sites.iter().map(|site| decode(site).expect("decodes")).collect();
        assert_eq!(rows.iter().map(|row| (row.rva, row.large, row.target_rva)).collect::<Vec<_>>(), [(SMALL, false, 0x528_36E0), (LARGE, true, 0x528_3BF0)]);
        for (key, value) in [("target_rva", Field::Int(0x528_36E1)), ("form", Field::Str("tiny".into()))] {
            let mut table = table.clone();
            table.sites[0].fields.insert(key.into(), value);
            assert_eq!(decode(&table.sites[0]).err().map(|r| r.name()), Some("occlusion-raster-site-row"), "{key}");
        }
        // Two rows of the same rasteriser are no table of this seam.
        let mut twice = table.clone();
        twice.sites[1] = twice.sites[0].clone();
        let image = FakeImage::new(&table);
        assert_eq!(install_table(&twice, image.0, &table.image, Mode::Ours(Form::Half)).unwrap_err().name(), "occlusion-raster-site-row");
    }

    #[test]
    fn the_form_is_the_widest_the_processor_runs_unless_the_run_asks_for_the_other() {
        assert_eq!(form(true, true, false), Ok(Form::Wide));
        assert_eq!(form(true, true, true), Ok(Form::Half));
        assert_eq!(form(false, true, false), Ok(Form::Half));
        assert_eq!(form(false, true, true), Ok(Form::Half));
        for asked in [false, true] {
            assert_eq!(form(false, false, asked).unwrap_err().name(), "occlusion-raster-processor");
            // AVX-512 without AVX2 and FMA is no processor; asked for the other form, it has none.
            assert_eq!(form(true, false, asked).map_err(|r| r.name()), if asked { Err("occlusion-raster-processor") } else { Ok(Form::Wide) });
        }
    }

    /// Stand-ins for the title's rasterisers: the reference, on the caller's tile.
    extern "system" fn title_small(list: *const u16, count: u32, records: *const Record, tile: *mut f32, origin: *const [f32; 4]) -> usize {
        // SAFETY: the test's own arguments.
        unsafe { scalar::small(std::slice::from_raw_parts(list, count as usize), std::slice::from_raw_parts(records, 48), &mut *tile.cast::<[f32; TILE]>(), [(*origin)[0], (*origin)[1]]) };
        77
    }

    extern "system" fn title_large(list: *const u16, count: u32, records: *const Record, tile: *mut f32, origin: *const [f32; 4]) -> usize {
        // SAFETY: the test's own arguments.
        unsafe { scalar::large(std::slice::from_raw_parts(list, count as usize), std::slice::from_raw_parts(records, 48), &mut *tile.cast::<[f32; TILE]>(), [(*origin)[0], (*origin)[1]]) };
        78
    }

    /// A stand-in that draws nothing: the comparison must say so.
    extern "system" fn title_idle(_: *const u16, _: u32, _: *const Record, _: *mut f32, _: *const [f32; 4]) -> usize {
        79
    }

    /// One test for everything that writes the seam's statics.
    #[test]
    fn refusals_write_nothing_then_both_calls_are_redirected_to_ours() {
        let table = table();
        let image = FakeImage::new(&table);
        let mut other = table.image.clone();
        other.blake3 = "0".repeat(64);
        assert_eq!(install_table(&table, image.0, &other, Mode::Ours(Form::Half)).unwrap_err().name(), "occlusion-raster-image-mismatch");
        // SAFETY: inside the allocation, here and below.
        unsafe { ((image.0 + LARGE + 2) as *mut u8).write(0x00) };
        assert_eq!(install_table(&table, image.0, &table.image, Mode::Ours(Form::Half)).unwrap_err().name(), "occlusion-raster-site-bytes");
        assert_eq!(image.at(SMALL), &table.sites[0].bytes[..]);
        unsafe { ((image.0 + LARGE + 2) as *mut u8).write(table.sites[1].bytes[2]) };
        assert_eq!((image.at(SMALL), image.at(LARGE)), (&table.sites[0].bytes[..], &table.sites[1].bytes[..]));
        install_table(&table, image.0, &table.image, Mode::Ours(Form::Half)).expect("installed");
        for (rva, site) in [(SMALL, 0), (LARGE, 1)] {
            assert_eq!(image.at(rva)[0], 0xE8);
            assert_ne!(image.at(rva)[1..], table.sites[site].bytes[1..]);
        }
        assert_eq!((direct::TITLE_SMALL.load(Relaxed), direct::TITLE_LARGE.load(Relaxed)), (image.0 + 0x528_36E0, image.0 + 0x528_3BF0));

        let wide = super::super::wide_here();
        if !wide {
            println!("occlusion_raster: no AVX-512 on this processor, the hooks of the wide form were NOT run");
        }
        let mut dice = Dice(0xC0FFEE);
        let origin = [32.0, 24.0, 32.0, 32.0];
        let list: Vec<u16> = (0..40).map(|_| dice.below(48) as u16).collect();
        let cases = [(false, title_small as *const () as usize, 77), (true, title_large as *const () as usize, 78)];
        for (half, (large, stand_in, answer)) in [true, false].into_iter().filter(|half| *half || wide).flat_map(|half| cases.map(|case| (half, case))) {
            let records = records(&mut dice, [32.0, 24.0], if large { 40.0 } else { 4.0 }, 48);
            let start = tile(&mut dice);
            let mut reference = start.clone();
            if large { scalar::large(&list, &records, &mut reference, [32.0, 24.0]) } else { scalar::small(&list, &records, &mut reference, [32.0, 24.0]) };
            assert_ne!(reference.map(f32::to_bits), start.map(f32::to_bits));
            let title = if large { &direct::TITLE_LARGE } else { &direct::TITLE_SMALL };
            // In the title's place: the title's rasteriser is not called (one
            // that draws nothing stands in), the tile is the reference's, the
            // answer the title's own form of it.
            title.store(title_idle as *const () as usize, Relaxed);
            let mut ours = start.clone();
            let hook = match (large, half) {
                (false, false) => direct::small::<false>,
                (false, true) => direct::small::<true>,
                (true, false) => direct::large::<false>,
                (true, true) => direct::large::<true>,
            };
            assert_eq!(hook(list.as_ptr(), 40, records.as_ptr(), ours.as_mut_ptr(), &origin), if large { 0 } else { 40 });
            super::same(&reference, &ours).expect("the reference's tile");
            // The large one does nothing for a count below 1.
            let mut none = start.clone();
            let idle = if half { direct::large::<true> } else { direct::large::<false> };
            assert_eq!(idle(list.as_ptr(), 0, records.as_ptr(), none.as_mut_ptr(), &origin), 0);
            assert_eq!(idle(list.as_ptr(), u32::MAX, records.as_ptr(), none.as_mut_ptr(), &origin), 0);
            assert_eq!(none.map(f32::to_bits), start.map(f32::to_bits));
            title.store(stand_in, Relaxed);
            let _ = answer;
            #[cfg(feature = "telemetry")]
            {
                use super::super::beside;
                // Beside: the title's answer comes back and the title's tile is the one written.
                let hook = match (large, half) {
                    (false, false) => beside::small::<false>,
                    (false, true) => beside::small::<true>,
                    (true, false) => beside::large::<false>,
                    (true, true) => beside::large::<true>,
                };
                let mut theirs = start.clone();
                assert_eq!(hook(list.as_ptr(), 40, records.as_ptr(), theirs.as_mut_ptr(), &origin), answer);
                assert_eq!(theirs.map(f32::to_bits), reference.map(f32::to_bits));
                // The comparison itself: none against the reference, some against a title that draws nothing.
                assert_eq!(beside::difference(&theirs, &reference), (0, 0));
                assert_ne!(beside::difference(&start, &reference).0, 0);
                title.store(title_idle as *const () as usize, Relaxed);
                let mut idle = start.clone();
                assert_eq!(hook(list.as_ptr(), 40, records.as_ptr(), idle.as_mut_ptr(), &origin), 79);
                assert_eq!(idle.map(f32::to_bits), start.map(f32::to_bits));
            }
        }
    }
}
