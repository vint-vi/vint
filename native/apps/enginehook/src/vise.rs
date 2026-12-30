// VINT, 2026-12-30. Reviewed VISE 1.2.2 menus for supervised Windows play.
//! This path never searches for add-ons. It admits only the bundled VISE
//! core and the exact menu or custom selection staged by the desktop launcher.
mod custom;
mod luau;
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

include!(concat!(env!("OUT_DIR"), "/vise_sites.rs"));

const REVIEWED: &str = "d22a6887258e238743aa30fed1453e8aeda63efddf8790282e13bdfdc0c23c3b";
const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const IMAGE: usize = 184995840;
const SCRIPT: usize = 0x03de2550;
const SETTINGS: usize = 0x023a36d0;
const INI: &[u8] = b"[vise]\ntick_hz = 60\ngame_tick = frame\nenable_plugin_watch = false\nenable_luau_watch = false\nupdate_reminder = false\n";
const VICE_INI: &[u8] = b"[keys]\nreload_key=145\n";
const CORE: &[(&str, &str)] = &[
    (
        "vise_core.dll",
        "c173972b72d43285f98d5b63e18a8b9d8af7636cd6e74e2ccb8181e0e4ed3d30",
    ),
    (
        "ViceHook.dll",
        "45511facb8bb0454649ad224c31788ad0ef8f695a39b4ee2b5d97bf5fb3a2231",
    ),
    (
        "vise-bundle.json",
        "fa807525d7427a38b07b6e5e2354d83d889474b29a6084fdb6240843663e5780",
    ),
    (
        "profiles/1.0.2.1.json",
        "84c0dc3590a198d66a722e04473a06f295e120597c5ec6c398313260f387bda1",
    ),
    (
        "profiles/natives.1.0.2.1.json",
        "671a6a4145c56b24eaf6e1b1d37cbe48c12c0e766afe2819677f8a662c41ca30",
    ),
];
const MENU: (&str, &str) = (
    "plugins/vise-menu.asi",
    "5c75fed4d223f1a379bf2c8eafd0758a769540721a7d8db7f3e646747922557a",
);
const KEROSENE: (&str, &str) = (
    "plugins/Kerosene.asi",
    "335348ea0b443be24574f6a138d1695b9da120f1c2eb24f9baf3473f7a07940d",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Menu,
    Kerosene,
    Both,
    Custom([u8; 71]),
}

impl std::str::FromStr for Mode {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "menu" => Ok(Self::Menu),
            "kerosene" => Ok(Self::Kerosene),
            "both" => Ok(Self::Both),
            _ if s.strip_prefix("custom-").is_some_and(custom::valid_hash) => Ok(Self::Custom(
                s.as_bytes().try_into().map_err(|_| "invalid VISE digest")?,
            )),
            _ => Err("unknown VISE selection"),
        }
    }
}

impl Mode {
    pub(crate) fn key(&self) -> &str {
        match self {
            Self::Menu => "menu",
            Self::Kerosene => "kerosene",
            Self::Both => "both",
            Self::Custom(key) => std::str::from_utf8(key).expect("validated ASCII selection"),
        }
    }
    fn files(self) -> Vec<(&'static str, &'static str)> {
        let mut files = CORE.to_vec();
        if matches!(self, Self::Menu | Self::Both) {
            files.push(MENU);
        }
        if matches!(self, Self::Kerosene | Self::Both) {
            files.push(KEROSENE);
        }
        files
    }
}

pub(crate) struct Bundle {
    root: PathBuf,
    plugins: u32,
    kerosene: bool,
    scripts: usize,
    // Keep verified code and script folders open through VISE shutdown.
    _files: Vec<File>,
}

fn plain(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "VISE refuses linked paths"
    );
    Ok(())
}

fn pinned(path: &Path, hash: &str) -> Result<File> {
    let mut file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    ensure!(
        file.metadata()?.len() <= 16 << 20,
        "unexpected VISE file length"
    );
    let mut hasher = blake3::Hasher::new();
    std::io::copy(
        &mut Read::by_ref(&mut file).take((16 << 20) + 1),
        &mut hasher,
    )?;
    ensure!(
        hasher.finalize().to_hex().as_str() == hash,
        "unexpected VISE file contents"
    );
    Ok(file)
}

fn allowed_data(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    if p == "vise.log" || p == "vicehook.log" {
        return true;
    }
    if p.starts_with("plugins/vise-menu-") && p.ends_with(".json") && p.matches('/').count() == 1 {
        return true;
    }
    let permitted = p.starts_with("plugins/kerosene/")
        || p.starts_with("plugins/locales/")
        || p.starts_with("licenses/");
    permitted
        && [
            ".txt", ".log", ".json", ".png", ".ini", ".bmp", ".jpg", ".jpeg", ".gif",
        ]
        .iter()
        .any(|ext| p.ends_with(ext))
}

pub(crate) fn validate(data: &Path, mode: Mode) -> Result<Bundle> {
    ensure!(
        SITE_HASH == REVIEWED,
        "VISE needs a new review of the EngineHook site tables"
    );
    ensure!(data.is_absolute(), "VISE needs an absolute data folder");
    let parent = data.join("vise");
    let root = parent.join(mode.key());
    for dir in [data, &parent, &root] {
        plain(dir)?;
    }
    let mut held = Vec::new();
    let mut expected = mode.files();
    let mut selection = None;
    let mut scripts = 0;
    let mut plugins = (expected.len() - CORE.len()) as u32;
    let mut kerosene = expected.contains(&KEROSENE);
    if let Some(hash) = mode.key().strip_prefix("custom-") {
        for dir in [data, &parent, &root] {
            held.push(luau::directory(dir, false)?);
        }
        let custom = custom::Selection::read(&root, hash, &mut held)?;
        if custom.menu {
            expected.push(MENU);
        }
        if custom.kerosene {
            expected.push(KEROSENE);
        }
        kerosene = custom.kerosene;
        plugins = custom.plugins;
        scripts = custom.scripts;
        selection = Some(custom);
    }
    for item in walkdir::WalkDir::new(&root).follow_links(false) {
        let item = item?;
        plain(item.path())?;
        let name = item
            .path()
            .strip_prefix(&root)?
            .to_string_lossy()
            .replace('\\', "/");
        if item.file_type().is_dir() {
            if scripts > 0 {
                luau::guard(&name.to_ascii_lowercase(), item.path(), &mut held)?;
            }
            continue;
        }
        if let Some(ref mut chosen) = selection
            && chosen.check(&name, item.path(), &mut held)?
        {
            continue;
        }
        ensure!(
            expected.iter().any(|(p, _)| p.eq_ignore_ascii_case(&name))
                || name == "vise.ini"
                || name == "ViceHook.ini"
                || allowed_data(&name),
            "unreviewed file in VISE folder: {name}"
        );
    }
    if let Some(chosen) = selection {
        chosen.complete()?;
    }
    for (name, hash) in expected {
        held.push(
            pinned(&root.join(name), hash).with_context(|| format!("verify bundled {name}"))?,
        );
    }
    let ini = if scripts > 0 { luau::INI } else { INI };
    for (name, bytes) in [("vise.ini", ini), ("ViceHook.ini", VICE_INI)] {
        held.push(
            pinned(&root.join(name), blake3::hash(bytes).to_hex().as_str())
                .with_context(|| format!("verify launcher-managed {name}"))?,
        );
    }
    Ok(Bundle {
        root,
        plugins,
        kerosene,
        scripts,
        _files: held,
    })
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

// VISE 1.2.2 core_runtime.h, including script discovery status. No plugin function is called directly.
#[repr(C)]
#[derive(Default)]
struct Status {
    size: u32,
    state: i32,
    loaded: u32,
    failed: u32,
    base: u64,
    ticks: u64,
    luau_watch_active: u32,
    reserved: u32,
}
const _: () = assert!(size_of::<Status>() == 40);

struct Core {
    set_image: unsafe extern "system" fn(*const std::ffi::c_void, u64),
    bootstrap: unsafe extern "system" fn(*const u16) -> i32,
    status: unsafe extern "system" fn(*mut Status) -> i32,
    shutdown: unsafe extern "system" fn(),
}

impl Core {
    fn open(bundle: &Bundle) -> Result<Self> {
        let exe = std::env::current_exe()?;
        let dir = exe.parent().context("missing runner directory")?;
        for file in ["vise_core.dll", "ViceHook.dll", "vise.ini"] {
            ensure!(
                !dir.join(file).try_exists()?,
                "remove conflicting {file} beside the native runner"
            );
            // SAFETY: temporary name lives through this lookup.
            ensure!(
                unsafe { GetModuleHandleW(wide(Path::new(file)).as_ptr()) }.is_null(),
                "another VISE runtime is already active"
            );
        }
        let path = wide(&bundle.root.join("vise_core.dll"));
        // SAFETY: full pinned path, held open, no search of working directory.
        // Keep it loaded. Its plugin threads and registered callbacks live to exit.
        let dll = unsafe {
            LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        ensure!(
            !dll.is_null(),
            "load VISE 1.2.2: {}",
            std::io::Error::last_os_error()
        );
        macro_rules! entry {
            ($name:literal, $t:ty) => {{
                // SAFETY: exact exports and signatures in the pinned x64 ABI.
                let raw = unsafe { GetProcAddress(dll, concat!($name, "\0").as_ptr()) }
                    .context(concat!("missing ", $name))?;
                unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(raw) }
            }};
        }
        Ok(Self {
            set_image: entry!(
                "vise_core_set_game_image",
                unsafe extern "system" fn(*const std::ffi::c_void, u64)
            ),
            bootstrap: entry!(
                "vise_core_bootstrap",
                unsafe extern "system" fn(*const u16) -> i32
            ),
            status: entry!(
                "vise_core_get_status",
                unsafe extern "system" fn(*mut Status) -> i32
            ),
            shutdown: entry!("vise_core_shutdown", unsafe extern "system" fn()),
        })
    }

    fn wait(&self, base: usize, expected: u32, scripts: usize) -> Result<()> {
        let begin = Instant::now();
        loop {
            let mut status = Status {
                size: size_of::<Status>() as u32,
                ..Default::default()
            };
            // SAFETY: status is a writable full 1.2.2 status structure.
            ensure!(
                unsafe { (self.status)(&mut status) } == 1,
                "VISE status unavailable"
            );
            if status.accepted(base, expected, scripts)? {
                return Ok(());
            }
            ensure!(
                begin.elapsed() < Duration::from_secs(20),
                "VISE startup timed out before title entry"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Status {
    fn accepted(&self, base: usize, expected: u32, scripts: usize) -> Result<bool> {
        if self.state == 1 {
            return Ok(false);
        }
        ensure!(
            self.state == 2 && self.base == base as u64,
            "VISE failed to recognize the mapped game"
        );
        ensure!(
            self.failed == 0 && self.loaded == expected,
            "VISE plugin mismatch (loaded {}, failed {}, expected {expected})",
            self.loaded,
            self.failed
        );
        ensure!(
            self.size as usize == size_of::<Status>()
                && self.luau_watch_active == u32::from(scripts > 0),
            "VISE Luau script discovery mismatch ({} active, {scripts} selected)",
            self.luau_watch_active
        );
        Ok(true)
    }
}

// Read the current process's own title mapping before its first instruction.
// Some PE regions have no read access. A short or failed read refuses boot.
fn bytes(base: usize, rva: usize, len: usize) -> Result<Vec<u8>> {
    use windows_sys::Win32::System::{
        Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess,
    };
    ensure!(
        rva.checked_add(len).is_some_and(|n| n <= IMAGE),
        "invalid site bounds"
    );
    let mut buf = vec![0; len];
    let mut got = 0;
    let addr = base.checked_add(rva).context("site address overflow")?;
    // SAFETY: OS checks the readable range. The output holds exactly len bytes.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            addr as *const _,
            buf.as_mut_ptr().cast(),
            len,
            &mut got,
        )
    };
    ensure!(ok != 0 && got == len, "unreadable native site at {rva:#x}");
    Ok(buf)
}

fn fingerprint(base: usize) -> Result<blake3::Hash> {
    let mut h = blake3::Hasher::new();
    for &(rva, len, _) in SITES {
        h.update(&bytes(base, rva, len)?);
    }
    // VINT weather hooks may own sites beyond EngineHook's static table.
    for (rva, len) in enginehook_adapter::boot::weather_sites() {
        h.update(&bytes(base, rva, len)?);
    }
    Ok(h.finalize())
}

fn check_sites() -> Result<()> {
    for &(at, len, tab) in SITES {
        let end = at.checked_add(len).context("invalid site")?;
        ensure!(end <= IMAGE && len > 0, "invalid EngineHook site");
        for (start, size) in [
            (SCRIPT, 19),
            (SETTINGS, 13),
            (0x0375d280, 12),
            (0x03e95141, 3),
        ] {
            ensure!(
                tab || at >= start + size || end <= start,
                "VISE overlaps an EngineHook site at {at:#x}"
            );
        }
    }
    Ok(())
}

// Keep the game mapping alive until the VISE worker has released it.
pub(crate) struct Active {
    core: Core,
    _bundle: Bundle,
}
impl Drop for Active {
    fn drop(&mut self) {
        // SAFETY: the core DLL remains loaded and bootstrap succeeded.
        unsafe { (self.core.shutdown)() };
    }
}

pub(crate) fn start(
    data: &Path,
    mode: Mode,
    image: &str,
    base: usize,
    size: usize,
) -> Result<Active> {
    ensure!(
        image == BUILD && size == IMAGE && base != 0,
        "VISE requires the reviewed title build"
    );
    check_sites()?;
    let bundle = validate(data, mode)?;
    let before = fingerprint(base)?;
    let core = Core::open(&bundle)?;
    let root = wide(&bundle.root);
    // SAFETY: after native setup, before entry, with the mapping alive for
    // the entire game. VISE takes its own copy of the absolute directory.
    unsafe {
        (core.set_image)(base as *const _, size as u64);
        ensure!(
            (core.bootstrap)(root.as_ptr()) == 1,
            "VISE bootstrap refused"
        );
    }
    let ready = core
        .wait(base, bundle.plugins, bundle.scripts)
        .and_then(|_| {
            ensure!(
                fingerprint(base)? == before,
                "a VISE plugin changed an EngineHook site"
            );
            Ok(())
        });
    if let Err(error) = ready {
        // The game has never started. Stop the worker before returning so
        // that nothing can poll a title mapping during its destruction.
        unsafe { (core.shutdown)() };
        bail!(
            "VISE stopped before game entry: {error:#}. Check native-data/vise/{}/vise.log",
            mode.key()
        );
    }
    tracing::info!(
        plugins = mode.key(),
        selected_scripts = bundle.scripts,
        "VISE 1.2.2 active, native sites unchanged"
    );
    if bundle.kerosene {
        enginehook_hle::modules::lifecycle::reserve_kerosene_key();
    }
    Ok(Active {
        core,
        _bundle: bundle,
    })
}

#[cfg(test)]
mod tests;
