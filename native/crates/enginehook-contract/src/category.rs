//! Log categories: a short, stable tag in a fixed position of every line
//! (`[texture]`), so `grep "\[texture\]"` finds one subsystem's lines.
//!
//! A line gets its category in one of two ways:
//!
//! - written with [`elog!`](crate::elog): the macro puts the category in the
//!   event's target as `<category>|<module path>` (no runtime work);
//! - written with plain `tracing` macros: the target is the module path, and
//!   [`of_target`] maps it through [`MODULES`] (longest prefix wins). The
//!   subscriber asks once per call site (`register_callsite`), not per line.
//!
//! Levels per category come from `ENGINEHOOK_LOG` ([`Levels::parse`]):
//! `ENGINEHOOK_LOG=warn,texture=debug,pso=info`. A bare level sets the
//! default. The runtime filter applies only to what the build compiled in
//! (`debug`/`trace` exist only in the `diagnostics` build).

/// One subsystem. The names are stable: tools and people grep for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Category {
    /// Loader, device bring-up, site install, configuration.
    Boot,
    Texture,
    /// Buffers, heaps, residency, acceleration memory.
    Buffer,
    /// The resource book (`enginehook-core`).
    Book,
    /// Pipeline state objects.
    Pso,
    /// Shader translation and the shader cache.
    Shader,
    /// Command lists, descriptors, binds.
    List,
    /// Queues, fences, submission.
    Queue,
    /// Present, frame boundary, pacing.
    Present,
    /// File and stored-content reads.
    Io,
    /// A `STRICT STOP` and its report.
    Stop,
    /// A crash (unhandled exception, panic) and its report.
    Crash,
    /// The stall watchdog and its report.
    Hang,
    /// The title's own output.
    Title,
    /// The parked console runtime layer (audio, input, saves, services).
    Hle,
    /// The per-second performance line (`enginehook-telemetry`, measuring build).
    Perf,
    /// Everything not mapped above.
    Misc,
}

/// Every category, in tag order.
pub const CATEGORIES: [Category; 17] = [
    Category::Boot,
    Category::Texture,
    Category::Buffer,
    Category::Book,
    Category::Pso,
    Category::Shader,
    Category::List,
    Category::Queue,
    Category::Present,
    Category::Io,
    Category::Stop,
    Category::Crash,
    Category::Hang,
    Category::Title,
    Category::Hle,
    Category::Perf,
    Category::Misc,
];

impl Category {
    pub const fn name(self) -> &'static str {
        match self {
            Category::Boot => "boot",
            Category::Texture => "texture",
            Category::Buffer => "buffer",
            Category::Book => "book",
            Category::Pso => "pso",
            Category::Shader => "shader",
            Category::List => "list",
            Category::Queue => "queue",
            Category::Present => "present",
            Category::Io => "io",
            Category::Stop => "stop",
            Category::Crash => "crash",
            Category::Hang => "hang",
            Category::Title => "title",
            Category::Hle => "hle",
            Category::Perf => "perf",
            Category::Misc => "misc",
        }
    }

    /// `[name]`: the tag a line carries.
    pub const fn tag(self) -> &'static str {
        match self {
            Category::Boot => "[boot]",
            Category::Texture => "[texture]",
            Category::Buffer => "[buffer]",
            Category::Book => "[book]",
            Category::Pso => "[pso]",
            Category::Shader => "[shader]",
            Category::List => "[list]",
            Category::Queue => "[queue]",
            Category::Present => "[present]",
            Category::Io => "[io]",
            Category::Stop => "[stop]",
            Category::Crash => "[crash]",
            Category::Hang => "[hang]",
            Category::Title => "[title]",
            Category::Hle => "[hle]",
            Category::Perf => "[perf]",
            Category::Misc => "[misc]",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        CATEGORIES.iter().copied().find(|c| c.name() == name)
    }
}

/// Module path prefixes and their category. The longest matching prefix wins
/// (`enginehook_d3d12::console::queue::present` is `present`, the rest of
/// `enginehook_d3d12::console::queue` is `queue`). A prefix matches a whole
/// path segment only.
pub const MODULES: &[(&str, Category)] = &[
    ("enginehook_adapter::texture", Category::Texture),
    ("enginehook_d3d12::texture", Category::Texture),
    ("enginehook_adapter::buffer", Category::Buffer),
    ("enginehook_adapter::bvh_memory", Category::Buffer),
    ("enginehook_adapter::cpu_heaps", Category::Buffer),
    ("enginehook_adapter::no_pool", Category::Buffer),
    ("enginehook_adapter::root_srv", Category::Buffer),
    ("enginehook_adapter::streamed_chunks", Category::Buffer),
    ("enginehook_d3d12::acceleration", Category::Buffer),
    ("enginehook_d3d12::heap", Category::Buffer),
    ("enginehook_d3d12::machine", Category::Buffer),
    ("enginehook_d3d12::residency", Category::Buffer),
    ("enginehook_d3d12::resource", Category::Buffer),
    ("enginehook_core", Category::Book),
    ("enginehook_adapter::device::memory_report", Category::Book),
    ("enginehook_d3d12::pipeline", Category::Pso),
    ("enginehook_d3d12::console::pipeline_stream", Category::Pso),
    ("enginehook_adapter::pipeline_order", Category::Pso),
    ("leila_pipeline", Category::Pso),
    ("enginehook_cache", Category::Shader),
    ("enginehook_d3d12::pipeline::stage::stages", Category::Shader),
    ("enginehook_d3d12::pipeline::stage::translator", Category::Shader),
    ("enginehook_d3d12::pipeline::prepare::precompile", Category::Shader),
    ("enginehook_d3d12::command", Category::List),
    ("enginehook_d3d12::console::list", Category::List),
    ("enginehook_d3d12::console::allocator", Category::List),
    ("enginehook_d3d12::descriptor", Category::List),
    ("enginehook_adapter::descriptors", Category::List),
    ("enginehook_adapter::title_capacity", Category::Buffer),
    ("enginehook_adapter::water_queue", Category::Queue),
    ("enginehook_d3d12::console::queue", Category::Queue),
    ("enginehook_d3d12::console::fence", Category::Queue),
    ("enginehook_d3d12::fence", Category::Queue),
    ("enginehook_d3d12::queue", Category::Queue),
    ("enginehook_d3d12::measure::dred", Category::Queue),
    ("enginehook_adapter::device::fence_wait", Category::Queue),
    ("enginehook_d3d12::console::queue::present", Category::Present),
    ("enginehook_d3d12::console::device::frame", Category::Present),
    ("enginehook_d3d12::present", Category::Present),
    ("enginehook_d3d12::frame", Category::Present),
    ("enginehook_adapter::frame_begin", Category::Present),
    ("enginehook_adapter::pacing", Category::Present),
    ("enginehook_adapter::frame_start", Category::Present),
    ("enginehook_adapter::frame_marks", Category::Present),
    ("enginehook_adapter::device::frame", Category::Present),
    ("enginehook_adapter::dstorage", Category::Io),
    ("enginehook_d3d12::storage", Category::Io),
    ("enginehook_contract::open_failures", Category::Io),
    ("enginehook_contract::refusal", Category::Stop),
    ("enginehook_contract::sink", Category::Stop),
    ("enginehook_loader::report::crash", Category::Crash),
    ("enginehook_loader::report::crash_memory", Category::Crash),
    ("enginehook_loader::report::crash_driver", Category::Crash),
    ("enginehook_seam::panic", Category::Crash),
    ("enginehook_contract::watchdog", Category::Hang),
    ("enginehook_telemetry", Category::Perf),
    ("enginehook_loader::report::stacks", Category::Hang),
    // `OutputDebugString` from the title (target `title`).
    ("title", Category::Title),
    ("enginehook", Category::Boot),
    ("enginehook_host", Category::Boot),
    ("enginehook_loader", Category::Boot),
    ("enginehook_seam", Category::Boot),
    ("enginehook_adapter", Category::Boot),
    ("enginehook_d3d12", Category::Boot),
];

fn matches(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

/// The category of a `tracing` target, and the module part to print after
/// the tag. `<category>|<module>` (an [`elog!`](crate::elog) line) names its
/// category; a plain module path goes through [`MODULES`].
pub fn of_target(target: &str) -> (Category, &str) {
    if let Some((name, module)) = target.split_once('|')
        && let Some(category) = Category::from_name(name)
    {
        return (category, module);
    }
    let found = MODULES
        .iter()
        .filter(|(prefix, _)| matches(target, prefix))
        .max_by_key(|(prefix, _)| prefix.len())
        .map_or(Category::Misc, |(_, category)| *category);
    (found, target)
}

/// A level as an ordinal: 0 off, 1 error, 2 warn, 3 info, 4 debug, 5 trace.
pub type Level = u8;

pub const OFF: Level = 0;
pub const ERROR: Level = 1;
pub const WARN: Level = 2;
pub const INFO: Level = 3;
pub const DEBUG: Level = 4;
pub const TRACE: Level = 5;

pub fn level_from_name(name: &str) -> Option<Level> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "off" => OFF,
        "error" => ERROR,
        "warn" => WARN,
        "info" => INFO,
        "debug" => DEBUG,
        "trace" => TRACE,
        _ => return None,
    })
}

/// The level each category lets through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Levels([Level; CATEGORIES.len()]);

impl Levels {
    pub const fn all(level: Level) -> Self {
        Self([level; CATEGORIES.len()])
    }

    pub fn of(&self, category: Category) -> Level {
        self.0[category as usize]
    }

    /// `warn,texture=debug,pso=info`: a bare level is the default for every
    /// category not named; `name=level` sets one. The items it could not read
    /// are returned so the caller can name them once (never silently
    /// dropped). Stops, crashes and hangs never go below `error`: their lines
    /// are the reason the log exists.
    pub fn parse(spec: &str, default: Level) -> (Self, Vec<String>) {
        let mut base = default;
        let mut named: Vec<(Category, Level)> = Vec::new();
        let mut bad = Vec::new();
        for item in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match item.split_once('=') {
                None => match level_from_name(item) {
                    Some(level) => base = level,
                    None => bad.push(item.to_owned()),
                },
                Some((name, level)) => match (Category::from_name(name.trim()), level_from_name(level)) {
                    (Some(category), Some(level)) => named.push((category, level)),
                    _ => bad.push(item.to_owned()),
                },
            }
        }
        let mut levels = Self::all(base);
        for (category, level) in named {
            levels.0[category as usize] = level;
        }
        for always in [Category::Stop, Category::Crash, Category::Hang] {
            let slot = &mut levels.0[always as usize];
            *slot = (*slot).max(ERROR);
        }
        (levels, bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_paths_map_to_the_longest_prefix() {
        assert_eq!(of_target("enginehook_d3d12::texture::cpu").0, Category::Texture);
        assert_eq!(of_target("enginehook_d3d12::console::queue::present").0, Category::Present);
        assert_eq!(of_target("enginehook_d3d12::console::queue").0, Category::Queue);
        assert_eq!(of_target("enginehook_d3d12::console::queue::submit").0, Category::Queue);
        assert_eq!(of_target("enginehook_d3d12::pipeline::stage::stages").0, Category::Shader);
        assert_eq!(of_target("enginehook_d3d12::pipeline::make::create").0, Category::Pso);
        assert_eq!(of_target("enginehook_d3d12::device").0, Category::Boot);
        // A whole segment only: `leila_loaderx` is not `enginehook_loader`.
        assert_eq!(of_target("leila_loaderx").0, Category::Misc);
        assert_eq!(of_target("serde"), (Category::Misc, "serde"));
        // The app crate: `enginehook::run` is boot, `enginehook_d3d12` is not the app.
        assert_eq!(of_target("enginehook::run").0, Category::Boot);
    }

    /// A module that moves takes its category along: a prefix that names no
    /// module any more would leave its lines to the crate's own category.
    #[test]
    fn every_prefix_names_a_module() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        for (prefix, _) in MODULES {
            let mut parts = prefix.split("::");
            let package = crates.join(parts.next().unwrap().replace('_', "-")).join("src");
            let module = parts.collect::<std::path::PathBuf>();
            if module.as_os_str().is_empty() {
                continue;
            }
            let at = package.join(module);
            assert!(at.with_extension("rs").is_file() || at.join("mod.rs").is_file(), "{prefix}: {}", at.display());
        }
    }

    #[test]
    fn an_elog_target_names_its_category() {
        assert_eq!(of_target("texture|enginehook_d3d12::texture"), (Category::Texture, "enginehook_d3d12::texture"));
        assert_eq!(of_target("nope|x").0, Category::Misc);
    }

    #[test]
    fn levels_parse_per_category() {
        let (levels, bad) = Levels::parse("warn, texture=debug,pso=info,shader=loud,zzz=info,what", INFO);
        assert_eq!(levels.of(Category::Texture), DEBUG);
        assert_eq!(levels.of(Category::Pso), INFO);
        assert_eq!(levels.of(Category::List), WARN);
        assert_eq!(bad, ["shader=loud", "zzz=info", "what"]);
        let (off, _) = Levels::parse("off", INFO);
        assert_eq!(off.of(Category::Buffer), OFF);
        assert_eq!(off.of(Category::Stop), ERROR, "a stop is never filtered out");
        for c in CATEGORIES {
            assert_eq!(Category::from_name(c.name()), Some(c));
            assert_eq!(c.tag(), format!("[{}]", c.name()));
        }
    }
}
