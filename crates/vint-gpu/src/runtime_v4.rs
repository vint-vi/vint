//! Independent startup experiments. Keep the recorded switch set stable across a capture.
use std::sync::{OnceLock, atomic::AtomicU64};

pub(crate) fn switches() -> &'static [&'static str] {
    static SWITCHES: OnceLock<Vec<&'static str>> = OnceLock::new();
    SWITCHES.get_or_init(|| {
        [
            ("geometry", geometry()),
            ("submission", submission()),
            ("lighting", lighting()),
            ("textures", textures()),
            ("streaming", streaming()),
            ("profile", profile()),
        ]
        .into_iter()
        .filter_map(|(name, on)| on.then_some(name))
        .collect()
    })
}

macro_rules! option {
    ($name:ident, $variable:literal) => {
        pub fn $name() -> bool {
            static ON: OnceLock<bool> = OnceLock::new();
            *ON.get_or_init(|| std::env::var($variable).as_deref() == Ok("1"))
        }
    };
}
option!(geometry, "VINT_V4_GEOMETRY");
option!(submission, "VINT_V4_SUBMISSION");
option!(lighting, "VINT_V4_LIGHTING");
option!(textures, "VINT_V4_TEXTURES");
option!(streaming, "VINT_V4_STREAMING");
option!(profile, "VINT_V4_PROFILE");

pub static GEOMETRY_SAVED: AtomicU64 = AtomicU64::new(0);
pub static LIGHTING_SAVED: AtomicU64 = AtomicU64::new(0);
pub static RT_DECODE_SAVED: AtomicU64 = AtomicU64::new(0);
pub static TEXTURE_SAVED: AtomicU64 = AtomicU64::new(0);
pub static EARLY_PREFIX: AtomicU64 = AtomicU64::new(0);
pub static PREFIX_LISTS: AtomicU64 = AtomicU64::new(0);
pub static WINDOW_WAIT_US: AtomicU64 = AtomicU64::new(0);
pub static STREAM_RELAXED: AtomicU64 = AtomicU64::new(0);
pub static STREAM_URGENT: AtomicU64 = AtomicU64::new(0);
pub static GPU_SAMPLED: AtomicU64 = AtomicU64::new(0);
pub static GPU_TRUNCATED: AtomicU64 = AtomicU64::new(0);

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
    if !profile() && !crate::runtime_v5::detail() && !(crate::runtime_v7::attribution() || (crate::runtime_v8::profile() || crate::runtime_v9::profile())) {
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
    if crate::runtime_v7::attribution() || (crate::runtime_v8::profile() || crate::runtime_v9::profile()) {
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
    if crate::runtime_v6::classification() {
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
        if has(&["fsr", "nis sharpening"]) {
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
