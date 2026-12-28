//! The runtime experiment switches (`VINT_RUNTIME_V1`, `VINT_V2_*` to
//! `VINT_V9_*`), one module a generation. Each switch is on only where its
//! variable is `1`, and is read once: a capture's recorded switch set stays
//! the same. Counters are cumulative, so captures never reset other observers.

/// The bits of the variables that are `1`, in order.
fn asked(variables: &[&str]) -> u32 {
    (0..).zip(variables).fold(0, |bits, (at, name)| {
        bits | u32::from(std::env::var(name).as_deref() == Ok("1")) << at
    })
}

/// A generation's switches, and the names of those in force, in this order.
macro_rules! switches {
    ($($name:ident = $variable:literal $(unless $by:path)?),+ $(,)?) => {
        #[allow(non_camel_case_types)]
        enum At { $($name),+ }

        fn on(at: At) -> bool {
            static ASKED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
            ASKED.get_or_init(|| super::asked(&[$($variable),+])) >> at as u32 & 1 != 0
        }

        $(pub fn $name() -> bool { on(At::$name) $(&& !$by())? })+

        pub(crate) fn switches() -> &'static [&'static str] {
            static NAMES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
            NAMES.get_or_init(|| {
                [$((stringify!($name), $name())),+]
                    .into_iter()
                    .filter_map(|(name, on)| on.then_some(name))
                    .collect()
            })
        }
    };
}

macro_rules! counters {
    ($($name:ident),+ $(,)?) => {
        $(pub static $name: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);)+
    };
}

pub mod v1 {
    pub fn enabled() -> bool {
        static ON: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        *ON.get_or_init(|| super::asked(&["VINT_RUNTIME_V1"])) != 0
    }
    counters! {
        COMPARE_PIECES, SHARED_PIECES, RELAY_READY, CLEAN_PLANS, FALLBACK_BATCHES, DIRECT_BYTES, BYPASS,
        PLANE_PAIRS, FETCH_BYTES, FALLBACK_BYTES, BLOCKED_READY,
    }
}

pub mod v2 {
    switches! {
        relay = "VINT_V2_RELAY",
        composition = "VINT_V2_COMPOSITION",
        buffers = "VINT_V2_BUFFERS",
        streaming = "VINT_V2_STREAMING",
        textures = "VINT_V2_TEXTURES",
        submission = "VINT_V2_SUBMISSION",
        pacing = "VINT_V2_PACING",
        profile = "VINT_V2_PROFILE",
    }
    counters! {
        STREAM_STARTS, QUEUE_OLD, TEXTURE_JOBS, TEXTURE_BYTES, IO_READ_US, IO_DECODE_US, IO_LAND_US,
        IO_STORE_US, IO_STORED, BUFFER_SKIPS, BUFFER_VIEWS, BUFFER_JOIN_US, BUFFER_REFRESH_US,
        PACE_MISSES, PACE_HOLD_US, PACE_DRAIN_US, PACE_FRAMES, EARLY_BATCHES, FLIGHT_WAITS,
        GPU_GRAPHICS_US, GPU_COMPUTE_US, GPU_LISTS,
    }
}

pub mod v3 {
    use std::sync::{OnceLock, atomic::AtomicU64};

    switches! {
        profile = "VINT_V3_PROFILE",
        textures = "VINT_V3_TEXTURES",
        streaming = "VINT_V3_STREAMING",
        compute = "VINT_V3_COMPUTE",
        pacing = "VINT_V3_PACING",
    }
    counters! {
        FILE_READ_US, MEMORY_COPY_US, STORE_HIT_US, STORE_MISS_US, STORE_HITS, STORE_MISSES,
        AGE_UNDER_1MS, AGE_1_4MS, AGE_4_16MS, AGE_OVER_16MS, STATUS_US, STATUS_COUNT, COALESCED_READS,
        DECODE_DEFERRED, TEXTURE_PREFETCH, TEXTURE_REUSE, TEXTURE_BATCHES, TEXTURE_PREP_US,
        PACE_PRESENTS, PACE_LATE_US, PACE_EARLY_US, PACE_PENDING, PACE_SAMPLES, DISPLAY_INTERVALS,
        DISPLAY_US, DISPLAY_SKIPS, DISPLAY_INVALID, GPU_LIGHT_US, GPU_REFLECT_US, GPU_GI_US,
        GPU_GEOMETRY_US, GPU_SHADOW_US, GPU_VOLUME_US, GPU_POST_US, GPU_SCALE_US, GPU_LAYER_US,
        GPU_BARRIER_US, GPU_OTHER_US, GPU_OVERFLOW,
    }

    // Expire pressure even if presents stop during a loading screen.
    fn clock_ms() -> u64 {
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_millis() as u64
    }
    static UNTIL: AtomicU64 = AtomicU64::new(0);

    pub(crate) fn frame(us: u32) {
        if (streaming() || super::v4::streaming() || super::v9::bursts()) && (40_000..150_000).contains(&us) {
            UNTIL.store(clock_ms() + 150, std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub fn pressured() -> bool {
        clock_ms() < UNTIL.load(std::sync::atomic::Ordering::Relaxed)
    }
}

pub mod v4 {
    use std::sync::OnceLock;

    switches! {
        geometry = "VINT_V4_GEOMETRY",
        submission = "VINT_V4_SUBMISSION",
        lighting = "VINT_V4_LIGHTING",
        textures = "VINT_V4_TEXTURES",
        streaming = "VINT_V4_STREAMING",
        profile = "VINT_V4_PROFILE",
    }
    counters! {
        GEOMETRY_SAVED, LIGHTING_SAVED, RT_DECODE_SAVED, TEXTURE_SAVED, EARLY_PREFIX, PREFIX_LISTS,
        WINDOW_WAIT_US, STREAM_RELAXED, STREAM_URGENT, GPU_SAMPLED, GPU_TRUNCATED,
    }

    use std::collections::HashMap;
    use std::sync::{Mutex, MutexGuard, atomic::Ordering::Relaxed};

    #[derive(Default)]
    pub(crate) struct Histogram {
        session: u64,
        programs: HashMap<&'static str, (u64, u64, u64)>,
    }

    pub(crate) fn histogram() -> MutexGuard<'static, Histogram> {
        static HOT: OnceLock<Mutex<Histogram>> = OnceLock::new();
        let mut data = HOT
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let session = crate::play_profile::session();
        if data.session != session {
            data.programs.clear();
            data.session = session;
        }
        data
    }

    impl Histogram {
        pub(crate) fn record(&mut self, label: &'static str, duration: u64) {
            if self.programs.len() >= 4096 && !self.programs.contains_key(label) {
                GPU_TRUNCATED.fetch_add(1, Relaxed);
                return;
            }
            let (total, count, peak) = self.programs.entry(label).or_default();
            *total += duration;
            *count += 1;
            *peak = (*peak).max(duration);
            if !label.starts_with("layer:") {
                GPU_SAMPLED.fetch_add(1, Relaxed);
            }
        }
    }

    fn label_text(label: &str) -> String {
        let mut name: String = label
            .chars()
            .take(192)
            .map(|c| {
                if c.is_ascii_graphic() && !matches!(c, '"' | '\\') {
                    c
                } else {
                    ' '
                }
            })
            .collect();
        if let Some((_, known)) = crate::bvh::WALKERS
            .iter()
            .find(|(id, _)| label.contains(id))
        {
            name.push(' ');
            name.push_str(known);
        }
        name
    }

    // Layer spans are measured on every frame, so rank them separately.
    pub(crate) fn snapshot() -> String {
        if !profile() && !super::v5::detail() && !(super::v7::attribution() || (super::v8::profile() || super::v9::profile())) {
            return String::new();
        }
        let data = std::mem::take(&mut histogram().programs);
        let mut rows: Vec<_> = data.into_iter().collect();
        rows.sort_unstable_by_key(|(name, (us, _, _))| (std::cmp::Reverse(*us), *name));
        let mut entries = Vec::new();
        for layer in [false, true] {
            for (name, (us, count, peak)) in rows
                .iter()
                .filter(|(n, _)| n.starts_with("layer:") == layer)
                .take(32)
            {
                entries.push(format!(r#"["{}",{us},{count},{peak}]"#, label_text(name)));
            }
        }
        let mut report = format!(r#","v4_hot":[{}]"#, entries.join(","));
        if super::v7::attribution() || (super::v8::profile() || super::v9::profile()) {
            let mut totals = std::collections::BTreeMap::new();
            let mut unknown = Vec::new();
            for &(name, (us, count, peak)) in &rows {
                let label = label_text(name);
                let family = workload(&label);
                let pair = totals.entry(family).or_insert([0u64; 2]);
                pair[0] += us;
                pair[1] += count;
                if matches!(family, "other graphics" | "other compute" | "unclassified")
                    && unknown.len() < 12
                {
                    unknown.push(format!(r#"["{label}",{us},{count},{peak}]"#));
                }
            }
            report.push_str(&format!(
                r#","v7_work":{totals:?},"v7_unknown":[{}]"#,
                unknown.join(",")
            ));
        }
        if super::v6::classification() {
            // Aggregate before top-N clipping. Keep layer spans (all frames)
            // separate from pipeline spans (sampled frames only).
            let mut classes = std::collections::BTreeMap::new();
            for (name, (us, _, _)) in rows {
                *classes.entry(classify(&label_text(name))).or_insert(0u64) += us;
            }
            report.push_str(&format!(r#","v6_classes_us":{classes:?}"#));
        }
        report
    }

    #[test]
    fn runtime_v4_pipeline_names_and_totals() {
        let mut h = Histogram::default();
        h.record("layer: sample", 12);
        h.record("layer: sample", 7);
        assert_eq!(h.programs["layer: sample"], (19, 2, 12));
        assert!(label_text("compute 6d7fe7745ab9c6d8").contains("RaytraceVBuffer"));
        assert_eq!(label_text("a\"b\\c\n"), "a b c ");
    }

    fn classify(name: &str) -> &'static str {
        let label = name.to_ascii_lowercase();
        let has = |keys: &[&str]| keys.iter().any(|key| label.contains(key));
        if label.starts_with("layer:") {
            if has(&["fsr"]) {
                "layer upscaling"
            } else if has(&["barrier"]) {
                "layer barriers"
            } else {
                "other layer"
            }
        } else if has(&[
            "volumetric",
            "atmosphere",
            "1aa247ed3653b616",
            "6871d6e4b3ac9a10",
            "926c46bab3b86bd6",
        ]) {
            "volumetrics"
        } else if has(&[
            "ff6fdf23ce0b9048",
            "71883e40620a567a",
            "34992f2b65a789a5",
            "reconstruction",
            "upscale",
        ]) {
            "reconstruction"
        } else if has(&[
            "adc5c689b0552cc2",
            "64ea0f3428db6a24",
            "db875f50a166bd91",
            "3a087a87f2a2ad3c",
            "89069e131eabee03",
        ]) {
            "outdoor geometry"
        } else if has(&["39f0e9aeb156a61c", "2dc364df5d3278b8", "screenprobes"]) {
            "probes and gathers"
        } else if has(&[
            "raytracevbuffer",
            "gathervbuffer",
            "gatheralphavbuffer",
            "3592426e3e9142d8",
            "36f04a4ed0ad1d9b",
            "3d121c93c7f9a057",
        ]) {
            "ray materials"
        } else if has(&["shadow"]) {
            "shadows"
        } else if label.starts_with("draws") {
            "other graphics"
        } else if label.starts_with("compute ") || label == "dispatches" {
            "other compute"
        } else {
            "unclassified"
        }
    }

    #[test]
    fn runtime_v6_classification() {
        assert_eq!(classify("layer: FSR runtime"), "layer upscaling");
        assert_eq!(classify("compute 6871d6e4b3ac9a10"), "volumetrics");
        assert_eq!(
            classify(&label_text("compute 6d7fe7745ab9c6d8")),
            "ray materials"
        );
        assert_eq!(classify("draws: mesh adc5c689b0552cc2"), "outdoor geometry");
        assert_eq!(classify("unknown"), "unclassified");
    }

    fn workload(label: &str) -> &'static str {
        if label.starts_with("layer:") {
            return classify(label);
        }
        for (hash, name) in [
            ("191ecaed66eea3b1", "tiled cascade shadows"),
            ("915ed81ea580a276", "classified gather"),
            ("87df99711607dd60", "classified gather"),
            ("6697dff15287e544", "raymarched local lights"),
            ("776d835da5ffa646", "classified gather"),
            ("48e74d16cbfa45e3", "lighting material"),
            ("5cf00dc39042edaf", "checkerboard lighting"),
            ("a53a7977fe762268", "compute a53a7977 (unidentified)"),
            ("adc5c689b0552cc2", "wind foliage"),
            ("89a622617919c92a", "outdoor mesh"),
            ("8f690b0f5dbbce02", "outdoor mesh"),
            ("0a2ea81ca59d6510", "outdoor depth"),
            ("39f0e9aeb156a61c", "probe placement"),
            ("2dc364df5d3278b8", "lighting gather A"),
            ("940c2635dc1312f4", "lighting gather B"),
            ("982f3cccd5c04294", "opaque raymarch"),
            ("ff6fdf23ce0b9048", "opaque spatial"),
            ("71883e40620a567a", "opaque temporal"),
            ("34992f2b65a789a5", "glass temporal"),
        ] {
            if label.contains(hash) {
                return name;
            }
        }
        let lower = label.to_ascii_lowercase();
        if lower.contains("terrain") || lower.contains("environment") {
            return "terrain and environment";
        }
        if lower.contains("upscal") || lower.contains("fsr") {
            return "upscaling";
        }
        classify(label)
    }

    #[test]
    fn runtime_v7_split_temporal_costs() {
        assert_eq!(workload("compute 6697dff15287e544"), "raymarched local lights");
        assert_eq!(workload("draws: pixel 48e74d16cbfa45e3"), "lighting material");
        assert_eq!(workload("compute 71883e40620a567a"), "opaque temporal");
        assert_eq!(workload("compute 34992f2b65a789a5"), "glass temporal");
        assert_eq!(workload("compute deadbeef"), "other compute");
    }
}

pub mod v5 {
    use std::sync::{OnceLock, atomic::AtomicU64};

    switches! {
        submission = "VINT_V5_SUBMISSION",
        geometry = "VINT_V5_GEOMETRY",
        resources = "VINT_V5_RESOURCES",
        lighting = "VINT_V5_LIGHTING",
        structures = "VINT_V5_STRUCTURES",
        diagnostics = "VINT_V5_DIAGNOSTICS",
        profile = "VINT_V5_PROFILE",
    }
    counters! {
        GEOMETRY_HITS, LIGHTING_HITS, RESOLVE_BATCHES, STRUCTURE_HITS, TEXTURE_PLANS, ROWS_REUSED,
        SLOT_BATCHES, READY_RELEASES, LOCK_US, PLAN_US, SWEEP_US, DEPENDENCY_US, DRAIN_US, QUEUED_LISTS,
        EMPTY_STARTS, SUBMISSIONS, HITCHES,
    }

    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    pub(crate) static STARVED: AtomicBool = AtomicBool::new(false);
    static UNTIL: AtomicU64 = AtomicU64::new(0);
    static CAPTURE: AtomicU64 = AtomicU64::new(0);
    pub(crate) fn mode() -> &'static str {
        static MODE: OnceLock<&str> = OnceLock::new();
        MODE.get_or_init(|| {
            if !profile() {
                "off"
            } else {
                match std::env::var("VINT_V5_MODE").as_deref() {
                    Ok("detailed") => "detailed",
                    Ok("hitch") => "hitch",
                    _ => "lightweight",
                }
            }
        })
    }

    pub(crate) fn trigger() {
        if profile() && mode() == "hitch" && crate::play_profile::active() {
            CAPTURE.store(crate::play_profile::session(), Relaxed);
            UNTIL.fetch_max(crate::frame::current().saturating_add(16), Relaxed);
            HITCHES.fetch_add(1, Relaxed);
        }
    }

    pub(crate) fn detail() -> bool {
        profile() && mode() != "lightweight"
    }

    pub(crate) fn sampling() -> bool {
        if !detail() {
            return false;
        }
        let token = crate::frame::current();
        if mode() == "detailed" {
            return token % 16 == 0;
        }
        // Sparse lead-in plus closer observations for 16 frames after triggers.
        token % 64 == 0
            || (CAPTURE.load(Relaxed) == crate::play_profile::session()
                && token <= UNTIL.load(Relaxed)
                && token % 4 == 0)
    }

    thread_local! {
        static REASON: std::cell::Cell<Option<&'static str>> = const {std::cell::Cell::new(None)};
    }

    pub(crate) fn reject(reason: &'static str) -> bool {
        if diagnostics() {
            REASON.set(Some(reason));
        }
        false
    }
    pub(crate) fn take_reason() -> &'static str {
        REASON.take().unwrap_or("recording")
    }

    #[test]
    fn runtime_v5_reason_is_consumed_once() {
        REASON.set(Some("input"));
        assert_eq!(take_reason(), "input");
        assert_eq!(take_reason(), "recording");
    }
}

pub mod v6 {
    use std::sync::{OnceLock, atomic::AtomicU64};

    switches! {
        reclaim = "VINT_V6_RECLAIM",
        publication = "VINT_V6_PUBLICATION",
        indexed = "VINT_V6_INDEXED",
        geometry = "VINT_V6_GEOMETRY",
        probes = "VINT_V6_PROBES",
        gathers = "VINT_V6_GATHERS",
        opaque = "VINT_V6_OPAQUE",
        glass = "VINT_V6_GLASS",
        resolve = "VINT_V6_RESOLVE",
        predictive = "VINT_V6_PREDICTIVE",
        classification = "VINT_V6_CLASSIFICATION",
        producers = "VINT_V6_PRODUCERS",
    }
    counters! {
        GEOMETRY_HITS, INDEXED_HITS, PROBE_HITS, GATHER_HITS, OPAQUE_HITS, GLASS_HITS, RESOLVE_HITS,
        PREDICTED, PREDICTED_HITS, PREDICTED_MISSES, RETIRED_BATCHES, INLINE_BATCHES, SWEEP_PAGES,
        REMAKES_SAVED, WAITING_BATCHES, PREPARED, LISTS, RECORD_US, CLOSED_US, RECORD_SPREAD_US,
        READY_IDLE, IDLE_PREP_US, DESCRIPTOR_US, GEOMETRY_US,
    }

    use std::sync::atomic::Ordering::Relaxed;
    use std::time::Instant;

    #[derive(Default)]
    pub(crate) struct Recording {
        start: AtomicU64,
        close: AtomicU64,
    }

    pub(crate) fn now() -> u64 {
        static CLOCK: OnceLock<Instant> = OnceLock::new();
        CLOCK.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
    }

    impl Recording {
        pub(crate) fn new(open: bool) -> Self {
            let r = Self::default();
            if open {
                r.begin();
            }
            r
        }
        pub(crate) fn bounds(&self) -> (u64,u64) {
            (self.start.load(Relaxed),self.close.load(Relaxed))
        }
        pub(crate) fn begin(&self) {
            if producers() || super::v9::profile() {
                self.close.store(0, Relaxed);
                self.start.store(
                    if crate::play_profile::active() {
                        now()
                    } else {
                        0
                    },
                    Relaxed,
                );
            }
        }
        pub(crate) fn end(&self) {
            if (producers() || super::v9::profile()) && self.start.load(Relaxed) != 0 {
                self.close.store(now(), Relaxed);
            }
        }
    }

    fn timings(start: u64, close: u64, sent: u64) -> Option<(u64, u64)> {
        (start != 0 && close >= start && sent >= close).then(|| (close - start, sent - close))
    }

    pub(crate) fn submit<'a>(lists: impl Iterator<Item = &'a Recording>, began: Instant, idle: bool) {
        let sent = now();
        let (mut shortest, mut longest, mut count, mut record, mut closed) = (u64::MAX, 0, 0, 0, 0);
        for list in lists {
            if let Some((r, c)) = timings(list.start.load(Relaxed), list.close.swap(0, Relaxed), sent) {
                shortest = shortest.min(r);
                longest = longest.max(r);
                count += 1;
                record += r;
                closed += c;
            }
        }
        LISTS.fetch_add(count, Relaxed);
        RECORD_US.fetch_add(record, Relaxed);
        CLOSED_US.fetch_add(closed, Relaxed);
        RECORD_SPREAD_US.fetch_add(longest.saturating_sub(shortest), Relaxed);
        if idle {
            READY_IDLE.fetch_add(count, Relaxed);
            IDLE_PREP_US.fetch_add(began.elapsed().as_micros() as u64, Relaxed);
        }
    }

    #[test]
    fn runtime_v6_recording_boundaries() {
        assert_eq!(timings(10, 25, 29), Some((15, 4)));
        assert_eq!(timings(0, 25, 29), None);
        assert_eq!(timings(10, 0, 29), None);
    }
}

pub mod v7 {
    switches! {
        submission = "VINT_V7_SUBMISSION",
        landing = "VINT_V7_LANDING",
        slots = "VINT_V7_SLOTS",
        indexed = "VINT_V7_INDEXED",
        predictive = "VINT_V7_PREDICTIVE",
        geometry = "VINT_V7_GEOMETRY",
        probes = "VINT_V7_PROBES",
        gathers = "VINT_V7_GATHERS",
        opaque = "VINT_V7_OPAQUE",
        glass = "VINT_V7_GLASS",
        resolve = "VINT_V7_RESOLVE",
        attribution = "VINT_V7_ATTRIBUTION",
    }
    counters! {
        GEOMETRY_HITS, PROBE_HITS, GATHER_HITS, OPAQUE_HITS, GLASS_HITS, RESOLVE_HITS, LAND_JOBS,
        LAND_US, VISIBLE_US, SLOT_BATCHES, SLOT_CLEAN_US, SLOT_RETURN_US, SLOT_TAKE_US, INDEXED_HITS,
        DEMANDS, PREDICTED, READY, PROMOTED, REPEATS, PREFIXES, RELEASED, PREPLANNED, MERGED,
        GATE_WAKES, LAND_SPLITS, VISIBLE_JOBS, SLOT_COUNT,
    }
}

pub mod v8 {
    use std::sync::atomic::AtomicU64;

    switches! {
        consolidate = "VINT_V8_CONSOLIDATE",
        bursts = "VINT_V8_BURSTS",
        detile = "VINT_V8_DETILE",
        submission = "VINT_V8_SUBMISSION",
        cleanup = "VINT_V8_CLEANUP" unless super::v9::consolidate,
        geometry = "VINT_V8_GEOMETRY",
        local = "VINT_V8_LOCAL",
        classified = "VINT_V8_CLASSIFIED",
        materials = "VINT_V8_MATERIALS",
        spatial = "VINT_V8_SPATIAL",
        glass = "VINT_V8_GLASS",
        checker = "VINT_V8_CHECKER",
        structures = "VINT_V8_STRUCTURES" unless super::v9::consolidate,
        profile = "VINT_V8_PROFILE",
    }
    counters! {
        GEOMETRY_HITS, LOCAL_HITS, CLASSIFIED_HITS, MATERIALS_HITS, SPATIAL_HITS, GLASS_HITS,
        CHECKER_HITS, STRUCTURE_HITS, STRUCTURE_MISSES, CLEANUP_HITS, CLEANUP_MISSES, BURST_URGENT,
        BURST_DEFERRED, DETILE_JOBS, DETILE_BYTES, DETILE_US, AGE_US, READY_GROUPS, READY_LISTS,
        WAIT_READ_US, WAIT_LIMIT_US, WAIT_OTHER_US, IDLE_READY_US, IDLE_EMPTY_US, CLOSE_PLANS,
        STEPS_SKIPPED, SUBMIT_US, AGE_SAMPLES, DETILE_STOLEN, DETILE_INLINE,
    }

    use std::sync::atomic::Ordering::Relaxed;
    pub fn gpu_idle() -> bool {
        super::v5::STARVED.load(Relaxed)
    }

    pub(crate) static WAITERS: AtomicU64 = AtomicU64::new(0);
    pub(crate) static READY_NOW: AtomicU64 = AtomicU64::new(0);
    pub(crate) struct Ready(u64);
    impl Ready {
        pub(crate) fn begin(n: usize) -> Self {
            let n = if (profile() || super::v9::profile()) && crate::play_profile::active() {
                n as u64
            } else {
                0
            };
            if n != 0 {
                READY_NOW.fetch_add(n, Relaxed);
                READY_LISTS.fetch_add(n, Relaxed);
                READY_GROUPS.fetch_add(1, Relaxed);
            }
            Self(n)
        }
    }
    impl Drop for Ready {
        fn drop(&mut self) {
            if self.0 != 0 {
                READY_NOW.fetch_sub(self.0, Relaxed);
            }
        }
    }

    pub(crate) fn observed_idle(idle_us: u64, busy_us: u64, ready: u64, waiting: u64) {
        if !(profile() || super::v9::profile()) || !crate::play_profile::active() {
            return;
        }
        let counter = if ready == 0 {
            &IDLE_EMPTY_US
        } else {
            &IDLE_READY_US
        };
        counter.fetch_add(idle_us, Relaxed);
        if idle_us >= 1000 {
            crate::play_profile::gpu_gap(idle_us, busy_us.min(idle_us), ready, waiting);
        }
    }
}

pub mod v9 {
    switches! {
        consolidate = "VINT_V9_CONSOLIDATE",
        submission = "VINT_V9_SUBMISSION",
        bursts = "VINT_V9_BURSTS",
        landing = "VINT_V9_LANDING",
        geometry = "VINT_V9_GEOMETRY",
        local = "VINT_V9_LOCAL",
        classified = "VINT_V9_CLASSIFIED",
        materials = "VINT_V9_MATERIALS",
        spatial = "VINT_V9_SPATIAL",
        glass = "VINT_V9_GLASS",
        checker = "VINT_V9_CHECKER",
        shadows = "VINT_V9_SHADOWS",
        barriers = "VINT_V9_BARRIERS",
        profile = "VINT_V9_PROFILE",
    }
    counters! {
        URGENT, THROTTLED, LAND_JOBS, LAND_BYTES, LAND_US, LAND_INLINE, BARRIERS_SAVED, GEOMETRY_REUSED,
        GEOMETRY_MISSES, BLOCKS_SKIPPED, RUNS_SKIPPED,
    }

    use super::v6::now;

    // Times are offsets on one monotonic clock. A group can contain overlapping
    // recordings. Report their envelope, never their sum as time on the critical path.
    pub(crate) struct Group {
        pub session: u64,
        pub token: u64,
        pub lists: usize,
        pub times: [u64; 8],
    }

    impl Group {
        pub fn begin(lists: usize, bounds: impl Iterator<Item = (u64, u64)>) -> Option<Box<Self>> {
            if !profile() {
                return None;
            }
            let session = crate::play_profile::session();
            if session == 0 {
                return None;
            }
            let requested = now();
            let mut times = [0; 8];
            times[2] = requested;
            for (start, close) in bounds {
                if start != 0 && close >= start && close <= requested {
                    if times[0] == 0 || start < times[0] {
                        times[0] = start;
                    }
                    times[1] = times[1].max(close);
                }
            }
            Some(Box::new(Self {
                session,
                token: crate::frame::current(),
                lists,
                times,
            }))
        }
        pub fn stamp(group: &mut Option<Box<Self>>, i: usize) {
            if let Some(g) = group {
                g.times[i] = now();
            }
        }
    }
}
