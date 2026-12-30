use super::*;

fn shape() -> Shape<'static> {
    Shape { kind: "test", bytes: [1, 2, 0], stages: Stages::Keys([None; 3]), form: None }
}

#[test]
fn a_compile_is_listed_while_it_runs() {
    let name = crate::pipeline::make::driver_key::KeyHasher::new(b"test").finish();
    let guard = Compile::title(&name, shape());
    // The counter is process-wide and other tests' compiles come and go: only
    // this compile's own presence is certain while its guard lives.
    assert!(backlog().0 >= 1, "the compile in flight is counted");
    let mut out = String::new();
    render("  ", &mut out);
    assert!(out.starts_with("  pipeline-compile-backlog in_flight="), "{out}");
    drop(guard);
    assert_eq!(pending_count(), 0);
}

#[test]
fn a_walk_compile_is_listed_and_takes_no_place() {
    let name = crate::pipeline::make::driver_key::KeyHasher::new(b"walk").finish();
    let guard = Compile::walk(&name, shape());
    assert!(backlog().0 >= 1 && guard._place.is_none());
    drop(guard);
    assert!(Compile::title(&name, shape())._place.is_some());
}

#[test]
fn a_create_counts_only_once_it_is_long() {
    // Stamps are read against a chosen "now": no sleeping.
    let name = crate::pipeline::make::driver_key::KeyHasher::new(b"long").finish();
    let create = Compile::title(&name, shape());
    let start = STARTED[create.slot.expect("a free slot")].load(Relaxed);
    assert_eq!(start & APART, 0);
    let (title, _, oldest) = running_long_at(start + LONG_MS);
    assert!(title >= 1 && oldest >= LONG_MS, "past the threshold it is a compile");
}

#[test]
fn a_walk_create_is_counted_apart() {
    let name = crate::pipeline::make::driver_key::KeyHasher::new(b"apart").finish();
    let create = Compile::walk(&name, shape());
    let stamp = STARTED[create.slot.expect("a free slot")].load(Relaxed);
    assert_ne!(stamp & APART, 0);
    let (_, apart, _) = running_long_at((stamp & !APART) + LONG_MS);
    assert!(apart >= 1);
    let (_, oldest) = backlog();
    assert!(oldest < 1 << 40, "the mark is no part of the age: {oldest}");
}

#[test]
fn the_stall_note_names_the_backlog_on_one_field() {
    let name = crate::pipeline::make::driver_key::KeyHasher::new(b"note").finish();
    let guard = Compile::walk(&name, shape());
    let mut out = String::new();
    stall_note(&mut out);
    assert!(out.starts_with("pso in_flight="), "{out}");
    assert!(out.contains("oldest_ms=") && out.contains("title_long=") && out.contains("other_long="), "{out}");
    assert!(!out.contains('\t') && !out.contains('\n'), "one tsv field: {out}");
    drop(guard);
}

#[test]
fn a_boot_that_compiles_every_pipeline_again_writes_a_few_lines() {
    let written: Vec<u64> = (1..=94_388).filter(|nth| worth_a_line(*nth)).collect();
    assert_eq!(written[..10], [1, 2, 3, 4, 5, 6, 7, 8, 16, 32]);
    assert_eq!((written.len(), written.last()), (21, Some(&65_536)));
}

#[test]
fn a_refused_compile_names_those_beside_it_and_is_no_compile_done() {
    let named = |text: &[u8]| crate::pipeline::make::driver_key::KeyHasher::new(text).finish();
    let (own, other) = (named(b"refused"), named(b"beside"));
    let beside = Compile::walk(&other, Shape { bytes: [70_000, 7, 0], ..shape() });
    let compile = Compile::walk(&own, shape());
    let before = REFUSED.load(Relaxed);
    let answer = compile.create(|| -> windows::core::Result<()> { Err(windows::Win32::Foundation::E_OUTOFMEMORY.into()) });
    assert_eq!(answer.unwrap_err().code(), windows::Win32::Foundation::E_OUTOFMEMORY);
    assert!(compile.refused.get() && REFUSED.load(Relaxed) > before);
    let list = others(compile.slot);
    let digits = other.to_string();
    // Another test's compiles may be listed too.
    assert!(list.split(',').any(|one| one.starts_with(&format!("{}:70007:", &digits[..16]))), "{list} without {digits}");
    assert!(!list.contains(&own.to_string()[..16]), "{list}");
    assert!(compile.create(|| Ok(7)).is_ok_and(|seven| seven == 7));
    drop(beside);
}

#[test]
fn a_slow_compile_names_its_stages_and_its_form() {
    let stage = |stage, bytes, container| ShaderBytecode { stage, bytes, container };
    let plan = [
        stage(crate::pipeline::ShaderStage::Vertex, b"a".as_slice(), ShaderContainer::Console),
        stage(crate::pipeline::ShaderStage::Pixel, b"b".as_slice(), ShaderContainer::HostDxil),
    ];
    // FNV-1a 64 of "a", from the function's published test vectors.
    assert_eq!(stages_text(Stages::Plan(&plan)), "Vertex:af63dc4c8601ec8c+Pixel:ours");
    let key: StageKey = std::array::from_fn(|i| i as u8);
    assert_eq!(stages_text(Stages::Keys([Some(&key), None, None])), "front-key:0001020304050607");
    let form = |masked, limited| form_name(Some(PixelForm { quad_mask: masked, mesh_limit: limited, ..PixelForm::default() }.into()));
    assert_eq!([form(false, false), form(true, false), form(false, true), form(true, true)], ["base", "masked", "limited", "limited masked"]);
}

#[test]
fn only_what_the_driver_compiled_counts() {
    let before = compiles_done();
    note_done(LONG);
    assert!(compiles_done() > before);
    // Other tests' compiles are far shorter than this one.
    note_done(Duration::from_secs(7_000));
    assert!(take_longest_compile_ms() >= 7_000_000);
}
