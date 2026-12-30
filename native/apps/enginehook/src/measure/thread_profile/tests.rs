use super::*;

fn sample(tid: u32, user: u64, kernel: u64, cycles: u64, switches: u64) -> Sample {
    Sample { tid, name: String::new(), start: 0x1000, user, kernel, cycles, switches, priority: 15, mask: 3, ideal: Some(13) }
}

#[test]
fn attribution_prefers_the_title_then_the_module() {
    let places = Places { title: Some((0x1_0000, 0x1000)), module: Some((0x5000_0000, "d3d12.dll")) };
    assert_eq!(attribute(0x1_0abc, &places), "title+0xabc");
    assert_eq!(attribute(0x5000_0010, &places), "d3d12.dll+0x10");
    assert_eq!(attribute(0x1_1000, &Places { title: places.title, module: None }), "0x11000");
}

#[test]
fn rates_are_per_second_deltas_and_new_threads_start_from_zero() {
    let mut before = HashMap::new();
    before.insert(1, sample(1, 0, 0, 0, 0));
    // 1.5 s apart: 7.8 s user + 0.3 s kernel in 100 ns units.
    let now = [sample(1, 78_000_000, 3_000_000, 3_000_000_000, 600), sample(2, 10_000_000, 0, 0, 0)];
    let rows = rates(&before, &now, 1.5);
    assert_eq!((rows[0].cpu_ms, rows[0].user_ms, rows[0].kernel_ms), (5400, 5200, 200));
    assert_eq!((rows[0].cycles, rows[0].switches), (2_000_000_000, 400));
    assert_eq!(rows[1].cpu_ms, 666);
}

#[test]
fn a_counter_that_went_backwards_counts_as_zero() {
    let mut before = HashMap::new();
    before.insert(1, sample(1, 500, 500, 500, 500));
    let rows = rates(&before, &[sample(1, 100, 100, 100, 100)], 1.0);
    assert_eq!(rows[0].cpu_ms, 0);
    assert_eq!(rows[0].cycles, 0);
}

#[test]
fn short_counts_and_byte_texts() {
    assert_eq!(short_count(3_100_000_000), "3.1G");
    assert_eq!(short_count(812_000_000), "812M");
    assert_eq!(short_count(12_500), "12K");
    assert_eq!(short_count(7), "7");
    assert_eq!(bytes_text(31 << 30), "31.0G");
    assert_eq!(bytes_text(440 << 20), "440.0M");
}

#[test]
fn the_thread_line_ranks_by_cpu_and_sums_cores() {
    let rows = vec![
        Row { tid: 1, name: "render".into(), cpu_ms: 200, user_ms: 150, kernel_ms: 50, cycles: 3_100_000_000, switches: 42, priority: 15, mask: 3, ..Default::default() },
        Row { tid: 2, name: String::new(), cpu_ms: 812, user_ms: 780, kernel_ms: 32, cycles: 5, switches: 420, priority: 8, mask: 0xff, ..Default::default() },
        Row { tid: 3, cpu_ms: 1, ..Default::default() },
    ];
    let line = thread_line(12.0, &rows, &|r| format!("title+{:#x}", r.tid), 2);
    assert_eq!(
        line,
        "threads t=12.0 top=[[tid=2 name=\"title+0x2\" cpu=812ms/s user=780 kern=32 cyc=5 cs=420 prio=8 mask=0xff] \
         [tid=1 name=\"render\" cpu=200ms/s user=150 kern=50 cyc=3.1G cs=42 prio=15 mask=0x3]] sum=1.0cores"
    );
}

#[test]
fn the_tsv_has_one_clean_line_per_thread() {
    let rows = vec![Row { tid: 9, name: "a\tb\"c".into(), cpu_ms: 5, ..Default::default() }];
    let tsv = thread_tsv(3.0, &rows, &|_| "title+0x10".into(), &|_| "render");
    assert_eq!(tsv, "3.0\t9\ta b c\ttitle+0x10\t5\t0\t0\t0\t0\t0\t0x0\t-\trender\n");
    assert_eq!(tsv.lines().next().unwrap().split('\t').count(), THREADS_HEADER.trim_end().split('\t').count());
}

#[test]
fn the_memory_line_names_each_counter() {
    let mem = ProcMem { private: 31 << 30, working_set: 18 << 30, private_working_set: 1 << 30, peak_working_set: 19 << 30, commit_peak: 40 << 30 };
    assert_eq!(mem_line(&mem), "proc private=31.0G ws=18.0G pws=1.0G ws_peak=19.0G commit_peak=40.0G");
}

#[test]
fn regions_group_by_bucket_protection_state_and_rank_the_largest() {
    let mb = 1usize << 20;
    let region = |base, alloc_base, size, protect, state| Region { base, alloc_base, size, protect, state };
    let regions = [
        region(0x1000, 0x1000, 440 * mb, 0x04, STATE_COMMIT),
        region(0x2000_0000, 0x2000_0000, 4 * mb, 0x04, STATE_COMMIT),
        region(0x3000_0000, 0x3000_0000, 5 * mb, 0x04, STATE_COMMIT),
        region(0x4000_0000, 0x4000_0000, 4096, 0x104, STATE_COMMIT),
        region(0x5000_0000, 0x4000_0000, 64 * mb, 0, STATE_RESERVE),
        region(0x6000_0000, 0x6000_0000, 2 * mb, 0x404, STATE_COMMIT),
    ];
    // Two pages in the 440 MiB region, one in the 5 MiB one, one outside all.
    let pages = [0x1000, 0x2000, 0x3000_0000, 0x7fff_0000];
    let owners = [(0x1000, "cpu-heap-arena")];
    let tsv = regions_tsv(&regions, 2, &pages, &owners);
    let lines: Vec<&str> = tsv.lines().collect();
    assert_eq!(lines[0], "kind\tbucket\tprotect\tstate\tcount\tbytes\tresident\talloc_base\towner");
    assert_eq!(lines[1], format!("group\t>=256M\tRW\tcommit\t1\t{}\t8192\t\t", 440 * mb));
    assert_eq!(lines[2], format!("group\t64M-256M\t-\treserve\t1\t{}\t0\t\t", 64 * mb));
    assert!(lines.contains(&format!("group\t1M-16M\tRW\tcommit\t2\t{}\t4096\t\t", 9 * mb).as_str()));
    assert!(lines.contains(&format!("group\t1M-16M\tRW+WC\tcommit\t1\t{}\t0\t\t", 2 * mb).as_str()));
    assert!(lines.contains(&"group\t<64K\tRW+GUARD\tcommit\t1\t4096\t0\t\t"));
    let top: Vec<&&str> = lines.iter().filter(|l| l.starts_with("top\t")).collect();
    assert_eq!(top.len(), 2);
    assert_eq!(*top[0], format!("top\t>=256M\tRW\tcommit\t1\t{}\t8192\t0x1000\tcpu-heap-arena", 440 * mb));
    assert_eq!(*top[1], format!("top\t64M-256M\t-\treserve\t1\t{}\t0\t0x40000000\t", 64 * mb));
}

#[test]
fn resident_bytes_count_only_pages_inside_the_range() {
    let pages = [0x1000, 0x2000, 0x3000, 0x9000];
    assert_eq!(resident_in(&pages, 0x2000, 0x2000), 0x2000);
    assert_eq!(resident_in(&pages, 0x0, 0x1000), 0);
    assert_eq!(resident_in(&pages, 0x9000, 0x1000), 0x1000);
    assert_eq!(resident_in(&[], 0x0, usize::MAX), 0);
}

#[cfg(windows)]
#[test]
fn the_live_queries_see_this_thread_and_this_process() {
    let me = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    assert!(sys::thread_ids().contains(&me));
    let s = sys::sample(me).expect("own thread is queryable");
    assert!(s.cycles > 0 && s.start != 0);
    let mut buffer = Vec::new();
    assert!(sys::context_switches(&mut buffer).contains_key(&me));
    let mem = sys::process_memory().expect("process memory");
    assert!(mem.private > 0 && mem.working_set > 0);
    assert!(!sys::private_regions().is_empty());
    let touched = [1u8; 64];
    let page = (touched.as_ptr() as usize) & !(RESIDENT_PAGE - 1);
    let pages = sys::resident_pages();
    assert!(pages.is_sorted() && pages.binary_search(&page).is_ok(), "the stack page is resident");
    let (base, name) = sys::module_of(sys::module_of as *const () as usize).expect("own image is a module");
    assert!(base != 0 && !name.is_empty());
}
