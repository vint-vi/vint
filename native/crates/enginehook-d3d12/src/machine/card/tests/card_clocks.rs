//! The clocks' texts, the ring with units and the Linux files; no device.

use super::*;

const FULL: Figures = [Some(2480), Some(1010), Some(2487), Some(981), None, Some(61)];

#[test]
fn a_reading_has_its_units_and_names_what_is_missing() {
    assert_eq!(words(&FULL), "core 2480 MHz, core voltage 1010 mV, memory 2487 MHz, power 98.1 %, temperature 61 C");
    let mut watts = FULL;
    (watts[1], watts[3], watts[4]) = (None, None, Some(3275));
    assert_eq!(words(&watts), "core 2480 MHz, memory 2487 MHz, power 327.5 W, temperature 61 C; not told: core voltage");
    assert_eq!(report_text(Some(FULL), 420), format!("card clocks (read 420 ms ago): {}", words(&FULL)));
    assert_eq!(report_text(None, 420), "card clocks: not read");
    assert_eq!(
        minute_text(report_text(None, 0), 3_960),
        "card clocks: not read; the slowest reading since the last line took 3.9 ms"
    );
}

#[test]
fn a_zero_of_the_driver_is_no_figure() {
    let node = D3DKMT_NODE_PERFDATA { Frequency: 82_000_000, Voltage: 721, ..Default::default() };
    let card = D3DKMT_ADAPTER_PERFDATA { MemoryFrequency: 110_000_000, Temperature: 437, ..Default::default() };
    let figures = kernel_figures(&node, &card, None);
    assert_eq!(figures, [Some(82), Some(721), Some(110), None, None, Some(43)]);
    assert_eq!(words(&figures), "core 82 MHz, core voltage 721 mV, memory 110 MHz, temperature 43 C; not told: power");
    assert_eq!(kernel_figures(&Default::default(), &Default::default(), None), [None; COUNT]);
    // Watts are told instead of the share.
    let card = D3DKMT_ADAPTER_PERFDATA { Power: 981, ..card };
    assert_eq!(kernel_figures(&node, &card, None)[3..5], [Some(981), None]);
    assert_eq!(kernel_figures(&node, &card, Some(327))[3..5], [None, Some(3270)]);
}

#[test]
fn the_load_is_told_while_it_is_fresh() {
    assert_eq!(busy_told(0, 0), None, "none read yet");
    let cell = busy_packed(97, 5_000);
    assert_eq!(busy_told(cell, 5_000), Some(97.0));
    assert_eq!(busy_told(cell, 5_000 + BUSY_FRESH_MS), Some(97.0));
    assert_eq!(busy_told(cell, 5_001 + BUSY_FRESH_MS), None, "the driver no longer answers");
    assert_eq!(busy_told(busy_packed(0, 0), 1), Some(0.0), "an idle card");
    assert_eq!(busy_told(busy_packed(100, 7), 7), Some(100.0));
}

#[test]
fn the_seconds_have_units_and_a_silent_card_pushes_nothing_out() {
    let ring = Ring::new();
    assert!(!keep(&ring, &[None; COUNT]));
    assert_eq!(seconds_text(&[], 5), "card clocks: not read");
    let mut second = FULL;
    assert!(keep(&ring, &second));
    (second[0], second[1], second[3]) = (Some(600), None, Some(120));
    assert!(keep(&ring, &second));
    for _ in 0..50 {
        assert!(!keep(&ring, &[None; COUNT]));
    }
    let kept: Vec<Figures> = ring.kept().into_iter().map(unpacked).collect();
    assert_eq!(
        seconds_text(&kept, 800),
        "the card's last 2 answers, one a second, oldest first, the newest 800 ms before: core MHz 2480 600; \
         core voltage mV 1010 -; memory MHz 2487 2487; power % 98.1 12.0; temperature C 61 61"
    );
    second = [None; COUNT];
    second[0] = Some(2500);
    assert!(seconds_text(&[second], 0).ends_with(": core MHz 2500; not told: core voltage, memory, power, temperature"));
}

#[test]
fn the_linux_files_are_those_of_the_card_in_use() {
    let cards = std::env::temp_dir().join(format!("eh-card-clocks-{}", std::process::id()));
    let card = |n: usize, device: &str, sensors: &str, files: &[(&str, &str)]| {
        let dir = cards.join(format!("card{n}")).join("device");
        let folder = dir.join("hwmon").join(sensors);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(dir.join("vendor"), "0x1002\n").unwrap();
        std::fs::write(dir.join("device"), device).unwrap();
        for (name, value) in files {
            std::fs::write(folder.join(name), value).unwrap();
        }
    };
    // The processor's own graphics come first.
    card(0, "0x164e\n", "hwmon1", &[("freq1_input", "600000000\n")]);
    let files = [
        ("freq1_input", "2480000000\n"),
        ("freq2_input", "1249000000\n"),
        ("in0_input", "1010\n"),
        ("power1_average", "327500000\n"),
        ("temp1_input", "61000\n"),
    ];
    card(1, "0x744c\n", "hwmon7", &files);
    card(2, "0x73bf\n", "hwmon2", &[("power1_input", "35000000\n"), ("in0_input", "?"), ("temp1_input", "-3000\n")]);
    let read = |device| linux_sensors(&cards, (0x1002, device)).map(|folder| Source::Linux(folder).read());
    assert_eq!(read(0x744c), Some([Some(2480), Some(1010), Some(1249), None, Some(3275), Some(61)]));
    assert_eq!(read(0x73bf), Some([None, None, None, None, Some(350), None]));
    assert_eq!(read(0x1234), None);
    std::fs::remove_dir_all(&cards).unwrap();
}

/// What the driver tells of this PC's cards, and how long one reading takes.
/// No device is made and no work is given to a card.
#[test]
fn the_driver_answers_for_an_adapter() {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory6};
    // SAFETY: plain creation and queries.
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.expect("DXGI");
    for at in 0.. {
        // SAFETY: as above.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(at) }) else { break }; // card-check: allow(reads the clocks, makes no device)
        // SAFETY: as above.
        let desc = unsafe { adapter.GetDesc1() }.expect("a description");
        let Some(source) = Source::open(desc.AdapterLuid, (desc.VendorId, desc.DeviceId)) else { continue };
        let ring = Ring::new();
        let mut took = Vec::new();
        for _ in 0..3 {
            let start = std::time::Instant::now();
            let figures = source.read();
            took.push(start.elapsed());
            keep(&ring, &figures);
            std::thread::sleep(Duration::from_millis(200));
        }
        let kept: Vec<Figures> = ring.kept().into_iter().map(unpacked).collect();
        eprintln!("vendor={:04x} device={:04x} {took:?}", desc.VendorId, desc.DeviceId);
        if let Some(last) = kept.last() {
            eprintln!("card clocks at the start: {}; graphics engine busy: {:?} %", words(last), busy());
        }
        let start = std::time::Instant::now();
        let tuning = source.tuning();
        eprintln!("{} ({:?})", card_tuning::start_text(tuning), start.elapsed());
        eprintln!("{}\n{}", report_text(kept.last().copied(), 200), seconds_text(&kept, 200));
    }
    assert!(Source::open(LUID { LowPart: 1, HighPart: -1 }, (0, 0)).is_none(), "no such adapter");
}
