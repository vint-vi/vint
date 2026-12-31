use std::ffi::c_void;
use std::time::Duration;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::camera::{Frame, packed, write};
use super::flight::{Flight, Phase, World};
use super::install::decode;
use super::route::{View, view};
use super::*;

const ROWS: &str = include_str!("../../sites/benchmark.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn never(_: Flown) -> ! {
    panic!("no flight here")
}

/// The rows' bytes in an address space of the image's size; only the pages
/// they lie in are there.
struct FakeImage {
    base: usize,
}

impl FakeImage {
    const LEN: usize = 0x0600_0000;

    fn new(table: &SiteTable) -> FakeImage {
        // SAFETY: a fresh allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), Self::LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len()) };
        }
        FakeImage { base }
    }

    fn at(&self, rva: usize, len: usize) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) }
    }

    fn changed<'t>(&self, table: &'t SiteTable) -> Vec<&'t str> {
        let same = |r: &&enginehook_seam::sitetable::SiteEntry| self.at(r.rva.unwrap() as usize, r.bytes.len()) != &r.bytes[..];
        table.sites.iter().filter(same).map(|r| r.name.as_str()).collect()
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn the_rows_decode_and_name_what_they_are() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    for row in &table.sites {
        decode(row).unwrap_or_else(|_| panic!("{} does not decode", row.name));
    }
    let audit = audit(&[], &table.image);
    assert!(audit.whole.is_ok() && audit.rows.len() == 24 && !audit.accepted());
}

#[test]
fn a_row_with_another_address_or_form_is_refused() {
    let table = table();
    let row = |name: &str| table.sites.iter().find(|r| r.name == name).unwrap().clone();
    let mut player = row("player");
    player.fields.insert("global_rva".to_owned(), Field::Int(0x1000));
    let mut wait = row("first_wait");
    wait.fields.insert("form".to_owned(), Field::Str("jump".to_owned()));
    for row in [&player, &wait] {
        assert_eq!(decode(row).unwrap_err().name(), "benchmark-site-row");
    }
}

#[test]
fn installed_it_writes_its_eight_places_and_nothing_else() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.base, &other, never).unwrap_err().name(), "benchmark-image-mismatch");
    let player = image.base + 0x3CE9C;
    // SAFETY: inside the allocation: one byte changed and put back.
    unsafe { (player as *mut u8).write(0x90) };
    assert_eq!(install_table(&table, image.base, &table.image, never).unwrap_err().name(), "benchmark-site-bytes");
    // SAFETY: as above.
    unsafe { (player as *mut u8).write(0x48) };
    assert!(image.changed(&table).is_empty(), "a refusal writes nothing");

    install_table(&table, image.base, &table.image, never).expect("installed");
    let written = ["first_wait", "second_wait", "front_end", "start_script", "fade_out", "hud", "script_update", "camera_commit"];
    assert_eq!(image.changed(&table), written);
    assert_eq!(image.at(0x21B_7097, 4), [0x84, 0xC0, 0xEB, 0x18]);
}

#[test]
fn only_the_prologue_is_not_started() {
    use enginehook_settings::knobs::joaat;
    assert!(title::of_the_prologue(joaat("introprologue")) && title::of_the_prologue(0x71BD_9CF7));
    assert_eq!(joaat("introcredits"), 0xF024_C932, "the hash the title starts it by");
    assert!(!title::of_the_prologue(joaat("story000")));
}

#[test]
fn a_place_is_a_sector_and_a_rest() {
    let [x, y, z, sectors] = packed([-432.0, 737.0, 5.5]);
    assert_eq!((x, y, z), (-16.0, 1.0, 5.5));
    let sectors = sectors.to_bits();
    assert_eq!((sectors as u16 as i16, (sectors >> 16) as u16 as i16), (-13, 23));
}

#[test]
fn the_frame_gets_a_level_view_and_the_cut() {
    use std::mem::offset_of;
    assert_eq!((offset_of!(Frame, position), offset_of!(Frame, field_of_view)), (0x30, 0x50));
    assert_eq!((offset_of!(Frame, depth_of_field), offset_of!(Frame, flags)), (0x60, 0xA4));
    // SAFETY: plain numbers.
    let mut frame: Frame = unsafe { std::mem::zeroed() };
    frame.flags = 0x0120;
    let shown = View { position: [1.0, 2.0, 3.0], forward: [0.6, 0.64, -0.48], cut: true };
    write(&mut frame, &shown);
    assert_eq!(frame.flags, 0x010D);
    let dot = |a: [f32; 4], b: [f32; 4]| (0..3).map(|i| a[i] * b[i]).sum::<f32>();
    for (a, b) in [(frame.right, frame.forward), (frame.right, frame.up), (frame.forward, frame.up)] {
        assert!(dot(a, b).abs() < 1e-5);
    }
    assert!(frame.right[2] == 0.0 && frame.up[2] > 0.0 && (dot(frame.up, frame.up) - 1.0).abs() < 1e-5);
    // Right x forward = up.
    let [r, f] = [frame.right, frame.forward];
    assert!((r[0] * f[1] - r[1] * f[0] - frame.up[2]).abs() < 1e-5);
    write(&mut frame, &View { cut: false, ..shown });
    assert_eq!(frame.flags & 0x000C, 0x000C, "the title's own cut stays");
}

#[test]
fn the_route_is_the_same_at_the_same_time_and_has_no_jump() {
    let at = |ms: u64| view(Duration::from_millis(ms), MEASURED);
    let apart = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt();
    assert!(apart(at(0).position, [-432.0, 737.0, 5.5]) < 0.1);
    assert!(apart(at(60_000).position, [-720.0, -1025.0, 5.8]) < 0.5);
    let mut way = 0.0;
    for ms in (0..60_000).step_by(10) {
        let (now, next) = (at(ms), at(ms + 10));
        let step = apart(now.position, next.position);
        assert!(step < 0.35, "{step} m in 10 ms at {ms} ms");
        assert!(apart(now.forward, next.forward) < 0.02, "the view turns at {ms} ms");
        assert!((5.0..13.5).contains(&now.position[2]), "height {} at {ms} ms", now.position[2]);
        way += step;
    }
    assert!((1800.0..1900.0).contains(&way), "{way} m");
    assert_eq!(at(31_234), at(31_234));
    assert_eq!(at(70_000), at(60_000), "it ends where the route ends");
}

#[derive(Default)]
struct Made {
    playable: bool,
    paused: bool,
    opening: u32,
    scenes: u32,
    lost: bool,
    followed: Option<View>,
}

impl World for Made {
    fn playable(&self) -> bool {
        self.playable
    }
    fn paused(&self) -> bool {
        self.paused
    }
    fn waits_for_files(&self) -> bool {
        false
    }
    fn end_opening(&mut self) -> bool {
        let was = self.opening != 0;
        self.opening = self.opening.saturating_sub(1);
        was
    }
    fn set_scene(&mut self) -> Result<(), Refusal> {
        self.scenes += 1;
        Ok(())
    }
    fn follow(&mut self, view: &View) -> Result<(), Refusal> {
        self.followed = Some(*view);
        if self.lost { Err(Refusal::new("benchmark-player-lost")) } else { Ok(()) }
    }
}

/// A flight over updates 10 ms apart.
struct Sky {
    flight: Flight,
    world: Made,
    ms: u64,
}

impl Sky {
    fn new(world: Made) -> Sky {
        Sky { flight: Flight::new(), world, ms: 0 }
    }

    fn tick(&mut self, presented: usize) -> Result<flight::Tick, Refusal> {
        self.ms += 10;
        self.flight.tick(Duration::from_millis(self.ms), presented, &mut self.world)
    }

    fn until(&mut self, phase: Phase) {
        while self.flight.phase() != phase {
            assert!(self.ms < 1_000_000, "never {phase:?}");
            self.tick(1).unwrap();
        }
    }
}

#[test]
fn a_run_warms_up_goes_back_and_measures_sixty_seconds() {
    let mut sky = Sky::new(Made { opening: 3, ..Made::default() });
    assert_eq!(sky.flight.progress(Duration::from_secs(100)), ("Loading the city", 0, 0));
    for _ in 0..100 {
        assert_eq!(sky.tick(1).unwrap(), flight::Tick::default(), "nothing before the world");
    }
    sky.world.playable = true;
    sky.until(Phase::Settle);
    assert_eq!((sky.world.scenes, sky.world.opening), (1, 0));
    assert!(sky.world.followed.unwrap().cut);
    sky.until(Phase::WarmUp);
    assert_eq!(sky.flight.progress(Duration::from_millis(sky.ms + 3500)), ("Warm-up flight", 3, 60));
    let start = sky.world.followed.unwrap().position;
    sky.until(Phase::Back);
    assert!(sky.world.followed.unwrap().cut && sky.world.followed.unwrap().position == start);
    assert!(!sky.tick(1).unwrap().view.unwrap().cut, "one cut");
    sky.until(Phase::Measured);
    assert_eq!(sky.flight.progress(Duration::from_millis(sky.ms)), ("Measured flight", 0, 60));
    let from = sky.ms;
    let mut measured = 0;
    loop {
        let tick = sky.tick(1).unwrap();
        assert!(tick.measured && tick.spoiled.is_none());
        measured += 1;
        if tick.over {
            break;
        }
    }
    assert_eq!((measured, sky.ms - from), (6000, 60_000));
}

#[test]
fn a_trial_stands_at_its_place_after_the_warm_up_until_its_plan_is_over() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static BEGUN: AtomicU32 = AtomicU32::new(0);
    static OVER: AtomicU32 = AtomicU32::new(0);
    let held = flight::Held {
        at: Some(Duration::from_secs(20)),
        begin: || _ = BEGUN.fetch_add(1, Ordering::Relaxed),
        over: || OVER.load(Ordering::Relaxed) != 0,
    };
    let mut sky = Sky { flight: Flight::held(held), world: Made { playable: true, ..Made::default() }, ms: 0 };
    sky.until(Phase::Back);
    assert_eq!(BEGUN.load(Ordering::Relaxed), 0, "the plan waits for the camera to stand");
    sky.until(Phase::Held);
    assert_eq!(BEGUN.load(Ordering::Relaxed), 1);
    let place = route::view(Duration::from_secs(20), MEASURED);
    for _ in 0..500 {
        let tick = sky.tick(1).unwrap();
        assert!(!tick.over && !tick.measured, "its frames are no benchmark result");
        assert_eq!(tick.view, Some(place), "the same view in every update");
    }
    OVER.store(1, Ordering::Relaxed);
    assert!(sky.tick(1).unwrap().over);
    assert_eq!(BEGUN.load(Ordering::Relaxed), 1);
}

#[test]
fn a_trial_that_flies_goes_over_the_route_again_with_a_cut() {
    let held = flight::Held { at: None, begin: || {}, over: || false };
    let mut sky = Sky { flight: Flight::held(held), world: Made { playable: true, ..Made::default() }, ms: 0 };
    sky.until(Phase::Held);
    let start = sky.ms;
    let (mut cuts, mut moved) = (0, false);
    let first = sky.tick(1).unwrap().view.unwrap().position;
    while sky.ms < start + 2 * MEASURED.as_millis() as u64 + 1000 {
        let view = sky.tick(1).unwrap().view.unwrap();
        cuts += u32::from(view.cut);
        moved |= view.position != first;
    }
    assert!(moved, "the camera flies");
    assert_eq!(cuts, 2, "one cut at each new flight over the route");
}

#[test]
fn a_pause_in_the_measured_part_is_no_result() {
    let mut sky = Sky::new(Made { playable: true, ..Made::default() });
    sky.until(Phase::Measured);
    assert!(sky.tick(400).unwrap().spoiled.unwrap().contains("stood still"));
    sky.world.paused = true;
    assert!(sky.tick(1).unwrap().spoiled.unwrap().contains("paused"));
}

#[test]
fn what_never_comes_is_a_named_stop() {
    let end = |mut sky: Sky| {
        loop {
            assert!(sky.ms < 1_000_000);
            if let Err(refusal) = sky.tick(1) {
                return refusal.name();
            }
        }
    };
    assert_eq!(end(Sky::new(Made::default())), "benchmark-no-world");
    assert_eq!(end(Sky::new(Made { playable: true, opening: u32::MAX, ..Made::default() })), "benchmark-scripts-stay");
    assert_eq!(end(Sky::new(Made { playable: true, lost: true, ..Made::default() })), "benchmark-player-lost");
}
