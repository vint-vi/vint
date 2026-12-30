//! Offline census of every shader set the title's effect databases declare,
//! through the graphics create's own steps up to the device call.
//!
//! Ignored: it reads the shipped `shaders.rpf` (and, when it is there, the
//! title image, whose own programs run against their own signatures), copied
//! by hand into [`FOLDER`] (git-ignored), and writes its tables beside them.
//! No device is made; the host facts are those of the build's flavour.
//!
//! One set per graphics pass (`enginehook-game/src/effect_db.rs`), with the root
//! signature of its first present program. The stream builder passes exactly that
//! signature and those programs.
//!
//! What each set runs: the stage translation of the create in the pixel
//! form its stage record names (force flag) and in the masked variant's
//! form (a mesh set in the limited form of both too), the binding check
//! against the derived signature, and for a vertex
//! set the rectangle-list stage. The list topology is a draw argument, not
//! data, so the rectangle stage is asked of every vertex set (an upper
//! bound). A mesh set runs the mesh create's stage build (probe, link,
//! re-emit). Compute programs run against every signature their own tree key
//! can answer. `shader-pairs-digests.tsv` has one line per stage and form with
//! the hash of its DXIL: two builds' files compare to the stages a change
//! touches. A program names its literal samplers by slots booked first come, so
//! the table of one run (`samplers.txt`) is kept and restored by the next.
//!
//! `cargo test --profile dev -p enginehook-d3d12 --lib pair_census -- --ignored --nocapture`
//! (`compute_census`: the compute part alone; the NVIDIA flavour: with `--features nvidia`)

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};


use super::super::make::root_layout::{
    ANY_STAGE, Binding, Class, RootLayout, check_layout, stage_bindings, visibility,
};
use super::super::*;

#[path = "../../../../../enginehook-game/src/effect_db.rs"]
mod effect_db;
#[allow(dead_code, reason = "each user takes a part")]
#[path = "../../../../examples/shared/root_blob.rs"]
mod root_blob;

const THREADS: usize = 6;
/// Where the archive is read from and the tables go.
const FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/pair-census");

/// The DXIL hash of every stage the census built (`shader-pairs-digests.tsv`).
static DIGESTS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn digest(form: PixelForm, sources: &[&[u8]], dxil: &[u8]) {
    let hash = |bytes: &[u8]| blake3::hash(bytes).to_hex()[..16].to_owned();
    let sources: Vec<_> = sources.iter().map(|s| hash(s)).collect();
    let line = format!("{}\t{}{}{}\t{}", sources.join("+"), u8::from(form.force_z_order), u8::from(form.quad_mask), u8::from(form.mesh_limit), hash(dxil));
    DIGESTS.lock().unwrap().insert(line);
}

/// One graphics set: its programs' containers by stage slot (list order).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Set {
    /// Container indices of lists 0 to 4.
    stages: [Option<u32>; 5],
    mesh: bool,
    /// The pixel program's force flag (stage record byte 13, bit 6).
    force: bool,
}

/// The containers, once each.
#[derive(Default)]
struct Pool {
    by_hash: HashMap<[u8; 32], u32>,
    bytes: Vec<Vec<u8>>,
    names: Vec<String>,
}

impl Pool {
    fn add(&mut self, p: &effect_db::Program<'_>) -> u32 {
        let bytes = match effect_db::inflated_size(p.code) {
            Some(_) => root_blob::unpack(p.code).expect("a packed program inflates"),
            None => p.code.to_vec(),
        };
        let hash = *blake3::hash(&bytes).as_bytes();
        *self.by_hash.entry(hash).or_insert_with(|| {
            self.bytes.push(bytes);
            self.names.push(p.name.clone());
            self.bytes.len() as u32 - 1
        })
    }
}

/// The host layout of a compact signature, as the console slot `0x80` builds it.
fn layout(blob: &[u8]) -> std::result::Result<RootLayout, String> {
    let decoded = root_blob::decode(blob).map_err(|e| format!("decode {e:?}"))?;
    let serialized = root_blob::serialize(&decoded).map_err(|e| shape(&e))?;
    let (derived, _, _) = derive_root_signature(&serialized).map_err(|e| shape(&e))?;
    let (host, _) = append_mask_param(&derived).map_err(|e| shape(&e))?;
    let (host, _) = append_mesh_limit_param(&host).map_err(|e| shape(&e))?;
    RootLayout::from_blob(&host).ok_or_else(|| "root-signature-layout".to_owned())
}

fn shape(error: &Error) -> String {
    match error {
        Error::Unsupported { shape, .. } => (*shape).to_owned(),
        other => other.name().to_owned(),
    }
}

const MESH_LIMIT: Binding = Binding {
    class: Class::Srv,
    space: enginehook_decompiler::engine::layout::ROOT_VIEW_SPACE,
    register: super::super::variant::mesh_limit_param::REGISTER,
};

/// The create's own check, its name with the first binding `layout` lacks.
fn unbound(layout: &RootLayout, visibility: u32, dxil: &[u8], key: &[u8]) -> Option<String> {
    let name = shape(&check_layout(layout, visibility, dxil, key).err()?);
    let lacks = stage_bindings(dxil).and_then(|(all, _)| all.into_iter().find(|b| !layout.covers(*b, visibility)));
    Some(lacks.map_or(name.clone(), |b| format!("{name} {:?} space {} register {}", b.class, b.space, b.register)))
}

/// The tree key of a compact signature (`u32` at `PRIV` byte 3).
fn tree_key(blob: &[u8]) -> u32 {
    u32::from_le_bytes(blob[1..5].try_into().expect("a header"))
}

const FORMS: [&str; 4] = ["plain", "masked", "limited", "limited-masked"];

/// One set translated in one form: the stages to check against a signature
/// (visibility, DXIL, stage key) and what was refused before any signature.
#[derive(Default)]
struct Built {
    stages: Vec<(u32, std::sync::Arc<[u8]>, Vec<u8>)>,
    refused: Vec<(&'static str, String)>,
    linked: bool,
}

fn vertex_set(set: &Set, pool: &Pool, form: PixelForm) -> Built {
    let kinds = [ShaderStage::Vertex, ShaderStage::Pixel, ShaderStage::Geometry, ShaderStage::Domain, ShaderStage::Hull];
    let mut built = Built::default();
    let mut dxil: [Option<std::sync::Arc<[u8]>>; 2] = [None, None];
    for (slot, kind) in kinds.into_iter().enumerate() {
        let Some(at) = set.stages[slot] else { continue };
        if matches!(kind, ShaderStage::Domain | ShaderStage::Hull) {
            built.refused.push(("translate", "shader-stage-unported".to_owned()));
            continue;
        }
        match super::super::stage::translate::translate_stage_keyed(kind, &pool.bytes[at as usize], form) {
            Ok((host, key)) => {
                digest(form, &[&pool.bytes[at as usize]], &host.dxil);
                built.stages.push((visibility(kind), host.dxil.clone(), key.to_vec()));
                if slot < 2 {
                    dxil[slot] = Some(host.dxil);
                }
            }
            Err(e) => built.refused.push(("translate", shape(&e))),
        }
    }
    // A title geometry stage has no rectangle list (`rect-list-with-geometry`).
    if set.stages[2].is_none()
        && let Some(vs) = &dxil[0]
        && (set.stages[1].is_none() || dxil[1].is_some())
        && let Err(e) = stage::translator::rectangle_list(vs, dxil[1].as_deref())
    {
        built.refused.push(("rect-list", format!("rect-list-stage-unported: {e}")));
    }
    built
}

fn mesh_set(set: &Set, pool: &Pool, form: PixelForm) -> Built {
    let mut out = Built::default();
    let console = |stage, at: u32| ShaderBytecode { stage, bytes: &pool.bytes[at as usize], container: ShaderContainer::Console };
    let mut stages = vec![console(ShaderStage::Mesh, set.stages[0].expect("a mesh program"))];
    stages.extend(set.stages[1].map(|at| console(ShaderStage::Pixel, at)));
    if set.stages[2].is_some() || set.stages[3].is_some() || set.stages[4].is_some() {
        out.refused.push(("mesh", "mesh-with-another-stage".to_owned()));
    }
    let ids = super::super::make::ids::Ids::of(&stages, form);
    match super::super::stage::translate::MeshStages::build(&stages, form, &ids) {
        Ok(built) => {
            out.linked = built.linked();
            for (kind, dxil) in [(ShaderStage::Mesh, Some(built.mesh())), (ShaderStage::Pixel, built.pixel())] {
                let Some(dxil) = dxil else { continue };
                let sources: Vec<_> = stages.iter().map(|s| s.bytes).chain((kind == ShaderStage::Pixel).then_some(&b"pixel"[..])).collect();
                digest(form, &sources, dxil);
                out.stages.push((visibility(kind), std::sync::Arc::from(&dxil[..]), Vec::new()));
            }
        }
        Err(e) => out.refused.push(("mesh", shape(&e))),
    }
    out
}

/// Elements of a container's `ISG1` input signature (`None` without the part).
fn inputs(container: &[u8]) -> Option<u32> {
    let parsed = Container::parse(container)?;
    let part = parsed.part(FourCC::ISG1)?;
    Some(u32::from_le_bytes(part.data.get(..4)?.try_into().ok()?))
}

/// Runs `f` over `0..n` on [`THREADS`] threads.
fn spread<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let (next, out) = (AtomicUsize::new(0), Mutex::new(Vec::with_capacity(n)));
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            // The emitter recurses on large programs.
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn_scoped(s, || {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= n {
                            break;
                        }
                        let answer = f(i);
                        out.lock().unwrap().push((i, answer));
                        if i % 2000 == 0 {
                            println!("  {i} / {n}");
                        }
                    }
                })
                .expect("a thread");
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort_by_key(|(i, _)| *i);
    out.into_iter().map(|(_, t)| t).collect()
}

/// Books the literal samplers of an earlier census, so that this one's
/// programs name the slots that one's did, in whatever order they run.
fn restore_samplers(out: &std::path::Path) {
    let Ok(text) = std::fs::read_to_string(out.join("samplers.txt")) else { return };
    let slots: Vec<(u32, [u32; 10])> = text
        .lines()
        .map(|line| {
            let mut words = line.split(' ').map(|w| u32::from_str_radix(w, 16).expect("a word"));
            (words.next().expect("a slot"), std::array::from_fn(|_| words.next().expect("ten words")))
        })
        .collect();
    assert_eq!(crate::descriptor::immediate::slots::restore(&slots).1, 0, "a sampler slot refused");
}

fn write_samplers(out: &std::path::Path) {
    let mut text = String::new();
    for (slot, words) in crate::descriptor::immediate::slots::snapshot().1 {
        let words: Vec<String> = words.iter().map(|w| format!("{w:x}")).collect();
        let _ = writeln!(text, "{slot:x} {}", words.join(" "));
    }
    std::fs::write(out.join("samplers.txt"), text).expect("samplers");
}

/// The census so far, in [`FOLDER`].
fn write_tables(out: &std::path::Path, summary: &str, tally: &BTreeMap<(usize, &str, String), usize>, detail: &str) {
    let mut summary = summary.to_owned();
    for ((form, step, name), n) in tally {
        let _ = writeln!(summary, "stop\t{}\t{step}\t{name}\t{n}", FORMS[*form]);
    }
    println!("----\n{summary}");
    std::fs::create_dir_all(out).expect("out dir");
    std::fs::write(out.join("shader-pairs-summary.tsv"), summary).expect("summary");
    std::fs::write(out.join("shader-pairs-stops.tsv"), detail).expect("detail");
    write_samplers(out);
    let digests: Vec<String> = DIGESTS.lock().unwrap().iter().cloned().collect();
    std::fs::write(out.join("shader-pairs-digests.tsv"), digests.join("\n")).expect("digests");
}

/// The title image's own programs (none of a database's), each against its
/// own signature; one without a signature is only translated.
fn image_programs(folder: &std::path::Path, summary: &mut String, detail: &mut String) {
    let Ok(image) = std::fs::read(folder.join("title.exe")) else {
        let _ = writeln!(summary, "image_programs\tnot read");
        return;
    };
    let mut programs = root_blob::containers(&image);
    programs.sort_unstable();
    programs.dedup();
    let rows = spread(programs.len(), |i| {
        let container = &programs[i];
        let own = root_blob::compact(container);
        let host = match super::super::stage::translator::translate(container, enginehook_decompiler::engine::Form::Plain) {
            Ok(host) => host,
            Err(e) => return (own.is_some(), format!("translate {e}")),
        };
        digest(PixelForm::default(), &[container], &host.dxil);
        let Some(own) = own else { return (false, String::new()) };
        let answer = match layout(&own) {
            Ok(layout) => unbound(&layout, ANY_STAGE, &host.dxil, &[]).map(|name| format!("bindings {name}")),
            Err(e) => Some(format!("root {e}")),
        };
        (true, answer.unwrap_or_default())
    });
    let _ = writeln!(summary, "image_programs\t{}\nimage_programs_with_a_signature\t{}", programs.len(), rows.iter().filter(|(own, _)| *own).count());
    let mut tally: BTreeMap<&str, usize> = BTreeMap::new();
    for (container, (_, answer)) in programs.iter().zip(&rows).filter(|(_, (_, answer))| !answer.is_empty()) {
        *tally.entry(answer).or_default() += 1;
        let _ = writeln!(detail, "image\tplain\t{answer}\t{}\t-\t{}", container.len(), &blake3::hash(container).to_hex()[..16]);
    }
    for (answer, n) in tally {
        let _ = writeln!(summary, "stop\timage\t{answer}\t{n}");
    }
}

#[test]
#[ignore = "reads the shipped shaders.rpf, minutes of CPU"]
fn pair_census() {
    census(true);
}

/// The compute programs and the title image's alone.
#[test]
#[ignore = "reads the shipped shaders.rpf, a minute of CPU"]
fn compute_census() {
    census(false);
}

fn census(graphics_sets: bool) {
    let out = std::path::PathBuf::from(FOLDER);
    let data = std::fs::read(out.join("shaders.rpf")).expect("shaders.rpf in target/pair-census");
    // The product's hardware device: an adapter of the flavour's GPU maker,
    // through AGS if the flavour is.
    super::super::stage::translate::set_host_device(crate::gpu_build::VENDOR, crate::gpu_build::AGS, crate::device::AGS_EXTENSIONS, false, false);

    restore_samplers(&out);

    let mut pool = Pool::default();
    let mut sets: BTreeMap<Set, String> = BTreeMap::new();
    let (mut effects, mut passes, mut graphics, mut out_of_range) = (0usize, 0usize, 0usize, 0usize);
    let mut in_no_pass: BTreeSet<u32> = BTreeSet::new();
    let mut compute: BTreeSet<u32> = BTreeSet::new();
    let mut mesh_programs: BTreeSet<u32> = BTreeSet::new();
    for (_, db) in effect_db::databases(&data) {
        let Some(db) = db else { continue };
        let programs: Vec<Vec<u32>> = db.programs.iter().map(|list| list.iter().map(|p| pool.add(p)).collect()).collect();
        for list in &programs[..5] {
            in_no_pass.extend(list);
        }
        compute.extend(&programs[5]);
        mesh_programs.extend(db.programs[0].iter().zip(&programs[0]).filter(|(p, _)| effect_db::is_mesh(p.header)).map(|(_, at)| *at));
        for e in &db.effects {
            effects += 1;
            assert!(e.tail_matches, "effect {} misread", e.name);
            for (index, pass) in e.passes.iter().enumerate() {
                passes += 1;
                if pass[5] != 0 {
                    continue;
                }
                graphics += 1;
                let mut set = Set { stages: [None; 5], mesh: false, force: false };
                for slot in 0..5 {
                    let Some(at) = usize::from(pass[slot]).checked_sub(1) else { continue };
                    let Some(program) = e.lists[slot].get(at).map(|p| *p as usize).filter(|p| *p < programs[slot].len()) else {
                        out_of_range += 1;
                        continue;
                    };
                    let header = db.programs[slot][program].header;
                    set.stages[slot] = Some(programs[slot][program]);
                    set.mesh |= slot == 0 && effect_db::is_mesh(header);
                    set.force |= slot == 1 && header[13] & 0x40 != 0;
                }
                sets.entry(set).or_insert_with(|| format!("{}#{index}", e.name));
            }
        }
    }
    for set in sets.keys() {
        for at in set.stages.iter().flatten() {
            in_no_pass.remove(at);
        }
    }

    // Signatures, and the tree keys more than one of them carries.
    let compacts: Vec<Option<Vec<u8>>> = pool.bytes.iter().map(|c| root_blob::compact(c)).collect();
    let mut keys: BTreeMap<u32, BTreeSet<&Vec<u8>>> = BTreeMap::new();
    for blob in compacts.iter().flatten() {
        keys.entry(tree_key(blob)).or_default().insert(blob);
    }
    let shared_keys = keys.values().filter(|b| b.len() > 1).count();
    let layouts: HashMap<&Vec<u8>, std::result::Result<RootLayout, String>> =
        keys.values().flatten().map(|b| (*b, layout(b))).collect();

    let sets: Vec<(Set, String)> = sets.into_iter().collect();
    let mut summary = String::new();
    let _ = writeln!(summary, "effects\t{effects}\npasses\t{passes}\ngraphics_passes\t{graphics}\nindex_out_of_range\t{out_of_range}");
    let _ = writeln!(summary, "containers\t{}\nsets_distinct\t{}", pool.bytes.len(), sets.len());
    let _ = writeln!(summary, "sets_mesh\t{}\nsets_empty\t{}", sets.iter().filter(|(s, _)| s.mesh).count(), sets.iter().filter(|(s, _)| s.stages == [None; 5]).count());
    let _ = writeln!(summary, "graphics_programs_in_no_pass\t{}", in_no_pass.len());
    let _ = writeln!(summary, "signatures\t{}\nsignature_refusals\t{}", layouts.len(), layouts.values().filter(|l| l.is_err()).count());
    let _ = writeln!(summary, "tree_keys\t{}\ntree_keys_of_several_signatures\t{shared_keys}", keys.len());

    // The mesh programs' vertex inputs: what an input layout could feed.
    let mut mesh_inputs: BTreeMap<String, usize> = BTreeMap::new();
    for at in &mesh_programs {
        *mesh_inputs.entry(format!("{:?}", inputs(&pool.bytes[*at as usize]))).or_default() += 1;
    }
    for (n, programs) in &mesh_inputs {
        let _ = writeln!(summary, "mesh_programs_with_ISG1_elements {n}\t{programs}");
    }
    print!("{summary}");

    // The compute programs and the image's first (a few minutes sooner): their
    // tables are written before the graphics sets start.
    let mut tally: BTreeMap<(usize, &str, String), usize> = BTreeMap::new();
    let mut detail = String::from("effect#pass\tform\tstep\tname\tprograms\tcontainer_hashes\n");
    let compute: Vec<u32> = compute.into_iter().collect();
    let rows = spread(compute.len(), |i| {
        let container = &pool.bytes[compute[i] as usize];
        let Some(own) = &compacts[compute[i] as usize] else { return Some(("compute-root", "no PRIV part".to_owned())) };
        let (host, key) = match super::super::stage::translate::translate_stage_keyed(ShaderStage::Compute, container, PixelForm::default()) {
            Ok(built) => built,
            Err(e) => return Some(("compute-translate", shape(&e))),
        };
        digest(PixelForm::default(), &[container], &host.dxil);
        keys[&tree_key(own)].iter().find_map(|blob| match &layouts[*blob] {
            Ok(layout) => unbound(layout, ANY_STAGE, &host.dxil, &key).map(|name| ("compute-bindings", name)),
            Err(e) => Some(("compute-root", e.clone())),
        })
    });
    for (at, (step, name)) in compute.iter().zip(&rows).filter_map(|(at, r)| Some((at, r.as_ref()?))) {
        *tally.entry((0, step, name.clone())).or_default() += 1;
        let _ = writeln!(detail, "-\tplain\t{step}\t{name}\t{}\t{}", pool.names[*at as usize], &blake3::hash(&pool.bytes[*at as usize]).to_hex()[..16]);
    }
    let _ = writeln!(summary, "compute_programs\t{}", compute.len());
    image_programs(&out, &mut summary, &mut detail);
    write_tables(&out, &summary, &tally, &detail);
    if !graphics_sets {
        return;
    }

    // Each set built once a form, then checked against every signature its
    // first program's key can answer.
    let rows = spread(sets.len(), |i| {
        let (set, _) = &sets[i];
        let Some(first) = set.stages.iter().flatten().next() else { return (Vec::new(), false) };
        let Some(blob) = &compacts[*first as usize] else { return (vec![(0, "root", "no PRIV part".to_owned())], false) };
        let mut rows = Vec::new();
        let mut signatures = Vec::new();
        for candidate in &keys[&tree_key(blob)] {
            match &layouts[*candidate] {
                Ok(layout) => signatures.push((*candidate == blob, layout)),
                Err(e) => rows.push((0, "root", e.clone())),
            }
        }
        let mut linked = false;
        for (n, form) in [(false, false), (true, false), (false, true), (true, true)]
            .map(|(quad_mask, mesh_limit)| PixelForm { force_z_order: set.force && !quad_mask, quad_mask, mask_early: false, mesh_limit, mask_row: None })
            .into_iter()
            .enumerate()
        {
            // The limited form is a mesh pipeline's, on a signature that
            // carries the record's address (`limited.rs`).
            let takes = |layout: &RootLayout| !form.mesh_limit || set.mesh && layout.covers(MESH_LIMIT, ANY_STAGE);
            if !signatures.iter().any(|(_, layout)| takes(layout)) {
                continue;
            }
            let built = if set.mesh { mesh_set(set, &pool, form) } else { vertex_set(set, &pool, form) };
            linked |= built.linked;
            rows.extend(built.refused.into_iter().map(|(step, name)| (n, step, name)));
            for (own, layout) in signatures.iter().filter(|(_, layout)| takes(layout)) {
                let step = if *own { "bindings" } else { "shared-key" };
                let lacks = built.stages.iter().filter_map(|(seen, dxil, key)| unbound(layout, *seen, dxil, key));
                rows.extend(lacks.map(|name| (n, step, name)));
            }
        }
        (rows, linked)
    });
    let _ = writeln!(summary, "sets_mesh_linked\t{}", rows.iter().filter(|(_, linked)| *linked).count());

    for ((set, label), (answers, _)) in sets.iter().zip(&rows) {
        for (form, step, name) in answers {
            *tally.entry((*form, step, name.clone())).or_default() += 1;
            let names: Vec<_> = set.stages.iter().flatten().map(|at| pool.names[*at as usize].as_str()).collect();
            let hashes: Vec<_> = set.stages.iter().flatten().map(|at| blake3::hash(&pool.bytes[*at as usize]).to_hex()[..16].to_owned()).collect();
            let _ = writeln!(detail, "{label}\t{}\t{step}\t{name}\t{}\t{}", FORMS[*form], names.join(","), hashes.join(","));
        }
    }

    write_tables(&out, &summary, &tally, &detail);
}
