//! Non-destructive snapshots at the same title-present boundary as Meter.
//! Keep the export order and the three reset schedules in one declaration.
use super::{
    CARD_CLOCK_US, COPY_BACK, LATE_WAITED, PREPARING, SUBMISSION_US, TEX_PARTS, WHY_FENCE,
    WHY_MOST, WHY_READ, WHY_RUN, WHY_STALE, WHY_SYNC, WHY_VALUE,
};
use crate::play_profile as profile;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

macro_rules! columns {
    (gauges: $($g:ident),+; totals: $($t:ident),+; second: $($s:ident),+; report: $($r:ident),+;) => {
        #[derive(Clone, Copy, Default)]
        pub(crate) struct Frame {
            $( $g: u64, )+ $( $t: u64, )+ $( $s: u64, )+ $( $r: u64, )+
        }

        impl Frame {
            pub(crate) const FIELDS: &'static [&'static str] = &[
                $( stringify!($g), )+ $( stringify!($t), )+ $( stringify!($s), )+ $( stringify!($r), )+
            ];
            pub(crate) fn values(self) -> [u64; Self::FIELDS.len()] {
                [$( self.$g, )+ $( self.$t, )+ $( self.$s, )+ $( self.$r, )+]
            }
            fn since(self, old: &Self) -> Self {
                Self {
                    $( $t: self.$t.saturating_sub(old.$t), )+
                    $( $s: self.$s.saturating_sub(old.$s), )+
                    $( $r: self.$r.saturating_sub(old.$r), )+
                    ..self
                }
            }
            pub(super) fn second(&mut self) { $( self.$s = 0; )+ }
            pub(super) fn report(&mut self) { $( self.$r = 0; )+ }
        }
    };
}

columns! {
    gauges: present, token, flags, present_us, in_flight, pipeline_queue, pipeline_active,
        fg_extra, clocked, first;
    totals: draws, dispatches, submits, completions, pipelines_new, pipelines_cached,
        shader_hits, shader_misses, rt_builds, pace_us, pipeline_us, pipeline_requests,
        io_requests, io_errors, io_bytes, io_us, io_queue_us, io_refused, errors, warnings;
    second: draw_drops, prepare_us, wait_us, copy_us, copy_bytes, back_us, back_bytes,
        sync_us, value_us, stale_us, read_us, step_us, backlog_us, fence_us,
        remaps, remap_wait_us, remap_us, heap_us, idle_us, idle_submit_us;
    report: texture_us, slots_us;
}

#[derive(Default)]
pub(super) struct Sampler {
    id: u64,
    pub(super) last: Frame,
}

pub(super) static CLOCK_READY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
pub(crate) static ADAPTER: AtomicU64 = AtomicU64::new(0);
pub(crate) static MEMORY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
pub(crate) static MEMORY_FRAME: AtomicU64 = AtomicU64::new(0);

impl Sampler {
    pub(super) fn sample(&mut self, now: Instant, present: u64, timer: Option<profile::Timer>) {
        let Some(timer) = timer else { return };
        let id = profile::session();
        if id == 0 || id != timer.id {
            return;
        }
        let (submits, completions) = super::submissions();
        let [
            _,
            pipelines_new,
            pipelines_cached,
            pipeline_active,
            pipeline_queue,
        ] = crate::pipeline::host_counts();
        let (shader_hits, shader_misses) = crate::shader_cache::counts();
        let [
            pace_us,
            pipeline_us,
            pipeline_requests,
            io_requests,
            io_errors,
            io_bytes,
            io_us,
            io_queue_us,
            io_refused,
        ] = profile::counts();
        let (errors, warnings) = vint_core::logging::counts();
        let relay = |i: usize| LATE_WAITED[i].load(Relaxed);
        let [mips, take, drain, slots_us] = TEX_PARTS.each_ref().map(|n| n.load(Relaxed));
        let [remaps, remap_wait_us, remap_us] =
            crate::watch::REMAPS.each_ref().map(|n| n.load(Relaxed));
        // Observe existing F9/bench clocks only. Capturing with the HUD hidden
        // must not add fences to each graphics and compute submission.
        let clocked = CLOCK_READY.load(Relaxed)
            && (crate::overlay::perf::state() != 0 || super::Host::card_clock_held_enabled());
        let counts = Frame {
            present,
            token: crate::frame::current(),
            flags: u64::from(profile::flags()),
            present_us: timer.elapsed(now),
            in_flight: submits.saturating_sub(completions),
            pipeline_queue,
            pipeline_active,
            fg_extra: crate::dlssfg::generated_each().into(),
            clocked: u64::from(clocked),
            first: u64::from(self.id != id),
            draws: crate::draw::drawn(),
            dispatches: crate::draw::dispatched(),
            submits,
            completions,
            pipelines_new,
            pipelines_cached,
            shader_hits,
            shader_misses,
            rt_builds: crate::rt::activity().0,
            pace_us,
            pipeline_us,
            pipeline_requests,
            io_requests,
            io_errors,
            io_bytes,
            io_us,
            io_queue_us,
            io_refused,
            errors,
            warnings,
            draw_drops: crate::draw::dropped_now(),
            prepare_us: SUBMISSION_US[0].load(Relaxed),
            wait_us: SUBMISSION_US[1].load(Relaxed),
            copy_us: PREPARING[0].load(Relaxed),
            copy_bytes: PREPARING[1].load(Relaxed),
            back_us: COPY_BACK[0].load(Relaxed),
            back_bytes: COPY_BACK[1].load(Relaxed),
            sync_us: relay(WHY_SYNC),
            value_us: relay(WHY_VALUE),
            stale_us: relay(WHY_STALE),
            read_us: relay(WHY_READ),
            step_us: relay(WHY_RUN),
            backlog_us: relay(WHY_MOST),
            fence_us: relay(WHY_FENCE),
            remaps,
            remap_wait_us,
            remap_us,
            heap_us: crate::draw::HEAP_BUFFER_MICROS.load(Relaxed),
            idle_us: CARD_CLOCK_US[0].load(Relaxed),
            idle_submit_us: CARD_CLOCK_US[1].load(Relaxed),
            texture_us: mips + take + drain + slots_us,
            slots_us,
        };
        let mut delta = counts.since(if self.id == id { &self.last } else { &counts });
        if self.last.clocked == 0 || !clocked {
            delta.clocked = 0;
            delta.idle_us = 0;
            delta.idle_submit_us = 0;
        }
        self.last = counts;
        self.id = id;
        profile::frame(id, now, delta);
    }
}

#[test]
fn play_profile_reset_schedules_keep_independent_counters() {
    let mut a = Frame {
        present: 7,
        draws: 99,
        io_bytes: 500,
        texture_us: 2436,
        prepare_us: 2000,
        ..Frame::default()
    };
    let b = Frame {
        present: 8,
        draws: 110,
        io_bytes: 560,
        texture_us: 2438,
        prepare_us: 2300,
        ..Frame::default()
    };
    assert_eq!(b.since(&a).present, 8);
    assert_eq!(b.since(&a).prepare_us, 300);
    a.second();
    assert_eq!(b.since(&a).prepare_us, 2300);
    assert_eq!(b.since(&a).texture_us, 2);
    a.report();
    assert_eq!(b.since(&a).texture_us, 2438);
    assert_eq!(b.since(&a).io_bytes, 60);
    assert_eq!(b.since(&a).draws, 11);
    assert_eq!(b.since(&b).draws, 0);
}
