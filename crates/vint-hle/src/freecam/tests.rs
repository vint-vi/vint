// Adapted by VINT on 2026-12-30 from EngineHook 3.2.0 (GPL-3.0-or-later).
use super::camera::{Frame, packed, write};
use super::flight::{Flight, MEASURED, Phase, World};
use super::route::{View, view};
use super::{Refusal, flight, joaat, title};
use std::time::Duration;

#[test]
fn only_the_prologue_is_not_started() {
    assert!(title::of_the_prologue(joaat("introprologue")) && title::of_the_prologue(0x71BD_9CF7));
    assert_eq!(
        joaat("introcredits"),
        0xF024_C932,
        "the hash the title starts it by"
    );
    assert!(!title::of_the_prologue(joaat("story000")));
}

#[test]
fn a_place_is_a_sector_and_a_rest() {
    let [x, y, z, sectors] = packed([-432.0, 737.0, 5.5]);
    assert_eq!((x, y, z), (-16.0, 1.0, 5.5));
    let sectors = sectors.to_bits();
    assert_eq!(
        (sectors as u16 as i16, (sectors >> 16) as u16 as i16),
        (-13, 23)
    );
}

#[test]
fn the_frame_gets_a_level_view_and_the_cut() {
    use std::mem::offset_of;
    assert_eq!(
        (
            offset_of!(Frame, position),
            offset_of!(Frame, field_of_view)
        ),
        (0x30, 0x50)
    );
    assert_eq!(
        (offset_of!(Frame, depth_of_field), offset_of!(Frame, flags)),
        (0x60, 0xA4)
    );
    // SAFETY: plain numbers.
    let mut frame: Frame = unsafe { std::mem::zeroed() };
    frame.flags = 0x0120;
    let shown = View {
        position: [1.0, 2.0, 3.0],
        forward: [0.6, 0.64, -0.48],
        cut: true,
    };
    write(&mut frame, &shown);
    assert_eq!(frame.flags, 0x010D);
    let dot = |a: [f32; 4], b: [f32; 4]| (0..3).map(|i| a[i] * b[i]).sum::<f32>();
    for (a, b) in [
        (frame.right, frame.forward),
        (frame.right, frame.up),
        (frame.forward, frame.up),
    ] {
        assert!(dot(a, b).abs() < 1e-5);
    }
    assert!(
        frame.right[2] == 0.0 && frame.up[2] > 0.0 && (dot(frame.up, frame.up) - 1.0).abs() < 1e-5
    );
    // Right x forward = up.
    let [r, f] = [frame.right, frame.forward];
    assert!((r[0] * f[1] - r[1] * f[0] - frame.up[2]).abs() < 1e-5);
    write(
        &mut frame,
        &View {
            cut: false,
            ..shown
        },
    );
    assert_eq!(frame.flags & 0x000C, 0x000C, "the title's own cut stays");
}

#[test]
fn the_route_is_the_same_at_the_same_time_and_has_no_jump() {
    let at = |ms: u64| view(Duration::from_millis(ms), MEASURED);
    let apart =
        |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt();
    assert!(apart(at(0).position, [-432.0, 737.0, 5.5]) < 0.1);
    assert!(apart(at(60_000).position, [-720.0, -1025.0, 5.8]) < 0.5);
    let mut way = 0.0;
    for ms in (0..60_000).step_by(10) {
        let (now, next) = (at(ms), at(ms + 10));
        let step = apart(now.position, next.position);
        assert!(step < 0.35, "{step} m in 10 ms at {ms} ms");
        assert!(
            apart(now.forward, next.forward) < 0.02,
            "the view turns at {ms} ms"
        );
        assert!(
            (5.0..13.5).contains(&now.position[2]),
            "height {} at {ms} ms",
            now.position[2]
        );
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
        if self.lost {
            Err("benchmark-player-lost")
        } else {
            Ok(())
        }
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
        Sky {
            flight: Flight::new(),
            world,
            ms: 0,
        }
    }

    fn tick(&mut self, presented: usize) -> Result<flight::Tick, Refusal> {
        self.ms += 10;
        self.flight
            .tick(Duration::from_millis(self.ms), presented, &mut self.world)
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
    let mut sky = Sky::new(Made {
        opening: 3,
        ..Made::default()
    });
    for _ in 0..100 {
        assert_eq!(
            sky.tick(1).unwrap(),
            flight::Tick::default(),
            "nothing before the world"
        );
    }
    sky.world.playable = true;
    sky.until(Phase::Settle);
    assert_eq!((sky.world.scenes, sky.world.opening), (1, 0));
    assert!(sky.world.followed.unwrap().cut);
    sky.until(Phase::WarmUp);
    let start = sky.world.followed.unwrap().position;
    sky.until(Phase::Back);
    assert!(sky.world.followed.unwrap().cut && sky.world.followed.unwrap().position == start);
    assert!(!sky.tick(1).unwrap().view.unwrap().cut, "one cut");
    sky.until(Phase::Measured);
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
fn a_pause_in_the_measured_part_is_no_result() {
    let mut sky = Sky::new(Made {
        playable: true,
        ..Made::default()
    });
    sky.until(Phase::Measured);
    assert!(
        sky.tick(400)
            .unwrap()
            .spoiled
            .unwrap()
            .contains("stood still")
    );
    sky.world.paused = true;
    assert!(sky.tick(1).unwrap().spoiled.unwrap().contains("paused"));
}

#[test]
fn what_never_comes_is_a_named_stop() {
    let end = |mut sky: Sky| {
        loop {
            assert!(sky.ms < 1_000_000);
            if let Err(refusal) = sky.tick(1) {
                return refusal;
            }
        }
    };
    assert_eq!(end(Sky::new(Made::default())), "benchmark-no-world");
    assert_eq!(
        end(Sky::new(Made {
            playable: true,
            opening: u32::MAX,
            ..Made::default()
        })),
        "benchmark-scripts-stay"
    );
    assert_eq!(
        end(Sky::new(Made {
            playable: true,
            lost: true,
            ..Made::default()
        })),
        "benchmark-player-lost"
    );
}

#[test]
fn global_addresses_follow_the_checked_instructions() {
    let mut checked = 0;
    for row in super::ROWS.iter().filter(|row| row.form == "global") {
        // RIP-relative load or compare. Some signatures also include a trailing return.
        let (operand, len) = match row.bytes {
            [0x48, 0x8b, ..] => (3, 7),
            [0x66, 0x83, ..] => (3, 8),
            [0x80, ..] => (2, 7),
            [0x38 | 0x8a, ..] => (2, 6),
            _ => panic!("unexpected reference at {}", row.name),
        };
        let disp = i32::from_le_bytes(row.bytes[operand..operand + 4].try_into().unwrap());
        assert_eq!(
            (row.rva + len).checked_add_signed(disp as isize),
            Some(row.global),
            "{}",
            row.name
        );
        checked += 1;
    }
    assert_eq!(checked, 9);
}
