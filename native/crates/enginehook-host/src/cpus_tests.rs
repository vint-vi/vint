use super::*;

// VINT, 2026-12-30. Decode placement uses physical cores, including SMT.
#[test]
fn direct_hints_keep_spare_physical_cores_first() {
    for count in [6, 8, 12, 16] {
        let mut cpus = smt(count);
        for cpu in &mut cpus { cpu.cache = u8::from(cpu.core >= count / 2); }
        let original = placement(&cpus);
        let hints = decoder_order(&cpus, false);
        assert_eq!(bits(&hints), bits(&original.background));
        assert_eq!(hints.len(), original.background.len());
        if count == 16 {
            assert_eq!(&hints[..5], &[28, 30, 29, 31, 27]);
            assert!(hints[5..13].iter().all(|&id| id < 16));
            let free = decoder_order(&cpus, true);
            assert_eq!(free.iter().filter(|&&id| id >= 16).count(), 2);
            assert!(free.len() >= 8);
        }
    }
    let mixed = hybrid(6, true, 8);
    assert_eq!(decoder_order(&mixed, true), placement(&mixed).background);
}

fn smt(cores: u8) -> Vec<Cpu> {
    (0..cores * 2)
        .map(|logical| Cpu { logical, core: logical / 2, cache: 0, class: 0 })
        .collect()
}

#[test]
fn eight_cores_spare_only_what_no_pinned_title_thread_uses() {
    let order = placement(&smt(8)).order;
    assert_eq!(order, [0, 2, 4, 6, 8, 10, 12, 14, 1, 3, 5, 7, 9, 11, 13, 15]);
    // Title processors 0..12 hold its frame threads; 14 and 15 are never
    // asked for.
    assert_eq!(spare_of(&order), [15, 13]);
    // Title processor 13 (mask 0x2000) is the audio worker's only one.
    let audio = order[0x2000u32.trailing_zeros() as usize];
    assert_eq!(audio, 11);
    assert!(!spare_of(&order).contains(&audio));
}

#[test]
fn a_large_host_spares_every_processor_past_the_pinned_ones() {
    let order = placement(&smt(12)).order;
    assert_eq!(spare_of(&order), [23, 21, 19, 17, 15, 13, 11, 9, 7, 5]);
}

#[test]
fn a_small_host_still_spares_the_last_two() {
    let order = placement(&smt(6)).order;
    assert_eq!(spare_of(&order), [11, 9]);
    assert_eq!(spare_of(&[0]), [0]);
    assert!(spare_of(&[]).is_empty());
}

/// `fast` cores of the fast class, with a second thread each if `smt`, then
/// `slow` cores of one thread, all on one cache.
fn hybrid(fast: u8, smt: bool, slow: u8) -> Vec<Cpu> {
    let threads = if smt { fast * 2 } else { fast };
    let core = |logical| if smt { logical / 2 } else { logical };
    (0..threads)
        .map(|logical| Cpu { logical, core: core(logical), cache: 0, class: 1 })
        .chain((threads..threads + slow).map(|logical| Cpu { logical, core: 64 + logical, cache: 0, class: 0 }))
        .collect()
}

/// The title's masks: job workers, main and recording threads, its audio
/// worker, its other audio threads, the render thread and others.
const JOBS: usize = 0xFF;
const FRAME: usize = 0x1F00;
const AUDIO: usize = 0x2000;
const AUDIO_HELPERS: usize = 0x3F00;
const CONSOLE: usize = 0x3FFF;

#[test]
fn a_host_with_fast_and_slow_cores_gives_a_mask_a_class() {
    // (fast cores, two threads each, slow cores), the processors of frame and
    // audio, of the job workers and of the frame for a waiting job worker.
    for ((fast, smt, slow), frame, jobs, room) in [
        ((8, true, 16), 0xFFFF, 0xFFFF, 16),
        ((6, true, 8), 0xFFF, 0xF_FFFF, 12),
        ((6, true, 4), 0xFFF, 0xFFFF, 12),
        ((8, false, 16), 0xFF, 0xFF_FFFF, 8),
        ((6, false, 8), 0x3F, 0x3FFF, 6),
        // Too few fast threads for the frame's six: Windows chooses.
        ((2, true, 8), 0xFFF, 0xFFF, 12),
    ] {
        let on = placement(&hybrid(fast, smt, slow));
        let every = (1 << on.order.len()) - 1;
        for mask in [FRAME, AUDIO, AUDIO_HELPERS, 1 << 8, 0x3FF] {
            assert_eq!(on.mask(mask), frame, "{mask:#x} on {fast} {smt} {slow}");
        }
        for mask in [JOBS, 1, 0x80] {
            assert_eq!(on.mask(mask), jobs, "{mask:#x} on {fast} {smt} {slow}");
        }
        // With 14 processors or fewer this mask is also the one that asks for nothing.
        assert_eq!(on.mask(CONSOLE), if on.order.len() > 14 { frame } else { every });
        assert_eq!(on.mask(every), every, "no wish stays none");
        assert_eq!(on.mask(0), 0);
        assert_eq!(on.frame_processors(), room);
    }
}

/// [`hybrid`] with two more slow cores on a cache of their own.
fn with_low_power(fast: u8, slow: u8) -> Vec<Cpu> {
    let mut cpus = hybrid(fast, true, slow);
    let next = cpus.len() as u8;
    cpus.extend([next, next + 1].map(|logical| Cpu { logical, core: 64 + logical, cache: 9, class: 0 }));
    cpus
}

#[test]
fn low_power_cores_get_no_work_of_the_frame() {
    // 6 fast, 8 slow and 2 low-power cores: 22 processors.
    let mut cpus = with_low_power(6, 8);
    for _ in 0..2 {
        let on = placement(&cpus);
        assert_eq!((on.mask(FRAME), on.mask(JOBS)), (0xFFF, 0xF_FFFF));
        assert_eq!(on.mask(0x3F_FFFF), 0x3F_FFFF, "no wish stays none");
        assert_eq!(on.waited, [11, 9]);
        assert!(on.background.iter().copied().eq((14..20).rev()));
        // The same if Windows gives them a class of their own below the slow one.
        cpus.iter_mut().filter(|c| c.cache == 0).for_each(|c| c.class += 1);
    }
    // 2 fast, 8 slow and 2 low-power cores: the frame has no fast class of its own.
    let on = placement(&with_low_power(2, 8));
    assert_eq!((on.mask(FRAME), on.mask(JOBS), on.frame_processors()), (0xFFF, 0xFFF, 12));

    // Slow cores that all have a cache of their own are no low-power cores.
    let mut apart = hybrid(4, true, 8);
    apart.iter_mut().filter(|c| c.class == 0).for_each(|c| c.cache = 1);
    assert_eq!(placement(&apart).mask(JOBS), 0xFFFF);
    // Nor are those of a second group that has fast cores and a cache too.
    let mut two = hybrid(4, true, 8);
    two.iter_mut().filter(|c| c.logical % 8 >= 4).for_each(|c| c.cache = 1);
    assert_eq!(placement(&two).mask(JOBS), 0xFFFF);
}

#[test]
fn a_class_is_found_wherever_windows_numbers_it() {
    let fast = [0u8, 1, 6, 7, 8, 9, 18, 19];
    let cpus: Vec<Cpu> =
        (0..20).map(|logical| Cpu { logical, core: logical, cache: 0, class: u8::from(fast.contains(&logical)) }).collect();
    let on = placement(&cpus);
    assert_eq!(on.mask(FRAME), 0b1100_0000_0011_1100_0011);
    assert_eq!(on.mask(JOBS), 0xF_FFFF);
}

#[test]
fn like_cores_are_given_out_one_by_one() {
    let own = |count: u8| placement(&(0..count).map(|logical| Cpu { logical, core: logical, cache: 0, class: 0 }).collect::<Vec<_>>());
    for mask in [1, JOBS, FRAME, AUDIO, CONSOLE, 0xFFFF] {
        assert_eq!(own(16).mask(mask), mask);
    }
    // Eight cores of two threads: jobs a core each, the frame beside them.
    let on = placement(&smt(8));
    let masks = [JOBS, FRAME, AUDIO, AUDIO_HELPERS, CONSOLE, 0xFFFF, 0];
    assert_eq!(masks.map(|mask| on.mask(mask)), [0x5555, 0x2AA, 0x800, 0xAAA, 0x5FFF, 0xFFFF, 0]);
    // Two caches: one per core on the first, then on the second.
    let cpus: Vec<Cpu> = (0..32).map(|logical| Cpu { logical, core: logical / 2, cache: logical / 16, class: 0 }).collect();
    let on = placement(&cpus);
    assert_eq!([JOBS, FRAME, AUDIO].map(|mask| on.mask(mask)), [0x5555, 0x155_0000, 0x400_0000]);
    // The cache with most cores comes first even if it is not number 0.
    let cpus = [(0, 0), (1, 1), (2, 1), (3, 1)].map(|(logical, cache)| Cpu { logical, core: logical, cache, class: 0 });
    assert_eq!(placement(&cpus).order, [1, 2, 3, 0]);
    // A waiting job worker counts what it always counted.
    for cores in [4, 6, 8, 12, 16] {
        assert_eq!(placement(&smt(cores)).frame_processors(), usize::from(cores) * 2);
    }
}

#[test]
fn a_mask_past_the_hosts_processors_is_all_of_them() {
    let on = placement(&smt(6));
    assert_eq!(on.mask(JOBS), 0x55F);
    for mask in [FRAME, AUDIO, AUDIO_HELPERS, CONSOLE, 1 << 40] {
        assert_eq!(on.mask(mask), 0xFFF);
    }
    assert_eq!(placement(&[]).mask(1), 0);
}

#[test]
fn a_host_of_64_processors_has_a_whole_mask() {
    let on = placement(&smt(32));
    assert_eq!((on.mask(usize::MAX), on.mask(1 << 63)), (usize::MAX, 1 << 63));
}

/// What Windows does with the two masks the title could not have: the reason
/// for [`Placement::mask`]'s answers.
#[cfg(windows)]
#[test]
fn windows_refuses_a_processor_it_has_not_got_and_takes_none_as_all() {
    use windows_sys::Win32::System::SystemInformation::GROUP_AFFINITY;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadGroupAffinity, SetThreadGroupAffinity};
    let Some(on) = host_placement() else { return };
    let absent = on.order.len();
    std::thread::spawn(move || {
        let set = |mask| unsafe {
            SetThreadGroupAffinity(GetCurrentThread(), &GROUP_AFFINITY { Mask: mask, ..Default::default() }, std::ptr::null_mut())
        };
        if absent < 64 {
            assert_eq!(set(1 << absent), 0);
        }
        for title in [JOBS, FRAME, AUDIO, AUDIO_HELPERS, CONSOLE, 0] {
            assert_ne!(set(on.mask(title)), 0, "{title:#x}");
        }
        let mut now = GROUP_AFFINITY::default();
        unsafe { GetThreadGroupAffinity(GetCurrentThread(), &mut now) };
        assert_eq!(now.Mask, bits(&on.order));
    })
    .join()
    .unwrap();
}

#[test]
fn a_mixed_host_keeps_the_two_lists_apart() {
    let lists = |fast, smt, slow| {
        let on = placement(&hybrid(fast, smt, slow));
        (on.waited, on.background)
    };
    // The two fast threads past the title's 14, or the last two there are.
    assert_eq!(lists(8, true, 16), (vec![15, 13], (16..32).rev().collect()));
    assert_eq!(lists(6, true, 8), (vec![11, 9], (14..20).rev().collect()));
    assert_eq!(lists(6, true, 4), (vec![11, 9], vec![15, 14]));
    assert_eq!(lists(8, false, 16), (vec![7, 6], (14..24).rev().collect()));
    for (fast, smt, slow) in [(2, true, 8), (4, true, 4), (4, true, 8), (1, false, 1), (7, true, 1), (6, false, 8)] {
        let cpus = hybrid(fast, smt, slow);
        let class = |logical: &u8| cpus[usize::from(*logical)].class;
        let on = placement(&cpus);
        assert!(!on.waited.is_empty() && on.waited.iter().all(|p| class(p) == 1), "{fast} {smt} {slow}");
        assert!(!on.background.is_empty() && on.background.iter().all(|p| class(p) == 0), "{fast} {smt} {slow}");
        let mut order = on.order;
        order.sort_unstable();
        assert!(order.into_iter().eq(0..cpus.len() as u8), "each processor once: {fast} {smt} {slow}");
    }
}

#[test]
fn like_cores_keep_their_order_and_one_list() {
    // Fewer threads than the title pins is no reason to reorder like cores.
    assert_eq!(placement(&smt(4)).order, [0, 2, 4, 6, 1, 3, 5, 7]);
    let mut two_caches = smt(8);
    two_caches.iter_mut().for_each(|c| c.cache = c.logical / 8);
    assert_eq!(placement(&two_caches).order, placement(&smt(8)).order);
    for cpus in [smt(4), smt(6), smt(8), smt(12), smt(16), two_caches, Vec::new()] {
        let on = placement(&cpus);
        assert_eq!(on.waited, on.background);
        assert_eq!(on.waited, spare_of(&on.order));
    }
}

#[cfg(windows)]
#[test]
fn the_live_placement_is_whole() {
    let Some(on) = host_placement() else { return };
    assert!(!on.waited.is_empty() && !on.background.is_empty());
    assert!(on.waited.iter().chain(&on.background).all(|p| on.order.contains(p)));
}

#[test]
fn only_like_cores_in_number_are_uniform() {
    let mut two_caches = smt(8);
    two_caches[15].cache = 1;
    let mut mixed = smt(8);
    mixed[0].class = 1;
    assert!(uniform(&smt(8)) && uniform(&smt(12)));
    assert!(!uniform(&two_caches) && !uniform(&mixed) && !uniform(&smt(6)) && !uniform(&[]));
}
