//! Regression fixtures for the proposed static-sampler order tags on
//! native NVIDIA drivers. The production pipeline hashes the serialized
//! root signature as-is and does not prime a driver table or append tags.
//! Keep the reference table and the encoding checks independent of D3D12.

use vint_shader::emit::StaticSampler;

/// Filter, the three address modes, LOD bias (bits), anisotropy, comparison,
/// border, least and greatest LOD (bits).
type Words = [u32; 10];

/// Every static sampler of the title's shaders and of `shaders/replace`
/// (25 from upstream #1858 + 2 pixel-shader samplers from #3431).
/// The indices are part of the reference encoding.
const TITLE: [Words; 27] = [
    [0x15, 0x3, 0x3, 0x3, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x1, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x3, 0x3, 0x3, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x14, 0x3, 0x3, 0x3, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x95, 0x4, 0x4, 0x3, 0x0, 0x1, 0x4, 0x2, 0x0, 0x41400000],
    [0x15, 0x4, 0x4, 0x3, 0x0, 0x1, 0x1, 0x2, 0x0, 0x41400000],
    [0x15, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x1, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x95, 0x3, 0x3, 0x3, 0x0, 0x1, 0x4, 0x0, 0x0, 0x41400000],
    [0x14, 0x1, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x55, 0x1, 0x1, 0x1, 0x0, 0x4, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x3, 0x1, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x14, 0x1, 0x1, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x55, 0x4, 0x4, 0x4, 0x0, 0x4, 0x1, 0x0, 0x0, 0x41400000],
    [0x14, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x55, 0x3, 0x3, 0x3, 0x0, 0x4, 0x1, 0x0, 0x0, 0x41400000],
    [0x55, 0x3, 0x3, 0x3, 0x0, 0x8, 0x1, 0x0, 0x0, 0x41400000],
    [
        0x55, 0x1, 0x1, 0x1, 0xbfc00000, 0x2, 0x1, 0x0, 0x0, 0x41400000,
    ],
    [0x15, 0x4, 0x4, 0x4, 0x0, 0x1, 0x1, 0x2, 0x0, 0x41400000],
    [
        0x15, 0x1, 0x1, 0x1, 0xbf000000, 0x1, 0x1, 0x0, 0x0, 0x41400000,
    ],
    [0x15, 0x3, 0x4, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x4, 0x4, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x4, 0x4, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x15, 0x3, 0x3, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    // #3431: remaining two pixel-shader static samplers (linear mirror, point clamp/clamp/wrap)
    [0x15, 0x2, 0x2, 0x2, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
    [0x0, 0x3, 0x3, 0x1, 0x0, 0x1, 0x1, 0x0, 0x0, 0x41400000],
];

const GENERATION: u32 = 1;

/// The anisotropic filters (`D3D12_FILTER_ANISOTROPIC` 0x55 and its
/// comparison, minimum and maximum forms).
fn anisotropic(filter: u32) -> bool {
    filter & 0x7f == 0x55
}

fn raised_tag(samplers: &[StaticSampler], floor: Option<u32>) -> Vec<u8> {
    let changed = samplers.iter().any(|s| {
        crate::sampler::raised(s.max_anisotropy, anisotropic(s.filter), floor) != s.max_anisotropy
    });
    match floor {
        Some(n) if changed => [b"anisotropy at least".as_slice(), &n.to_le_bytes()].concat(),
        _ => Vec::new(),
    }
}

fn places_in(
    made: &mut Vec<Words>,
    samplers: &[StaticSampler],
    run: impl Fn() -> u128,
    mut unlisted: impl FnMut(&Words),
) -> Vec<u8> {
    let mut places = Vec::with_capacity(samplers.len());
    for s in samplers {
        let w = words(s);
        let place = made.iter().position(|m| *m == w).unwrap_or_else(|| {
            unlisted(&w);
            made.push(w);
            made.len() - 1
        });
        places.push((place as u32, (TITLE.get(place) != Some(&w)).then(&run)));
    }
    encode(&places)
}

fn encode(places: &[(u32, Option<u128>)]) -> Vec<u8> {
    if places.is_empty() {
        return Vec::new();
    }
    let mut name = b"sampler places".to_vec();
    name.extend(GENERATION.to_le_bytes());
    for &(place, run) in places {
        name.extend(place.to_le_bytes());
        if let Some(run) = run {
            name.extend(run.to_le_bytes());
        }
    }
    name
}

fn words(s: &StaticSampler) -> Words {
    let [u, v, w] = s.address;
    [
        s.filter,
        u,
        v,
        w,
        s.mip_lod_bias.to_bits(),
        s.max_anisotropy,
        s.comparison,
        s.border,
        s.min_lod.to_bits(),
        s.max_lod.to_bits(),
    ]
}

fn sampler(w: &Words) -> StaticSampler {
    StaticSampler {
        filter: w[0],
        address: [w[1], w[2], w[3]],
        mip_lod_bias: f32::from_bits(w[4]),
        max_anisotropy: w[5],
        comparison: w[6],
        border: w[7],
        min_lod: f32::from_bits(w[8]),
        max_lod: f32::from_bits(w[9]),
    }
}

#[test]
fn the_titles_samplers_are_distinct() {
    let distinct: std::collections::HashSet<_> = TITLE.iter().collect();
    assert_eq!(distinct.len(), TITLE.len());
}

#[test]
fn places_lookup_encodes_title_and_unlisted_with_generation() {
    use std::cell::Cell;
    let root = b"a serialized root signature".as_slice();
    let named =
        |places: &[u8]| super::blobs::name("compute", &[root, places].concat(), &[b"code"], "");
    let tag = |places: &[u32]| {
        let mut bytes = b"sampler places".to_vec();
        bytes.extend(GENERATION.to_le_bytes());
        places.iter().for_each(|p| bytes.extend(p.to_le_bytes()));
        bytes
    };
    let run_id = 0x0123_4567_89ab_cdef_0011_2233_4455_6677u128;
    let runs = Cell::new(0);
    let run = || {
        runs.set(runs.get() + 1);
        run_id
    };
    let made_now = Cell::new(0);
    let mut made = TITLE.to_vec();

    for (i, w) in TITLE.iter().enumerate() {
        let now = places_in(&mut made, &[sampler(w)], run, |_| {
            made_now.set(made_now.get() + 1)
        });
        assert_eq!(now, tag(&[i as u32]));
    }
    let two = places_in(
        &mut made,
        &[sampler(&TITLE[3]), sampler(&TITLE[5])],
        run,
        |_| unreachable!(),
    );
    assert_eq!(two, tag(&[3, 5]));
    assert_eq!(
        (runs.get(), made_now.get(), made.len()),
        (0, 0, TITLE.len())
    );

    let mut other = TITLE[0];
    other[4] = 0.25f32.to_bits();
    let first = places_in(
        &mut made,
        &[sampler(&TITLE[2]), sampler(&other)],
        run,
        |w| {
            assert_eq!(*w, other);
            made_now.set(made_now.get() + 1);
        },
    );
    let mut own = tag(&[2, TITLE.len() as u32]);
    own.extend(run_id.to_le_bytes());
    assert_eq!(first, own);
    assert_eq!(
        (runs.get(), made_now.get(), made.len(), made[TITLE.len()]),
        (1, 1, TITLE.len() + 1, other)
    );
    assert!(places_in(&mut made, &[], run, |_| unreachable!()).is_empty());
    assert_eq!(
        named(&[]),
        super::blobs::name("compute", root, &[b"code"], "")
    );
}
#[test]
fn a_raised_sampler_names_another_blob_and_an_unchanged_one_does_not() {
    let four = || {
        TITLE
            .iter()
            .find(|w| anisotropic(w[0]) && w[5] == 4)
            .map(sampler)
            .expect("a 4x sampler")
    };
    let linear = || {
        TITLE
            .iter()
            .find(|w| !anisotropic(w[0]))
            .map(sampler)
            .expect("a linear sampler")
    };
    assert!(raised_tag(&[four(), linear()], None).is_empty());
    assert!(raised_tag(&[linear()], Some(16)).is_empty());
    let tag = raised_tag(&[linear(), four()], Some(16));
    assert!(!tag.is_empty() && tag != raised_tag(&[four()], Some(8)));
    assert!(raised_tag(&[four()], Some(4)).is_empty());
    let mut levels: Vec<u32> = TITLE
        .iter()
        .filter(|w| anisotropic(w[0]))
        .map(|w| w[5])
        .collect();
    levels.sort_unstable();
    assert_eq!(levels, vec![2, 4, 4, 4, 8]);
}
