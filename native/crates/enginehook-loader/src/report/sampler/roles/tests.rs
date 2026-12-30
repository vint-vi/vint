use super::*;

#[test]
fn a_sample_belongs_to_its_innermost_frame_outside_the_system() {
    use Class::*;
    assert_eq!(class_of(Leaf::Code, [System, Driver, D3d12, Ours, Title]), Driver);
    assert_eq!(class_of(Leaf::Code, [Title, Ours]), Title);
    assert_eq!(class_of(Leaf::Code, [System, System]), System);
    assert_eq!(class_of(Leaf::Syscall, [System, Ours]), Kernel);
    assert_eq!(class_of(Leaf::Wait, [System, Title]), Wait);
}

#[test]
fn the_instruction_before_the_sample_names_waits_and_system_calls() {
    assert_eq!(leaf_of([0x0f, 0x01, 0xfb], false), Leaf::Wait);
    assert_eq!(leaf_of([0x03, 0x0f, 0x05], false), Leaf::Syscall);
    assert_eq!(leaf_of([0x03, 0x0f, 0x05], true), Leaf::Wait);
    assert_eq!(leaf_of([0x90, 0x90, 0x90], false), Leaf::Code);
}

#[test]
fn modules_are_split_into_runtime_driver_and_system() {
    assert_eq!(of_module("D3D12Core.dll"), Class::D3d12);
    assert_eq!(of_module("dxgi.dll"), Class::D3d12);
    assert_eq!(of_module("amdxc64.dll"), Class::Driver);
    assert_eq!(of_module("ntdll.dll"), Class::System);
}

/// A busy and a waiting thread end up in their own role, class and table.
#[test]
fn a_window_splits_a_busy_and_a_waiting_thread() {
    use std::sync::atomic::AtomicU32;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    static BUSY: AtomicU32 = AtomicU32::new(0);
    static IDLE: AtomicU32 = AtomicU32::new(0);
    static END: AtomicBool = AtomicBool::new(false);
    fn role(tid: u32) -> Option<&'static str> {
        match tid {
            t if t == BUSY.load(Ordering::SeqCst) => Some("busy"),
            t if t == IDLE.load(Ordering::SeqCst) => Some("idle"),
            _ => None,
        }
    }
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    // SAFETY: no arguments.
    let me = || unsafe { GetCurrentThreadId() };
    let busy = std::thread::spawn(move || {
        BUSY.store(me(), Ordering::SeqCst);
        while !END.load(Ordering::Relaxed) {
            std::hint::black_box(0);
        }
    });
    let idle = std::thread::spawn(move || {
        IDLE.store(me(), Ordering::SeqCst);
        let _ = rx.recv();
    });
    while BUSY.load(Ordering::SeqCst) == 0 || IDLE.load(Ordering::SeqCst) == 0 {
        std::thread::yield_now();
    }
    std::thread::sleep(Duration::from_millis(20));
    let dir = tempfile::tempdir().unwrap();
    for (file, header) in headers() {
        std::fs::write(dir.path().join(file), header).unwrap();
    }
    let mut sampler = RoleSampler::new(200, dir.path().to_path_buf(), role, Vec::new(), Vec::new());
    let began = Instant::now();
    sampler.list();
    for _ in 0..60 {
        sampler.round();
        std::thread::sleep(Duration::from_millis(1));
    }
    let suspended = sampler.suspensions;
    sampler.write(began.elapsed().as_secs_f64()).unwrap();
    END.store(true, Ordering::SeqCst);
    drop(tx);
    busy.join().unwrap();
    idle.join().unwrap();

    let text = std::fs::read_to_string(dir.path().join("profile-roles.tsv")).unwrap();
    eprintln!("{text}");
    let mut lines = text.lines().map(|l| l.split('\t').collect::<Vec<_>>());
    let head = lines.next().unwrap();
    let rows: Vec<HashMap<&str, &str>> = lines
        .map(|cells| {
            assert_eq!(cells.len(), head.len());
            head.iter().copied().zip(cells).collect()
        })
        .collect();
    let of = |role: &str, column: &str| -> f64 { rows.iter().find(|r| r["role"] == role).unwrap()[column].parse().unwrap() };
    assert!(of("busy", "ours") >= of("busy", "samples") * 0.9);
    assert!(of("idle", "wait") >= of("idle", "samples") * 0.9);
    assert!(of("busy", "cpu_ms") > of("idle", "cpu_ms") * 5.0);
    assert!(suspended < 90, "the waiting thread is not suspended every round: {suspended}");
    let stacks = std::fs::read_to_string(dir.path().join("profile-stacks.tsv")).unwrap();
    assert!(stacks.lines().any(|l| l.starts_with("0\tidle\twait\t")), "{stacks}");
    assert!(stacks.lines().any(|l| l.starts_with("0\tbusy\town\t")), "{stacks}");
}

/// A thread busy in one function of this program: its samples land inside
/// that function, by address of the image and with its source line.
#[test]
fn a_function_of_this_program_is_split_by_address() {
    use std::sync::atomic::AtomicU32;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    static BUSY: AtomicU32 = AtomicU32::new(0);
    static END: AtomicBool = AtomicBool::new(false);
    #[inline(never)]
    fn spins_for_the_close_look() {
        while !END.load(Ordering::Relaxed) {
            std::hint::black_box(0);
        }
    }
    let Some(symbols) = Symbols::load() else {
        eprintln!("dbghelp did not load; skipped");
        return;
    };
    let busy = std::thread::spawn(|| {
        // SAFETY: no arguments.
        BUSY.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
        spins_for_the_close_look();
    });
    while BUSY.load(Ordering::SeqCst) == 0 {
        std::thread::yield_now();
    }
    let dir = tempfile::tempdir().unwrap();
    for (file, header) in headers() {
        std::fs::write(dir.path().join(file), header).unwrap();
    }
    std::fs::write(dir.path().join(OURS_ADDRESSES), OURS_HEADER).unwrap();
    let role = |tid| (tid == BUSY.load(Ordering::SeqCst)).then_some("busy");
    let asked = ours::names("spins_for_the_close_look");
    let mut sampler = RoleSampler::new(200, dir.path().to_path_buf(), role, Vec::new(), asked);
    sampler.names.symbols = Some(Some(symbols));
    sampler.list();
    for _ in 0..60 {
        sampler.round();
        std::thread::sleep(Duration::from_millis(1));
    }
    sampler.write(0.1).unwrap();
    END.store(true, Ordering::SeqCst);
    busy.join().unwrap();
    let text = std::fs::read_to_string(dir.path().join(OURS_ADDRESSES)).unwrap();
    let rows: Vec<Vec<&str>> = text.lines().skip(1).map(|line| line.split('\t').collect()).collect();
    assert!(!rows.is_empty(), "{text}");
    for row in &rows {
        assert_eq!(row.len(), OURS_HEADER.split('\t').count(), "{text}");
        assert!(row[6].contains("spins_for_the_close_look") && row[5].contains("tests.rs:"), "{text}");
    }
}
