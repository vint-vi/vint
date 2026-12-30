//! The figures of a run, from the times of its frames.

use enginehook_d3d12::present::late::PresentedFrame;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Figures {
    pub frames: usize,
    pub seconds: f64,
    /// All as frames per second.
    pub average: f64,
    /// The mean time of the slowest 1 % and 0.1 % of the frames; `None` with
    /// fewer than 100 and 1000 frames.
    pub low_1: Option<f64>,
    pub low_01: Option<f64>,
    /// 99 % of the frames were at least this fast.
    pub percentile_99: Option<f64>,
    pub worst_ms: f64,
    /// Frames in which the card still had the one before, percent.
    pub gpu_behind: f64,
    /// Frames with a driver compile, and over the VRAM budget.
    pub compiling: usize,
    pub over_budget: usize,
}

impl Figures {
    /// `None`: no frame, or no time.
    pub fn of(frames: &[PresentedFrame]) -> Option<Figures> {
        let mut times: Vec<u32> = frames.iter().map(|f| f.us).collect();
        // The slowest first.
        times.sort_unstable_by(|a, b| b.cmp(a));
        let sum = |times: &[u32]| times.iter().map(|&us| u64::from(us)).sum::<u64>() as f64;
        let (count, us) = (times.len(), sum(&times));
        if us == 0.0 {
            return None;
        }
        let rate = |us: f64| 1e6 / us;
        let slowest = |share: usize| {
            let n = count / share;
            (n != 0).then(|| rate(sum(&times[..n]) / n as f64))
        };
        let with = |mark: fn(&PresentedFrame) -> bool| frames.iter().filter(|f| mark(f)).count();
        Some(Figures {
            frames: count,
            seconds: us / 1e6,
            average: rate(us / count as f64),
            low_1: slowest(100),
            low_01: slowest(1000),
            percentile_99: (count >= 100).then(|| rate(f64::from(times[count / 100]))),
            worst_ms: f64::from(times[0]) / 1e3,
            gpu_behind: with(|f| f.gpu_behind) as f64 * 100.0 / count as f64,
            compiling: with(|f| f.compiling),
            over_budget: with(|f| f.over_budget),
        })
    }
}
