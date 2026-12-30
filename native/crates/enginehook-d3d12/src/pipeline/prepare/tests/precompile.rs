//! The boot precompile: refusals by name, the marker and its invalidation,
//! and (on the title's files) translation into the store racing the create's
//! own lookup.

use std::borrow::Cow;
use std::path::Path;

use super::*;
use crate::pipeline::prepare::disk;
use crate::pipeline::stage::stages;

fn store(dir: &Path) -> StageStore {
    disk::open_shaders(dir).expect("the shader store opens")
}

/// A whole `DXBC` container with one `STAT` part and no program.
fn programless() -> Vec<u8> {
    let mut out = vec![0u8; 0x24];
    out[0..4].copy_from_slice(b"DXBC");
    out[0x1C..0x20].copy_from_slice(&1u32.to_le_bytes());
    out[0x20..0x24].copy_from_slice(&0x24u32.to_le_bytes());
    out.extend_from_slice(b"STAT");
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    let total = out.len() as u32;
    out[0x18..0x1C].copy_from_slice(&total.to_le_bytes());
    out
}

fn unwatched() -> Watch<'static> {
    Watch { cancel: &NEVER, progress: &|_, _, _| {} }
}

fn hint(item: &Option<Vec<u8>>) -> usize {
    item.as_ref().map_or(0, Vec::len)
}

fn borrowed(item: &Option<Vec<u8>>) -> Option<Cow<'_, [u8]>> {
    item.as_deref().map(Cow::Borrowed)
}

#[test]
fn refusals_are_counted_by_name_and_never_stop_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let items = vec![
        Some(vec![0u8, 1, 2, 3, 4, 5, 6, 7]),
        Some(programless()),
        Some(vec![0u8, 1, 2, 3, 4, 5, 6, 7]),
        None,
    ];
    let report = precompile_into(&cache, "stamp-a", &items, hint, borrowed, 3).expect("refusals are not errors");
    assert_eq!(report.containers, 4);
    assert_eq!(report.distinct, 3, "the duplicate is translated once");
    assert_eq!(report.translated, 0);
    assert_eq!(report.refused.get("shader-read-container"), Some(&2), "bytes that are no container, and one without a program");
    assert_eq!(report.refused.get(PRECOMPILE_UNPACK), Some(&1));
    assert_eq!(report.refused.values().sum::<usize>(), 3);
    assert_eq!(cache.len(), 2, "only the two refusals are stored (as refusal entries), never a stage");
    assert_eq!(report.present_refused, 0);
    assert!(complete(&cache, "stamp-a"));
}

#[test]
fn another_stamp_or_another_translator_build_runs_again() {
    let dir = tempfile::tempdir().unwrap();
    {
        let cache = StageStore::open(dir.path(), 1).unwrap();
        precompile_into(&cache, "image-1", &[Some(programless())], hint, borrowed, 1).unwrap();
        assert!(complete(&cache, "image-1"));
        assert!(!complete(&cache, "image-2"), "another image is another stamp");
    }
    // Same build: the marker survives a reopen.
    {
        let cache = StageStore::open(dir.path(), 1).unwrap();
        assert!(complete(&cache, "image-1"));
    }
    // A new translator build has its own store, without a marker.
    {
        let cache = StageStore::open(dir.path(), 2).unwrap();
        assert!(!complete(&cache, "image-1"));
        assert!(cache.is_empty());
    }
    // Back to the first one: its marker and stages are there, nothing runs.
    let cache = StageStore::open(dir.path(), 1).unwrap();
    assert!(complete(&cache, "image-1"));
    assert!(!cache.is_empty());
}

#[test]
fn a_cut_short_run_leaves_no_marker() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    assert!(!complete(&cache, "s"), "no marker before a complete run");
    let empty: [Option<Vec<u8>>; 0] = [];
    let report = precompile_into(&cache, "s", &empty, hint, borrowed, 2).unwrap();
    assert_eq!(report, PrecompileReport { workers: 2, elapsed: report.elapsed, ..PrecompileReport::default() });
    assert!(complete(&cache, "s"));
}

/// Found by the build script (`enginehook-cache/build_workspace.rs`).
const TITLE_DIR: &str = env!("TITLE_TEST_DIR");

/// Every whole `DXBC` container in `image`.
fn dxbc(image: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = memchr_dxbc(&image[at..]) {
        let start = at + found;
        let size = image.get(start + 0x18..start + 0x1C).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
        if size >= 0x20 && start + size <= image.len() && crate::dxbc::Container::parse(&image[start..start + size]).is_some() {
            out.push(image[start..start + size].to_vec());
            at = start + size;
        } else {
            at = start + 4;
        }
    }
    out
}

fn memchr_dxbc(hay: &[u8]) -> Option<usize> {
    hay.windows(4).position(|w| w == b"DXBC")
}

/// The title's own containers (the exe's built-in programs and the BVH
/// builder's, which read memory by raw address). A machine without the
/// title's files fails the test, never skips it.
fn title_containers() -> Vec<Option<Vec<u8>>> {
    let mut out = Vec::new();
    for file in ["game_scarlett_master.exe", "XboxBvhBuilder.dll"] {
        let path = Path::new(TITLE_DIR).join(file);
        let image = std::fs::read(&path).unwrap_or_else(|e| panic!("the title's files: {}: {e}", path.display()));
        out.extend(dxbc(&image).into_iter().map(Some));
    }
    out
}

#[test]
fn title_programs_are_stored_and_a_racing_create_answers_the_same_stage() {
    let items = title_containers();
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let containers: Vec<&[u8]> = items.iter().flatten().map(Vec::as_slice).collect();
    // The create's own lookup races the workers on the same store.
    let (report, created) = std::thread::scope(|scope| {
        let pre = scope.spawn(|| precompile_into(&cache, "title", &items, hint, borrowed, 4).unwrap());
        let created: Vec<_> = std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn_scoped(scope, || containers.iter().map(|c| stages::host_stage_in(Some(&cache), c).ok()).collect())
            .unwrap()
            .join()
            .unwrap();
        (pre.join().unwrap(), created)
    });
    println!("{report:?}");
    assert!(report.translated + report.present > 0, "title programs are translated");
    assert!(
        report.refused.get("shader-read-container").is_some_and(|&n| n > 0),
        "the builder's own console programs are recorded by name, not fatal"
    );
    cache.flush().unwrap();
    // Every stage the create built is the stage the store now answers.
    for (container, created) in containers.iter().zip(&created) {
        let key = stage_key::stage_key(container, PixelForm::PLAIN);
        let stored = stages::load(&cache, &key);
        match created {
            Some(stage) => assert_eq!(stored.as_ref(), Some(stage), "one key, one stage"),
            None => assert!(stored.is_none(), "a refused program is never stored"),
        }
    }
    // A later boot: everything is present, nothing is emitted again.
    let again = precompile_into(&cache, "title", &items, hint, borrowed, 4).unwrap();
    assert_eq!(again.translated, 0);
    assert_eq!(again.present, report.translated + report.present);
    assert_eq!(again.refused, report.refused);
    assert_eq!(again.present_refused, report.refused.values().sum::<usize>(), "stored refusals are not translated again");
}

#[test]
fn a_stored_refusal_is_present_refused_and_the_create_stops_with_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let items = vec![Some(vec![0u8, 1, 2, 3, 4, 5, 6, 7]), Some(programless())];
    let first = precompile_into(&cache, "s", &items, hint, borrowed, 2).unwrap();
    assert_eq!(first.present_refused, 0);
    assert_eq!(first.refused.values().sum::<usize>(), 2);
    let again = precompile_into(&cache, "s", &items, hint, borrowed, 2).unwrap();
    assert_eq!(again.present_refused, 2, "counted present-refused without translating");
    assert_eq!(again.translated, 0);
    assert_eq!(again.refused, first.refused, "same names");
    // The create's path on the same key: the same named refusal, never a stage.
    for item in items.iter().flatten() {
        let error = stages::host_stage_in(Some(&cache), item).expect_err("a stored refusal is never a stage");
        let fresh = translator::translate(item, TranslatorForm::Plain).expect_err("the translator refuses it");
        assert_eq!(error, fresh);
    }
}

#[test]
fn the_biggest_containers_go_first() {
    let sizes = [3usize, 9, 1, 9, 5];
    assert_eq!(biggest_first(&sizes, |s| *s), vec![1, 3, 4, 0, 2]);
}

#[test]
fn a_full_sampler_table_is_never_stored_as_the_programs_refusal() {
    let of = |name| persistent(&Stopped { name, why: String::new() });
    assert!(!of(crate::descriptor::immediate::slots::IMMEDIATE_SAMPLERS_FULL));
    assert!(of("shader-read-container") && of(NEEDS_LINK));
}

#[test]
fn a_run_reports_each_pass_and_its_total() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let items = vec![Some(programless()), None, Some(programless())];
    let seen = Mutex::new(Vec::new());
    let progress = |pass: Pass, done: u64, total: u64| seen.lock().unwrap().push((pass, done, total));
    let never = std::sync::atomic::AtomicBool::new(false);
    let watch = Watch { cancel: &never, progress: &progress };
    precompile_with_forms(&cache, "watched", &items, hint, borrowed, 2, &[], &HashSet::new(), &[], watch).unwrap();
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen[0], (Pass::Containers, 0, 3));
    assert!(seen.contains(&(Pass::Containers, 3, 3)), "refused and unpacked-to-nothing items settle too");
}

#[test]
fn a_cancelled_run_keeps_what_it_stored_writes_no_marker_and_the_next_one_continues() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let items = vec![Some(programless()), None];
    let cancel = std::sync::atomic::AtomicBool::new(false);
    // The window closes after the first shader (one worker: the biggest goes
    // first, so the program's refusal is stored and the rest is not reached).
    let progress = |_: Pass, done: u64, _: u64| {
        if done == 1 {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    let watch = Watch { cancel: &cancel, progress: &progress };
    let ended = precompile_with_forms(&cache, "s", &items, hint, borrowed, 1, &[], &HashSet::new(), &[], watch);
    assert!(matches!(ended, Err(Error::Unsupported { shape: PRECOMPILE_CANCELLED, .. })));
    assert!(!complete(&cache, "s"), "no marker");
    let again = precompile_into(&cache, "s", &items, hint, borrowed, 1).unwrap();
    assert_eq!(again.present_refused, 1, "the first shader's answer was kept");
    assert!(complete(&cache, "s"));
}

#[test]
fn a_listed_mesh_create_is_built_from_the_listed_containers_or_counted() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let not_dxbc = vec![0u8, 1, 2, 3, 4, 5, 6, 7];
    let listed = stage_key::stage_key(&not_dxbc, PixelForm::PLAIN);
    let unlisted = [9u8; 32];
    let items = vec![Some(not_dxbc)];
    let meshes = [
        // Both containers listed: the create's own stage build runs and
        // answers its refusal for a container that is not DXBC.
        MeshSource { mesh: listed, pixel: None, form: [false, false], mask_early: false, limit: false },
        // A source the listing never met: counted, nothing built.
        MeshSource { mesh: listed, pixel: Some(unlisted), form: [false, false], mask_early: false, limit: false },
        MeshSource { mesh: unlisted, pixel: None, form: [false, true], mask_early: false, limit: false },
    ];
    let report = precompile_with_meshes(&cache, "meshes", &items, hint, borrowed, 2, &meshes).unwrap();
    assert_eq!(report.meshes, 0);
    assert_eq!(report.meshes_missing, 2);
    assert_eq!(report.refused.values().sum::<usize>(), 2, "the container's refusal and the mesh build's");
}

#[test]
fn a_mesh_build_without_its_containers_is_missing_and_runs_no_emit() {
    let items: Vec<Option<Vec<u8>>> = vec![None];
    let found = std::collections::HashMap::from([([1u8; 32], 0usize)]);
    let mesh = MeshSource { mesh: [2; 32], pixel: None, form: [false, false], mask_early: false, limit: false };
    assert_eq!(build_mesh(&mesh, &found, &items, &borrowed), MeshOutcome::Missing);
    // A listed key whose item does not unpack is missing too.
    let mesh = MeshSource { mesh: [1; 32], pixel: None, form: [false, false], mask_early: false, limit: false };
    assert_eq!(build_mesh(&mesh, &found, &items, &borrowed), MeshOutcome::Missing);
    assert_eq!(wanted_sources(&[MeshSource { mesh: [1; 32], pixel: Some([3; 32]), form: [true, true], mask_early: false, limit: false }]).len(), 2);
}

#[test]
fn a_listed_pixel_form_is_stored_from_its_container_and_an_unmade_key_is_counted() {
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let container = programless();
    let default = stage_key::stage_key(&container, PixelForm::PLAIN);
    let forced = stage_key::stage_key(&container, forms::FORCED);
    let masked = stage_key::stage_key(&container, forms::masked(Some(5), false));
    assert!(default != forced && default != masked && forced != masked, "each form is a key of its own");
    let early = stage_key::stage_key(&container, forms::masked(Some(5), true));
    assert!(![default, forced, masked].contains(&early));
    let unmade = [9u8; 32];
    let listed: HashSet<StageKey> = [default, forced, masked, early, unmade].into_iter().collect();
    let items = vec![Some(container)];
    let report = precompile_with_forms(&cache, "forms", &items, hint, borrowed, 2, &[], &listed, &[], unwatched()).unwrap();
    assert_eq!((report.forms, report.forms_missing), (3, 1));
    for key in [default, forced, masked, early] {
        assert!(cache.holds(&key), "the stage or its refusal is stored under every form's key");
    }
    assert!(!cache.holds(&unmade));
    // Nothing is pending twice: a second pass over the held keys builds nothing.
    let again = forms::run_into(&cache, &[default, forced, masked].into_iter().collect(), &[], &items, &borrowed, 2, unwatched()).unwrap();
    assert_eq!(again, FormsReport::default());
}

#[test]
fn the_derivation_derives_what_needs_no_container_and_counts_the_rest_missing() {
    use crate::pipeline::prepare::precreate::derive;
    use crate::pipeline::prepare::precreate::list::{Graphics, Mesh, MeshSource, Record};
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let state = crate::pipeline::make::mesh_stream::MeshState {
        blend: Default::default(),
        sample_mask: !0,
        rasterizer: Default::default(),
        depth: Default::default(),
        depth_bounds: false,
        num_render_targets: 0,
        rtv_formats: Default::default(),
        dsv_format: Default::default(),
        sample_desc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        topology: Default::default(),
        node_mask: 0,
        flags: Default::default(),
    };
    // A depth-only graphics pass: its variant needs no container.
    let depth = Graphics {
        name: 1,
        root: 2,
        vs: Some([1; 32]),
        ps: None,
        gs: None,
        rect_list: false,
        masked: false,
        mask_early: false,
        bounds: false,
        blend: Default::default(),
        sample_mask: !0,
        rasterizer: Default::default(),
        depth: Default::default(),
        input_layout: Vec::new(),
        strip_cut: Default::default(),
        topology: Default::default(),
        num_render_targets: 0,
        rtv_formats: Default::default(),
        dsv_format: Default::default(),
        sample_desc: state.sample_desc,
        node_mask: 0,
        flags: Default::default(),
    };
    // A mesh base whose console mesh is among no listed container.
    let mesh = Mesh {
        name: 3,
        root: 2,
        ms: [4; 32],
        ps: None,
        state,
        source: Some(MeshSource { mesh: [6; 32], pixel: None, form: [false, false], mask_early: false, limit: false }),
    };
    let records = [Record::Graphics(Box::new(depth.clone())), Record::Mesh(Box::new(mesh))];
    let empty: [Option<Vec<u8>>; 0] = [];
    let bases = derive::bases(&records);
    let progress = Progress::new(unwatched());
    let shared = Shared {
        store: &cache,
        order: &[],
        next: AtomicUsize::new(0),
        seen: Mutex::new(HashSet::new()),
        tally: Mutex::new(PrecompileReport::default()),
        progress: &progress,
        wanted: HashSet::new(),
        found: Mutex::new(HashMap::new()),
    };
    let (derived, report) = shared.derive_bases(&bases, &empty, &borrowed, 2);
    assert_eq!((report.bases, report.derived, report.missing, report.refused), (2, 1, 1, 0));
    assert!(!derived.complete, "a missing container leaves the derivation to run again");
    match &derived.records[..] {
        [Record::Graphics(g)] => assert!(g.masked && g.ps.is_none() && g.vs == depth.vs),
        other => panic!("not the depth pass's variant: {other:?}"),
    }
}

/// [`programless`] with `tag` in it: a program of its own key.
fn tagged(tag: u32) -> Vec<u8> {
    let mut out = programless();
    let at = out.len() - 4;
    out[at..].copy_from_slice(&tag.to_le_bytes());
    out
}

/// Every pass of the precompile: after a translation that panicked, the next
/// program runs on another thread, and the panicking one is not tried again
/// by that pass.
#[test]
fn after_a_translator_panic_the_next_program_runs_on_a_new_thread() {
    use crate::pipeline::stage::emit_panic::{PANICKED_SHAPE, injected};
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let programs: Vec<Vec<u8>> = (0..4).map(|n| tagged(0x5AFE_0000 + n)).collect();
    let plain: Vec<StageKey> = programs.iter().map(|p| stage_key::stage_key(p, PixelForm::PLAIN)).collect();
    let forced: Vec<StageKey> = programs.iter().map(|p| stage_key::stage_key(p, forms::FORCED)).collect();
    for keys in [&plain, &forced] {
        for (n, key) in keys.iter().enumerate() {
            injected::watch(*key, n == 1);
        }
    }
    let items: Vec<Option<Vec<u8>>> = programs.into_iter().map(Some).collect();
    let listed: HashSet<StageKey> = forced.iter().copied().collect();
    let report = precompile_with_forms(&cache, "panic", &items, hint, borrowed, 1, &[], &listed, &[], unwatched()).unwrap();
    // Counted once in the container pass; the forms pass counts what it built.
    assert_eq!(report.refused.get(PANICKED_SHAPE), Some(&1));
    assert_eq!(report.refused.get(PRECOMPILE_PANIC), None, "not counted a second time by the restart");
    assert_eq!((report.distinct, report.forms), (4, 4));
    for keys in [&plain, &forced] {
        let ran: Vec<_> = keys.iter().map(|key| injected::threads(key)).collect();
        assert!(ran.iter().all(|threads| threads.len() == 1), "each program once: {ran:?}");
        assert_eq!(ran[0], ran[1], "one worker until the panic");
        assert_ne!(ran[1], ran[2], "a new thread after it");
        assert_eq!(ran[2], ran[3], "which goes on");
        // The programs after the panic have their answer in the store.
        for (n, key) in keys.iter().enumerate() {
            assert_eq!(cache.holds(key), n != 1, "program {n}");
        }
    }
}

/// The listed mesh builds go on on a new thread too.
#[test]
fn after_a_panic_in_a_mesh_build_the_next_mesh_runs_on_a_new_thread() {
    use crate::pipeline::stage::emit_panic::{PANICKED_SHAPE, injected};
    let programs: Vec<Vec<u8>> = (0..3).map(|n| tagged(0x5AFF_0000 + n)).collect();
    let keys: Vec<StageKey> = programs.iter().map(|p| stage_key::stage_key(p, PixelForm::PLAIN)).collect();
    let items: Vec<Option<Vec<u8>>> = programs.into_iter().map(Some).collect();
    let found: HashMap<StageKey, usize> = keys.iter().copied().zip(0..).collect();
    let meshes: Vec<MeshSource> = keys.iter().map(|&mesh| MeshSource { mesh, pixel: None, form: [false, false], mask_early: false, limit: false }).collect();
    injected::watch(keys[1], true);
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let progress = Progress::new(unwatched());
    let shared = forms::shared(&cache, &progress);
    *shared.found.lock().unwrap() = found;
    shared.build_meshes(&meshes, &items, &borrowed, 1);
    let tally = shared.tally.into_inner().unwrap();
    assert_eq!(tally.refused.values().sum::<usize>(), 3, "{:?}", tally.refused);
    assert!(tally.refused.get(PANICKED_SHAPE).is_none_or(|&n| n == 1), "{:?}", tally.refused);
    assert_eq!(tally.refused.get(PRECOMPILE_PANIC), None);
}

/// The sweeps that look for a listed key build nothing and settle nothing:
/// each container they look at is still progress for the stall watchdog.
#[test]
fn a_sweep_that_finds_nothing_is_progress() {
    use enginehook_contract::progress::snapshot;
    let dir = tempfile::tempdir().unwrap();
    let cache = store(dir.path());
    let items: Vec<Option<Vec<u8>>> = (0..50).map(|n| Some(tagged(0x5CA0_0000 + n))).collect();
    let progress = Progress::new(unwatched());
    let shared = forms::shared(&cache, &progress);
    let before = snapshot().get(Signal::Shader);
    let listed = stage_key::host_key(&[0xA5; 32]);
    let report = shared.build_forms(HashSet::from([listed]), &items, &borrowed, 2);
    assert_eq!((report.built, report.missing), (0, 1));
    // 66 forms, 50 containers each.
    assert!(snapshot().get(Signal::Shader) - before >= 66 * 50);
    // A key this process knows no source of is looked for in no container.
    assert_eq!(shared.build_forms(HashSet::from([[0xA6; 32]]), &items, &borrowed, 2).missing, 1);
}
