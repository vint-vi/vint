use super::*;

#[test]
fn an_owner_is_a_module_and_what_the_thread_does() {
    let module = |at: usize| format!("m{at}");
    assert_eq!(name_of(3 * DOINGS + doing::Doing::PipelineMesh as usize, &module), "m3: pipelines, mesh");
    assert_eq!(name_of(5 * DOINGS + OWN_THREADS, &module), "m5: its own threads");
    assert_eq!(name_of(2 * DOINGS, &module), "m2: other calls");
    assert!(doing::NAMES.len() <= OWN_THREADS && MODULES * DOINGS <= 1 << 16);
}

#[test]
fn a_place_and_the_call_above_it_share_a_word() {
    let own = own_module();
    let base = KNOWN[own].base.load(Ordering::Acquire);
    let here = a_place_and_the_call_above_it_share_a_word as *const () as usize;
    let (place, ours) = places(own, trail::trail(own, here));
    assert_eq!(place, here);
    // The test harness runs this very image: a frame of it is found.
    assert!(ours.is_none_or(|ours| ours > base));
    assert_eq!(places(own, 5), (base + 5, None));
}

#[test]
fn code_is_told_by_its_image() {
    let own = own_module();
    assert!(own > THROUGH.len());
    assert_eq!(module_of(code_is_told_by_its_image as *const () as usize), own);
    let heap = Box::new(1u64);
    assert_eq!(module_of(&raw const *heap as usize), NO_IMAGE);
}

/// The hooks on this very process: run alone, by name, since every other test
/// of it allocates through them from then on.
#[cfg(feature = "telemetry-memory")]
#[test]
#[ignore = "leads the process's heap calls here: run by name"]
fn blocks_and_pages_are_booked_until_they_are_given_back() {
    use windows_sys::Win32::System::Memory::{
        GetProcessHeap, HeapAlloc, HeapFree, HeapReAlloc, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };
    install();
    assert_eq!(left_out(), Vec::<&str>::new());
    let all = || heap().iter().map(|r| r.bytes).sum::<u64>();
    // SAFETY: blocks and pages of this test's own, each given back once.
    unsafe {
        let system = GetProcessHeap();
        const BIG: usize = 48 << 20;
        let before = all();
        let what = doing::enter(doing::Doing::PipelineMesh);
        let block = HeapAlloc(system, 0, BIG);
        drop(what);
        assert!(!block.is_null());
        let row = heap().into_iter().find(|r| r.bytes >= BIG as u64 && r.name.ends_with("pipelines, mesh"));
        assert!(row.is_some(), "{:?}", heap());
        // The pages the heap took for it are the heap's, and it says whose fill.
        let inner = allocation(block as usize).unwrap();
        let names = Names::of([(inner, block as usize + BIG)].into_iter());
        assert_eq!((pages(inner), names.name(inner)), (None, Some(HEAP_PAGES.to_string())));
        assert!(names.blocks_in(inner).is_some_and(|(most, bytes)| most.ends_with("pipelines, mesh") && bytes >= BIG as u64));
        // A table that grew since is another range: these are the ones it saw.
        let tables = &names.tables;
        assert!(!tables.is_empty() && tables.iter().all(|&t| names.name(t).as_deref() == Some(TABLES) && pages(t).is_none()));
        let block = HeapReAlloc(system, 0, block, 2 * BIG);
        assert!(all() >= before + 2 * BIG as u64);
        assert!(heap().iter().any(|r| r.bytes >= 2 * BIG as u64 && r.name.ends_with("pipelines, mesh")), "it stays its owner's");
        HeapFree(system, 0, block);
        assert!(all() < before + BIG as u64);

        let base = VirtualAlloc(std::ptr::null(), 1 << 20, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
        let (name, place, ours) = pages(base as usize).expect("the pages are booked");
        assert_eq!(ours, Some(place), "the asker is the nearest call of ours");
        assert!(name.contains("enginehook") && module_of(place) == own_module(), "{name} {place:#x}");
        VirtualFree(base, 0, MEM_RELEASE);
        assert_eq!(pages(base as usize), None);
    }
    // Many threads, no hang, and the sums come back.
    let before = all();
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                let mut held: Vec<Vec<u8>> = Vec::new();
                for n in 0..100_000usize {
                    held.push(Vec::with_capacity(n % 700 + 1));
                    if held.len() > 50 {
                        held.swap_remove(n % 50);
                    }
                }
            });
        }
    });
    assert!(all() < before + (4 << 20));
    let gaps = gaps();
    assert_eq!(gaps.missed, 0, "{gaps:?}");
    println!("{gaps:?}\n{:#?}", heap());
}
