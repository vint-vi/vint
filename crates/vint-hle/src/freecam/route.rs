// Adapted by VINT on 2026-12-30 from EngineHook 3.2.0 (GPL-3.0-or-later).
//! The route: an avenue from north to south, over the lanes at the height of
//! a lorry's roof, up the drawbridge and to the bend behind it. The place is
//! a function of the time alone. The line that is free of poles and lights was
//! known from Legend's and VIrage's flights (fact only); points, speed, curve
//! and view are ours.

use std::sync::OnceLock;
use std::time::Duration;

/// About 40 m apart.
const POINTS: [[f32; 3]; 47] = [
    [-432.0, 737.0, 5.5],
    [-432.4, 697.0, 5.5],
    [-432.8, 657.0, 5.5],
    [-430.8, 617.0, 5.5],
    [-426.7, 577.0, 5.5],
    [-423.0, 537.0, 5.5],
    [-422.7, 497.0, 5.5],
    [-422.4, 457.0, 5.5],
    [-422.2, 417.0, 5.5],
    [-422.0, 377.0, 5.5],
    [-422.0, 337.0, 5.5],
    [-422.0, 296.0, 5.5],
    [-422.0, 256.0, 5.5],
    [-421.9, 216.0, 5.5],
    [-421.0, 176.0, 5.5],
    [-420.0, 136.0, 5.5],
    [-419.1, 96.0, 5.5],
    [-418.8, 56.0, 5.5],
    [-427.0, 17.0, 5.5],
    [-438.5, -21.0, 5.5],
    [-445.9, -61.0, 5.5],
    [-450.8, -100.0, 5.5],
    [-448.9, -140.0, 5.5],
    [-446.0, -180.0, 5.5],
    [-443.4, -220.0, 5.5],
    [-442.0, -260.0, 5.5],
    [-442.0, -300.0, 5.5],
    [-442.0, -340.0, 5.5],
    [-442.4, -381.0, 5.5],
    [-445.8, -421.0, 5.5],
    [-451.2, -460.0, 5.5],
    [-457.2, -500.0, 5.7],
    [-467.3, -539.0, 7.3],
    [-479.6, -577.0, 9.6],
    [-492.6, -615.0, 11.5],
    [-506.6, -652.0, 12.6],
    [-522.4, -689.0, 11.5],
    [-537.0, -726.0, 9.4],
    [-552.0, -763.0, 6.8],
    [-575.1, -794.0, 5.8],
    [-604.9, -821.0, 5.8],
    [-634.7, -848.0, 5.8],
    [-662.0, -876.0, 5.8],
    [-678.6, -912.0, 5.8],
    [-692.4, -950.0, 5.8],
    [-706.2, -987.0, 5.8],
    [-720.0, -1025.0, 5.8],
];

/// Pieces a stretch between two points is measured in.
const PIECES: usize = 16;
/// The camera gathers its speed for this long.
const GATHER_S: f32 = 2.0;
/// The view turns to one side and the other: how far, and how long both take.
const SWAY: f32 = 25.0;
const SWAY_S: f32 = 20.0;
/// How far the view is below the horizon.
const DOWN: f32 = 3.0;

/// Where the camera is and what it looks at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    pub position: [f32; 3],
    /// Of length 1.
    pub forward: [f32; 3],
    /// Not the picture before, moved on: another place.
    pub cut: bool,
}

/// The curve through the points (Catmull-Rom), `t` from 0 to the last point.
fn curve(t: f32) -> [f32; 3] {
    let last = POINTS.len() - 1;
    let i = (t.max(0.0) as usize).min(last - 1);
    let f = (t - i as f32).clamp(0.0, 1.0);
    let point = |k: usize, axis: usize| -> f32 {
        // One point more at each end, straight on.
        match k {
            0 => 2.0 * POINTS[0][axis] - POINTS[1][axis],
            k if k == last + 2 => 2.0 * POINTS[last][axis] - POINTS[last - 1][axis],
            k => POINTS[k - 1][axis],
        }
    };
    std::array::from_fn(|axis| {
        let [a, b, c, d] = [
            point(i, axis),
            point(i + 1, axis),
            point(i + 2, axis),
            point(i + 3, axis),
        ];
        0.5 * (2.0 * b
            + (c - a) * f
            + (2.0 * a - 5.0 * b + 4.0 * c - d) * f * f
            + (3.0 * b - a - 3.0 * c + d) * f * f * f)
    })
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// The way from the start to each piece's end, metres.
fn ways() -> &'static [f32] {
    static WAYS: OnceLock<Vec<f32>> = OnceLock::new();
    WAYS.get_or_init(|| {
        let mut ways = vec![0.0];
        for i in 1..=(POINTS.len() - 1) * PIECES {
            let at = |i: usize| curve(i as f32 / PIECES as f32);
            ways.push(ways[i - 1] + distance(at(i - 1), at(i)));
        }
        ways
    })
}

/// The curve's place after `way` metres.
fn after(way: f32) -> f32 {
    let ways = ways();
    let i = ways.partition_point(|&w| w <= way).clamp(1, ways.len() - 1);
    let (from, to) = (ways[i - 1], ways[i]);
    ((i - 1) as f32 + ((way - from) / (to - from)).clamp(0.0, 1.0)) / PIECES as f32
}

/// The view `time` after the start of a flight that takes `whole`.
pub(super) fn view(time: Duration, whole: Duration) -> View {
    let (time, whole) = (time.min(whole).as_secs_f32(), whole.as_secs_f32());
    let length = ways()[ways().len() - 1];
    let speed = length / (whole - GATHER_S / 2.0);
    let way = if time < GATHER_S {
        speed * time * time / (2.0 * GATHER_S)
    } else {
        speed * (time - GATHER_S / 2.0)
    };
    let t = after(way);
    // Along the way, by a stretch long enough to be smooth.
    let (behind, ahead) = (
        curve(t - 0.25),
        curve((t + 0.5).min((POINTS.len() - 1) as f32)),
    );
    let sway = SWAY.to_radians() * (time / SWAY_S * std::f32::consts::TAU).sin();
    let heading = (ahead[1] - behind[1]).atan2(ahead[0] - behind[0]) + sway;
    let down = DOWN.to_radians();
    View {
        position: curve(t),
        forward: [
            heading.cos() * down.cos(),
            heading.sin() * down.cos(),
            -down.sin(),
        ],
        cut: false,
    }
}
