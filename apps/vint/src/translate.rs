//! The offline batch: every shader found goes through the translator, and
//! what it cannot handle yet is tallied (decision 0003).

use std::collections::{BTreeMap, HashSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result};
use vint_shader::emit::host::{self, Host};
use vint_shader::emit::{self, validator::Validator};
use vint_shader::structure::{self, Atom, LaneExit};
use vint_shader::{
    Container, FourCC, HwStage, NativeProgram, RootType, ShaderError, ir, native_programs,
};
use vint_shader::{io, resource};

use crate::shader::{Source, read_input, sources};
use vint_hle::modules::d3d12x::shader_replace;

#[derive(Default)]
struct Emission {
    programs: usize,
    emitted: usize,
    validated: usize,
    pipelines: usize,
}

#[derive(Default)]
struct Tally {
    containers: usize,
    duplicates: usize,
    programs: usize,
    translated: usize,
    instructions: usize,
    structured: usize,
    vector: usize,
    guarded: usize,
    /// Guards that read a mask the pass cannot see into.
    opaque: usize,
    lane_branches: usize,
    uniform_branches: usize,
    tracked: usize,
    loaded: usize,
    built: usize,
    constant: usize,
    /// Descriptors and scalar accesses with a computed address term.
    dynamic: usize,
    scalar: usize,
    used: usize,
    /// Used-resource entries whose root parameter no descriptor traces
    /// to, by resource and root type.
    untraced_used: BTreeMap<String, usize>,
    /// Root parameters descriptors trace to that no used entry names.
    unlisted: usize,
    /// Vertex and pixel programs, and those whose I/O was raised.
    io_programs: usize,
    io_raised: usize,
    interpolated: usize,
    vertex_values: usize,
    /// Exports by target kind.
    exports: BTreeMap<&'static str, usize>,
    /// Exports still packed as f16 pairs after the export patch.
    compressed: usize,
    /// Graphics (VS/PS), compute and mesh, in report order.
    emission: [Emission; 3],
    /// Programs whose code was replaced by our own (`shader_replace`).
    replaced: usize,
    /// Pixel programs emitted whose killed lanes go on with their quad, their kills (a quad
    /// without a live lane leaves there; every lane goes on), and those translated with
    /// killed lanes leaving at the kill, as before (`structure::without_live_quads`).
    live_quads: usize,
    live_quad_kills: [usize; 2],
    live_quads_before: usize,
    /// Compute programs emitted as console waves in two host waves that meet around their LDS
    /// accesses (`emit::HostShader::lds_meetings`), and their meetings made and left out.
    lds_split: usize,
    lds_meetings: [usize; 2],
    /// Reason → programs stopped by it, and the first one.
    failed: BTreeMap<String, (usize, String)>,
    /// With `--list`: one line per program and outcome.
    list: bool,
    lines: Vec<String>,
}

impl Tally {
    fn stage(&mut self, stage: HwStage) -> &mut Emission {
        let index = match stage {
            HwStage::Cs => 1,
            HwStage::Ms => 2,
            _ => 0,
        };
        &mut self.emission[index]
    }

    fn fail(&mut self, reason: String, example: impl FnOnce() -> String) {
        if self.list {
            let e = example();
            self.lines.push(format!("{e}  {reason}"));
            self.failed.entry(reason).or_insert((0, e)).0 += 1;
            return;
        }
        self.failed
            .entry(reason)
            .or_insert_with(|| (0, example()))
            .0 += 1;
    }

    fn merge(&mut self, other: Tally) {
        self.containers += other.containers;
        self.duplicates += other.duplicates;
        self.programs += other.programs;
        self.translated += other.translated;
        self.instructions += other.instructions;
        self.structured += other.structured;
        self.vector += other.vector;
        self.guarded += other.guarded;
        self.opaque += other.opaque;
        self.lane_branches += other.lane_branches;
        self.uniform_branches += other.uniform_branches;
        self.tracked += other.tracked;
        self.loaded += other.loaded;
        self.built += other.built;
        self.constant += other.constant;
        self.dynamic += other.dynamic;
        self.scalar += other.scalar;
        self.used += other.used;
        for (k, n) in other.untraced_used {
            *self.untraced_used.entry(k).or_default() += n;
        }
        self.unlisted += other.unlisted;
        self.io_programs += other.io_programs;
        self.io_raised += other.io_raised;
        self.interpolated += other.interpolated;
        self.vertex_values += other.vertex_values;
        self.compressed += other.compressed;
        for (total, part) in self.emission.iter_mut().zip(other.emission) {
            total.programs += part.programs;
            total.emitted += part.emitted;
            total.validated += part.validated;
            total.pipelines += part.pipelines;
        }
        self.replaced += other.replaced;
        self.live_quads += other.live_quads;
        self.live_quad_kills[0] += other.live_quad_kills[0];
        self.live_quad_kills[1] += other.live_quad_kills[1];
        self.live_quads_before += other.live_quads_before;
        self.lds_split += other.lds_split;
        self.lds_meetings[0] += other.lds_meetings[0];
        self.lds_meetings[1] += other.lds_meetings[1];
        for (k, n) in other.exports {
            *self.exports.entry(k).or_default() += n;
        }
        self.lines.extend(other.lines);
        for (reason, (n, example)) in other.failed {
            self.failed.entry(reason).or_insert((0, example)).0 += n;
        }
    }
}

/// The device and stub are read-only. Each worker owns its validator because
/// validation edits the container in place and requires exclusive access.
struct Checks<'a> {
    validator: Option<Validator>,
    host: Option<&'a (Host, emit::HostShader)>,
    dump: Option<&'a Dumps>,
}

/// Before scheduling a file, grow the pool to the number of workers it needs.
/// A failed setup must never silently turn a requested check off.
fn workers_for<T>(
    pool: &mut Vec<T>,
    count: usize,
    mut create: impl FnMut() -> Result<T>,
) -> Result<&mut [T]> {
    while pool.len() < count {
        pool.push(
            create().with_context(|| format!("preparing translation worker {}", pool.len() + 1))?,
        );
    }
    Ok(&mut pool[..count])
}

struct Dumps {
    dir: PathBuf,
    samples: Mutex<BTreeMap<String, usize>>,
}

impl Dumps {
    /// Program tallies are temporary. Reserve sample names across all files
    /// and workers so one rejection cannot overwrite another's diagnostic.
    fn sample(&self, error: &str) -> Option<PathBuf> {
        let prefix: String = error
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(40)
            .collect();
        let mut samples = lock(&self.samples);
        let count = samples.entry(prefix.clone()).or_default();
        if *count >= 3 {
            return None;
        }
        let path = self.dir.join(format!("{prefix}_{count}"));
        *count += 1;
        Some(path)
    }
}

fn write_dump(path: &Path, bytes: &[u8]) -> Result<()> {
    // A file inside an otherwise safe output directory may itself be a link.
    vint_core::ensure_outside_repo(path)?;
    std::fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))
}

pub fn run(
    paths: Vec<PathBuf>,
    validate: bool,
    pipelines: bool,
    list: bool,
    jobs: Option<NonZeroUsize>,
) -> Result<()> {
    let paths = crate::default_paths(paths)?;
    // As the layer does, with our replacements (`shader_replace`).
    shader_replace::open().map_err(anyhow::Error::msg)?;
    // `VINT_HOST_MAX_WAVE=32`: translate as for a host whose waves have
    // at most 32 lanes (as the runtime does on such a card).
    if let Some(n) = std::env::var("VINT_HOST_MAX_WAVE")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        vint_shader::emit::set_host_max_wave(n);
    }
    let dump = std::env::var_os("VINT_EMIT_DUMP")
        .filter(|v| (validate || list) && !v.is_empty())
        .map(|v| Dumps {
            dir: v.into(),
            samples: Mutex::default(),
        });
    if let Some(dump) = &dump {
        vint_core::ensure_outside_repo(&dump.dir)?;
        anyhow::ensure!(
            dump.dir.is_dir(),
            "VINT_EMIT_DUMP is not a directory: {}",
            dump.dir.display()
        );
    }
    let dll = validate.then(Validator::default_path).flatten();
    let host = pipelines
        .then(Host::new)
        .transpose()
        .map_err(anyhow::Error::msg)?
        .map(|device| (device, host::stub_ps()));
    let worker = || {
        let validator = validate
            .then(|| Validator::load(dll.as_deref()))
            .transpose()
            .map_err(anyhow::Error::msg)?;
        Ok((
            Tally {
                list,
                ..Tally::default()
            },
            Checks {
                validator,
                host: host.as_ref(),
                dump: dump.as_ref(),
            },
        ))
    };
    // Keep the initial check for empty inputs and reuse it on the first file.
    let mut pool = vec![worker()?];
    if validate {
        println!(
            "validator    {}",
            dll.as_deref().unwrap_or(Path::new("dxil.dll")).display()
        );
    }
    let threads = jobs
        .or_else(|| std::thread::available_parallelism().ok())
        .map_or(4, NonZeroUsize::get);
    let seen = Mutex::new(HashSet::new());
    for root in &paths {
        for entry in crate::files(root) {
            let entry = entry?;
            let Some(data) = read_input(&entry)? else {
                continue;
            };
            let jobs = sources(&data);
            let next = AtomicUsize::new(0);
            let workers = workers_for(&mut pool, threads.min(jobs.len()), worker)?;
            std::thread::scope(|s| -> Result<()> {
                let (jobs, next, seen, path) = (&jobs, &next, &seen, entry.path());
                for (n, (tally, checks)) in workers.iter_mut().enumerate() {
                    std::thread::Builder::new()
                        .spawn_scoped(s, move || {
                            if vint_tracy::ON {
                                vint_tracy::thread_name(&format!("vint-translate-{n}"));
                            }
                            while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                                translate(job, path, seen, tally, checks);
                            }
                        })
                        .context("starting a translation worker")?;
                }
                Ok(())
            })?;
        }
    }
    let mut t = Tally::default();
    for (tally, _) in pool {
        t.merge(tally);
    }
    println!(
        "containers   {} ({} duplicates skipped)",
        t.containers, t.duplicates
    );
    println!(
        "programs     {} translated of {} ({} IR instructions)",
        t.translated, t.programs, t.instructions
    );
    println!(
        "structured   {} of {} ({} vector instructions, {} guarded, {} on opaque masks; \
         branches {} per lane, {} uniform)",
        t.structured,
        t.translated,
        t.vector,
        t.guarded,
        t.opaque,
        t.lane_branches,
        t.uniform_branches
    );
    println!(
        "resources    {} of {} tracked (descriptors {} loaded, {} built, {} constant; \
         {} scalar accesses; {} with a computed term)",
        t.tracked, t.translated, t.loaded, t.built, t.constant, t.scalar, t.dynamic
    );
    println!(
        "  used-resource entries {}: {} not traced {:?}; {} traced parameters not listed",
        t.used,
        t.untraced_used.values().sum::<usize>(),
        t.untraced_used,
        t.unlisted
    );
    println!(
        "I/O          {} of {} vertex and pixel programs raised ({} interpolations, \
         {} vertex values; exports {:?}, {} still f16 pairs)",
        t.io_raised, t.io_programs, t.interpolated, t.vertex_values, t.exports, t.compressed
    );
    for ((label, kind), counts) in [("DXIL", "vertex and pixel"), ("", "compute"), ("", "mesh")]
        .into_iter()
        .zip(&t.emission)
    {
        println!(
            "{label:<13}{} emitted of {} {kind} programs; {} validated, {} pipelines",
            counts.emitted, counts.programs, counts.validated, counts.pipelines
        );
    }
    println!(
        "live quads   {} pixel programs whose killed lanes go on with their quad ({} kills a quad \
         without a live lane leaves at, {} every lane goes on past; listed with --list); {} \
         translated with them leaving at the kill, as before",
        t.live_quads, t.live_quad_kills[0], t.live_quad_kills[1], t.live_quads_before
    );
    println!(
        "LDS meetings {} compute programs whose console waves are two host waves meeting around their \
         LDS accesses: {} meetings made, {} left out where no LDS write lies since they met (listed with --list)",
        t.lds_split, t.lds_meetings[0], t.lds_meetings[1]
    );
    let [_, refused, untranslated] = shader_replace::counts();
    println!(
        "replaced     {} programs by our own code; {refused} replacements refused, {untranslated} for programs that do not translate",
        t.replaced
    );
    let mut lines = t.lines;
    lines.sort();
    for l in lines {
        println!("{l}");
    }
    let mut failed: Vec<_> = t.failed.into_iter().collect();
    failed.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
    for (reason, (n, example)) in failed {
        println!("  {n:>7}  {reason}  (e.g. {example})");
    }
    Ok(())
}

fn translate(
    source: &Source,
    path: &Path,
    seen: &Mutex<HashSet<blake3::Hash>>,
    t: &mut Tally,
    checks: &mut Checks<'_>,
) {
    let example = || format!("{}{}", path.display(), source.label());
    let Some(bytes) = source.bytes() else {
        return t.fail("corrupt record".into(), example);
    };
    // The hash a run's log names the shader by (`hash=` in "first bind",
    // "shader does not translate", "host pipeline refused").
    let hash = blake3::hash(&bytes).to_hex()[..16].to_owned();
    let _zone = vint_tracy::zone!("translate (offline)", "{hash}");
    let example = || format!("{}{} #{hash}", path.display(), source.label());
    t.containers += 1;
    let Ok(container) = Container::parse(&bytes) else {
        return t.fail("no DXIL part (SM5 or older)".into(), example);
    };
    let Some(dxil) = container.part(FourCC::DXIL).map(|p| p.data) else {
        return t.fail("no DXIL part (SM5 or older)".into(), example);
    };
    // `~`: the hash of the code alone; containers that differ only around
    // it are translated once, the others listed as duplicates of it.
    let code = blake3::hash(dxil);
    let code8 = code.to_hex()[..8].to_owned();
    let example = || format!("{} ~{code8}", example());
    if !lock(seen).insert(code) {
        t.duplicates += 1;
        if t.list {
            t.lines.push(format!("{}  duplicate", example()));
        }
        return;
    }
    let programs = match native_programs(dxil) {
        Ok(p) => p,
        Err(e) => return t.fail(e.to_string(), example),
    };
    translate_programs(&container, &hash, programs, &example, t, checks);
}

fn translate_programs(
    container: &Container,
    hash: &str,
    programs: Vec<NativeProgram>,
    example: &dyn Fn() -> String,
    t: &mut Tally,
    checks: &mut Checks<'_>,
) {
    for p in programs {
        // A pixel program whose killed lanes go on with their quad and does not translate so:
        // once more with them leaving at the kill, as `emit::translate` does
        // (`structure::without_live_quads`).
        let mut first = Tally {
            list: t.list,
            ..Tally::default()
        };
        let emitted = translate_program(container, hash, &p, example, &mut first, checks);
        let quads = || {
            vint_shader::spill::build(&p)
                .is_ok_and(|q| !structure::live_quad_sources(&q).is_empty())
        };
        if emitted || !quads() {
            t.merge(first);
            continue;
        }
        let mut again = Tally {
            list: t.list,
            ..Tally::default()
        };
        if structure::without_live_quads(|| {
            translate_program(container, hash, &p, example, &mut again, checks)
        }) {
            again.live_quads_before += 1;
            if again.list {
                // (the reason, and where: the example's offset)
                let why = first
                    .failed
                    .iter()
                    .next()
                    .map_or(String::new(), |(why, (_, e))| {
                        format!("{why}{}", e.rfind(" at 0x").map_or("", |at| &e[at..]))
                    });
                again.lines.push(format!(
                    "{} {:?}  killed lanes leave at the kill, as before (going on with their quad: {why})",
                    example(),
                    p.stage
                ));
            }
        }
        t.merge(again);
    }
}

/// [`translate_programs`] of one program: whether it was emitted.
fn translate_program(
    container: &Container,
    hash: &str,
    p: &NativeProgram,
    example: &dyn Fn() -> String,
    t: &mut Tally,
    checks: &mut Checks<'_>,
) -> bool {
    let _zone = vint_tracy::zone!("translate program", "{:?}", p.stage);
    t.programs += 1;
    let mut emitted = false;
    match vint_shader::spill::build(p) {
        Ok(program) => {
            // Listed structure walks as host ray queries, as the layer translates them.
            let program = emit::sites::substituted(container, p, &program).unwrap_or(program);
            t.translated += 1;
            t.instructions += program.blocks.iter().map(|b| b.insts.len()).sum::<usize>();
            // Per-lane descriptors are traced on the per-lane form; its
            // failure is listed after the resources' and I/O's.
            let structured = structure::structure(&program);
            let lanes = structured.as_ref().ok();
            let res = match resource::track(&program, &p.layout, p.stage, lanes) {
                Ok(r) => {
                    tally_resources(p, &r, t);
                    Some(r)
                }
                Err(ShaderError::Unsupported { offset, what }) => {
                    t.fail(format!("resources: {what}"), || {
                        format!("{} {:?} at {offset:#x}", example(), p.stage)
                    });
                    None
                }
                Err(e) => {
                    t.fail(e.to_string(), || format!("{} {:?}", example(), p.stage));
                    None
                }
            };
            let graphics = matches!(p.stage, HwStage::Vs | HwStage::Ps);
            let compute = p.stage == HwStage::Cs;
            let mut raised = None;
            if graphics || compute || p.stage == HwStage::Ms {
                t.io_programs += usize::from(graphics);
                match io::raise(&program, p) {
                    Ok(r) => {
                        if graphics {
                            tally_io(&r, t);
                        }
                        raised = Some(r);
                    }
                    Err(ShaderError::Unsupported { offset, what }) => t
                        .fail(format!("I/O: {what}"), || {
                            format!("{} {:?} at {offset:#x}", example(), p.stage)
                        }),
                    Err(e) => t.fail(e.to_string(), || format!("{} {:?}", example(), p.stage)),
                }
            }
            let structured = match structured {
                Ok(s) => {
                    tally_structured(&program, &s, t);
                    Some(s)
                }
                Err(e) => {
                    let reason = match e {
                        ShaderError::Unsupported { what, .. } => format!("structure: {what}"),
                        ShaderError::Isa { reason, .. } => format!("structure: {reason}"),
                        e => e.to_string(),
                    };
                    t.fail(reason, || format!("{} {:?}", example(), p.stage));
                    None
                }
            };
            if let (Some(r), Some(i), Some(s)) = (res, raised, structured) {
                let label = || format!("{} {:?}", example(), p.stage);
                t.stage(p.stage).programs += 1;
                match emit::emit(container, p, &program, &s, &i, &r) {
                    Ok(mut shader) => {
                        t.stage(p.stage).emitted += 1;
                        emitted = true;
                        // Kills whose killed lanes go on with their quad.
                        let [by_quad, on] = emit::live_quads_lowered();
                        if by_quad + on > 0 {
                            t.live_quads += 1;
                            t.live_quad_kills[0] += by_quad as usize;
                            t.live_quad_kills[1] += on as usize;
                            if t.list {
                                t.lines.push(format!(
                                    "{}  killed lanes go on with their quad: {by_quad} kills a quad without a live lane leaves at, {on} every lane goes on past",
                                    label()
                                ));
                            }
                        }
                        let [made, left] = shader.lds_meetings;
                        if made + left > 0 {
                            t.lds_split += 1;
                            t.lds_meetings[0] += made as usize;
                            t.lds_meetings[1] += left as usize;
                            if t.list {
                                t.lines.push(format!(
                                    "{}  LDS meetings: {made} made, {left} left out",
                                    label()
                                ));
                            }
                        }
                        // As the layer does, our own code in place of
                        // the translation's; the checks below are then of it.
                        let replaced = shader_replace::stage_name(shader.stage)
                            .and_then(|stage| shader_replace::apply(hash, stage, &mut shader));
                        if let Some(file) = replaced {
                            t.replaced += 1;
                            if t.list {
                                t.lines.push(format!(
                                    "{}  replaced by {}",
                                    label(),
                                    file.display()
                                ));
                            }
                        }
                        check(shader, t, checks, label);
                    }
                    Err(ShaderError::Unsupported { offset, what }) => t
                        .fail(format!("emit: {what}"), || {
                            format!("{} at {offset:#x}", label())
                        }),
                    Err(e) => t.fail(format!("emit: {e}"), label),
                }
            }
        }
        Err(e) => {
            let reason = match e {
                ShaderError::Unsupported { what, .. } => format!("unsupported: {what}"),
                e => e.to_string(),
            };
            t.fail(reason, || format!("{} {:?}", example(), p.stage));
        }
    }
    if !emitted && let Some(stage) = shader_replace::stage_name(p.stage) {
        // As the layer does: a replacement with an interface of its own made from the layout.
        let replaced =
            shader_replace::without_translation(hash, stage, p).and_then(|mut shader| {
                shader_replace::apply(hash, stage, &mut shader).map(|file| (shader, file))
            });
        match replaced {
            Some((shader, file)) => {
                t.replaced += 1;
                let label = || format!("{} {:?}", example(), p.stage);
                if t.list {
                    t.lines.push(format!(
                        "{}  replaced without a translation by {}",
                        label(),
                        file.display()
                    ));
                }
                check(shader, t, checks, label);
            }
            None => shader_replace::untranslated(hash, stage),
        }
    }
    emitted
}

/// Validates an emitted shader if asked to.
fn check(
    mut shader: emit::HostShader,
    t: &mut Tally,
    checks: &mut Checks<'_>,
    label: impl Fn() -> String,
) {
    if t.list && !shader.half_views.is_empty() {
        t.lines.push(format!(
            "{}  moves halves as unsigned integers through table places {:?} ({} accesses)",
            label(),
            shader.half_views,
            shader.half_accesses
        ));
    }
    if t.list && !shader.slot_views.is_empty() {
        t.lines.push(format!(
            "{}  takes as a view's slot alone the table entries (table, entry) {:?}",
            label(),
            shader.slot_views
        ));
    }
    if t.list && shader.root_srvs.contains(&emit::SLOT_SHIFTS) {
        t.lines
            .push(format!("{}  adds raw view shifts (t253)", label()));
    }
    // `VINT_EMIT_DUMP` with `--list`: every emitted shader as a file.
    if t.list
        && let Some(dump) = checks.dump
    {
        let name: String = label()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let path = dump
            .dir
            .join(format!("{}.dxil", &name[name.len().saturating_sub(100)..]));
        if let Err(e) = write_dump(&path, &shader.dxil) {
            t.fail(format!("dump: {e:#}"), &label);
        }
    }
    if let Some((h, stub_ps)) = checks.host {
        let made = match shader.stage {
            HwStage::Vs => h.pipeline(&shader, stub_ps).map(drop),
            HwStage::Cs => h.compute_pipeline(&shader).map(drop),
            HwStage::Ms => h.mesh_pipeline(&shader, stub_ps).map(drop),
            _ => host::stub_vs(&shader).and_then(|vs| h.pipeline(&vs, &shader).map(drop)),
        };
        match made {
            Ok(()) => {
                t.stage(shader.stage).pipelines += 1;
                if t.list {
                    t.lines.push(format!("{}  pipeline created", label()));
                }
            }
            Err(e) => t.fail(format!("pipeline: {e}"), &label),
        }
    }
    let Some(v) = checks.validator.as_mut() else {
        return;
    };
    match v.validate(&mut shader.dxil) {
        Ok(()) => {
            t.stage(shader.stage).validated += 1;
            if t.list {
                t.lines.push(format!("{}  validated", label()));
            }
        }
        Err(text) => {
            let first = text
                .lines()
                .find(|l| l.contains("error"))
                .unwrap_or(text.lines().next().unwrap_or(""))
                .to_owned();
            if let Some(path) = checks.dump.and_then(|dump| dump.sample(&first)) {
                let detail = format!("{}\n{text}", label());
                for (ext, data) in [("dxil", shader.dxil.as_slice()), ("txt", detail.as_bytes())] {
                    if let Err(e) = write_dump(&path.with_extension(ext), data) {
                        t.fail(format!("dump: {e:#}"), &label);
                    }
                }
            }
            t.fail(format!("validator: {first}"), label);
        }
    }
}

fn tally_io(r: &io::Io, t: &mut Tally) {
    t.io_raised += 1;
    for (_, i) in &r.interps {
        match i {
            io::Interp::Interpolated { .. } => t.interpolated += 1,
            io::Interp::Vertex { .. } => t.vertex_values += 1,
            io::Interp::Weighted { .. } => t.interpolated += 1,
        }
    }
    for e in &r.exports {
        let kind = match e.target {
            io::Target::Color(_) => "color",
            io::Target::Depth => "depth",
            io::Target::Null => "null",
            io::Target::Position(_) => "position",
            io::Target::Param { .. } => "param",
            io::Target::Unread => "unread param",
            io::Target::Primitive => "primitive",
            io::Target::PrimitiveParam { .. } => "primitive param",
        };
        *t.exports.entry(kind).or_default() += 1;
        t.compressed += usize::from(e.compressed);
    }
}

fn tally_resources(p: &NativeProgram, r: &resource::Resources, t: &mut Tally) {
    t.tracked += 1;
    t.scalar += r.scalar.len();
    t.dynamic += r.scalar.iter().filter(|s| s.1.dynamic.is_some()).count();
    let address = |load| r.scalar.iter().find(|s| s.0 == load).map(|s| s.1);
    let mut traced = HashSet::new();
    for leaf in r.descriptors.iter().flat_map(|d| d.source.leaves()) {
        let a = match *leaf {
            resource::Source::Loaded { load, .. } | resource::Source::Fetched { load, .. } => {
                t.loaded += 1;
                address(load)
            }
            resource::Source::Built { address, .. } => {
                t.built += 1;
                t.dynamic += usize::from(address.dynamic.is_some());
                Some(address)
            }
            resource::Source::Constant(_) => {
                t.constant += 1;
                None
            }
            resource::Source::Phi { .. }
            | resource::Source::Select { .. }
            | resource::Source::Lanes { .. }
            | resource::Source::LanePhi { .. } => {
                unreachable!("leaves are no phis, selects or per-lane choices")
            }
        };
        // Heaps hold dynamic resources, which no used entry lists; code
        // tables are no root parameter.
        if let Some(a) = a
            && a.param != resource::CODE
            && !matches!(
                p.layout[a.param].root,
                RootType::ResourceHeap | RootType::SamplerHeap
            )
        {
            traced.insert(p.layout[a.param].user_data);
        }
    }
    // Root constants are listed as a CBV, read straight from the SGPRs.
    traced.extend(
        r.params
            .iter()
            .map(|&(_, param, _)| &p.layout[param])
            .filter(|l| l.root == RootType::Constants)
            .map(|l| l.user_data),
    );
    let listed: HashSet<u8> = p.used.iter().map(|u| u.user_data).collect();
    t.used += p.used.len();
    // Immediate samplers are literals in the code: the distinct sampler
    // values (decoded) are matched against the listed entries, which do not
    // say which value is whose.
    let mut values: Vec<emit::StaticSampler> = Vec::new();
    for d in r
        .descriptors
        .iter()
        .filter(|d| d.role == resource::Role::Sampler)
    {
        for leaf in d.source.leaves() {
            if let resource::Source::Constant(words) = leaf
                && let Ok(w) = <[u32; 4]>::try_from(&words[..words.len().min(4)])
            {
                let s = emit::StaticSampler::from_words(w);
                if !values.contains(&s) {
                    values.push(s);
                }
            }
        }
    }
    // Engines often declare equal samplers at several registers, so equal
    // values may stand for several entries, but never more values than
    // entries.
    let immediate = p
        .used
        .iter()
        .filter(|u| u.root == RootType::ImmediateSampler)
        .count();
    let samplers_match = !values.is_empty() && values.len() <= immediate;
    let matched = |u: &&vint_shader::UsedResource| {
        if u.root == RootType::ImmediateSampler {
            samplers_match
        } else {
            traced.contains(&u.user_data)
        }
    };
    for u in p.used.iter().filter(|u| !matched(u)) {
        *t.untraced_used
            .entry(format!("{:?} via {:?}", u.kind, u.root))
            .or_default() += 1;
    }
    t.unlisted += traced.difference(&listed).count();
}

fn tally_structured(program: &ir::Program, s: &structure::Structured, t: &mut Tally) {
    t.structured += 1;
    for (block, guards) in program.blocks.iter().zip(&s.guards) {
        t.vector += block
            .insts
            .iter()
            .filter(|i| i.read(ir::Reg::S(ir::EXEC)).is_some())
            .count();
        for &g in guards.iter().flatten() {
            t.guarded += 1;
            let support = s.bools.support(g);
            t.opaque += usize::from(support.iter().any(|a| matches!(a, Atom::Opaque(..))));
        }
    }
    for exit in &s.exits {
        if let LaneExit::Branch { when, .. } = *exit {
            if s.bools
                .support(when)
                .iter()
                .all(|a| matches!(a, Atom::Uniform(_)))
            {
                t.uniform_branches += 1;
            } else {
                t.lane_branches += 1;
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_worker_failure_stops_the_batch_before_scheduling() {
        let mut workers = vec![1];
        let error =
            workers_for(&mut workers, 2, || anyhow::bail!("validator unavailable")).unwrap_err();
        assert!(format!("{error:#}").contains("validator unavailable"));
        assert_eq!(workers, [1]);
    }

    #[test]
    fn workers_survive_small_and_empty_files() {
        let mut created = 0;
        let mut workers = Vec::new();
        for count in [1, 3, 0, 2, 3] {
            let active = workers_for(&mut workers, count, || {
                created += 1;
                Ok(created)
            })
            .unwrap();
            assert_eq!(active, &[1, 2, 3][..count]);
        }
        assert_eq!(created, 3);
    }

    #[test]
    fn emission_merge_preserves_stage_totals() {
        let mut t = Tally::default();
        t.stage(HwStage::Vs).programs = 1;
        let mut part = Tally::default();
        part.stage(HwStage::Ps).programs = 1;
        part.stage(HwStage::Cs).emitted = 2;
        part.stage(HwStage::Ms).validated = 3;
        part.stage(HwStage::Ms).pipelines = 4;
        t.merge(part);
        let [graphics, compute, mesh] = t.emission;
        assert_eq!(graphics.programs, 2);
        assert_eq!(compute.emitted, 2);
        assert_eq!((mesh.validated, mesh.pipelines), (3, 4));
    }

    #[test]
    fn diagnostic_samples_reserve_distinct_names_across_workers() {
        let dumps = Dumps {
            dir: PathBuf::new(),
            samples: Mutex::default(),
        };
        let paths = std::thread::scope(|s| {
            let handles: Vec<_> = (0..6).map(|_| s.spawn(|| dumps.sample("error!"))).collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().unwrap())
                .collect::<HashSet<_>>()
        });
        assert_eq!(paths.len(), 3);
        assert!(dumps.sample("error!").is_none());
    }

    #[test]
    #[ignore = "requires the Windows SDK DXIL validator"]
    fn sdk_validator_can_be_reused_by_successive_scoped_threads() {
        let mut checks = Checks {
            validator: Some(Validator::load(Validator::default_path().as_deref()).unwrap()),
            host: None,
            dump: None,
        };
        let mut t = Tally::default();
        for _ in 0..2 {
            std::thread::scope(|s| {
                s.spawn(|| check(host::stub_ps(), &mut t, &mut checks, || "stub".to_owned()));
            });
        }
        assert_eq!(t.emission[0].validated, 2, "{:?}", t.failed);
    }

    #[test]
    fn shader_dump_inside_source_tree_is_refused() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-dump.dxil");
        assert!(write_dump(&path, &[]).is_err());
    }
}
