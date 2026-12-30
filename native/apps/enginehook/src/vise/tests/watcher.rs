// VINT, 2026-12-30. Offline VISE 1.2.2 Luau discovery with the real pinned
// interpreter and a script-tick-only host. No title, renderer or other ASIs.
use super::*;
use std::ffi::c_void;
use std::ptr::null_mut;

#[repr(C)]
struct View(*const u8, usize);
impl View {
    fn new(s: &str) -> Self {
        Self(s.as_ptr(), s.len())
    }
    fn bytes(&self) -> &[u8] {
        if self.1 == 0 {
            return &[];
        }
        // SAFETY: the plugin lends this view for the duration of a callback.
        unsafe { std::slice::from_raw_parts(self.0, self.1) }
    }
}

type Tick = unsafe extern "C" fn(*mut c_void, f64);

#[derive(Default)]
struct State {
    registered: Option<(Tick, *mut c_void)>,
    lines: Vec<String>,
}

// VISE sdk/include/vise.h v1.11. Only script_tick is advertised.
#[repr(C)]
struct Host {
    size: u32,
    major: u16,
    minor: u16,
    state: *mut State,
    log: unsafe extern "C" fn(*mut State, i32, View),
    register: unsafe extern "C" fn(*mut State, Tick, *mut c_void, *mut u64) -> i32,
    unregister: unsafe extern "C" fn(*mut State, u64) -> i32,
    query: unsafe extern "C" fn(*mut State, View, *mut i32) -> i32,
    unused: [usize; 24],
}
const _: () = assert!(size_of::<Host>() == 240);

unsafe extern "C" fn log(state: *mut State, _: i32, text: View) {
    // SAFETY: the host state lives through shutdown. Callbacks are synchronous.
    unsafe {
        (*state)
            .lines
            .push(String::from_utf8_lossy(text.bytes()).into_owned())
    }
}
unsafe extern "C" fn register(
    state: *mut State,
    tick: Tick,
    arg: *mut c_void,
    id: *mut u64,
) -> i32 {
    // SAFETY: one valid output vise_handle_t and the live host state.
    unsafe {
        (*state).registered = Some((tick, arg));
        id.write_unaligned(1 | (1 << 32));
    }
    0
}
unsafe extern "C" fn unregister(state: *mut State, _: u64) -> i32 {
    // SAFETY: state remains live through the synchronous shutdown.
    unsafe {
        (*state).registered = None;
    }
    0
}
unsafe extern "C" fn query(_: *mut State, key: View, present: *mut i32) -> i32 {
    // SAFETY: the plugin supplies one writable capability result.
    unsafe {
        *present = i32::from(key.bytes() == b"script_tick");
    }
    0
}

pub(super) fn exercise(bundle: &Bundle) {
    // Never execute a user's scripts. Validate the exact two test inputs and
    // their only import under the launcher's held, sealed selection.
    let folder = bundle.root.join("selected/scripts");
    assert_eq!(bundle.scripts, 2);
    for (name, text) in [
        (
            "sample.luau",
            r#"assert(require("sample") == 2) vise.log("VINT loaded module")"#,
        ),
        ("user.luau", r#"vise.log("VINT second script")"#),
        ("lib/sample.luau", "return 2"),
    ] {
        assert_eq!(fs::read_to_string(folder.join(name)).unwrap(), text);
    }
    let dll = wide(&bundle.root.join("plugins/vise-luau.asi"));
    // SAFETY: validated by Selection::read's pinned hash. Dependencies may
    // come only from System32. Keep the module loaded for the test process.
    let plugin = unsafe { LoadLibraryExW(dll.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    assert!(!plugin.is_null(), "{}", std::io::Error::last_os_error());
    macro_rules! entry {
        ($name:literal, $t:ty) => {{
            // SAFETY: the pinned VISE headers declare these x64 C signatures.
            unsafe {
                let ptr = GetProcAddress(plugin, concat!($name, "\0").as_ptr()).unwrap();
                std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(ptr)
            }
        }};
    }
    let init = entry!(
        "vise_plugin_init",
        unsafe extern "C" fn(*const Host, *mut u64) -> i32
    );
    let watch = entry!(
        "vise_luau_watch_directory_with_root",
        unsafe extern "C" fn(View, View) -> i32
    );
    let stop = entry!("vise_plugin_shutdown", unsafe extern "C" fn(*const Host));
    let mut state = State::default();
    let host = Host {
        size: size_of::<Host>() as u32,
        major: 1,
        minor: 11,
        state: &mut state,
        log,
        register,
        unregister,
        query,
        unused: [0; 24],
    };
    let mut plugin_info = [0u64; 7]; // vise_plugin_info_v1
    // SAFETY: host, state, plugin metadata and strings live across all calls.
    // Deliver just the synthetic ticks. No other interfaces are available.
    unsafe {
        assert_eq!(init(&host, plugin_info.as_mut_ptr()), 0);
        let rc = watch(
            View::new(folder.to_str().unwrap()),
            View::new(bundle.root.to_str().unwrap()),
        );
        if rc == 0
            && let Some((tick, arg)) = state.registered
        {
            for _ in 0..6 {
                tick(arg, 0.3);
                if state.lines.iter().any(|s| s.contains("VINT loaded module")) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(260));
            }
        }
        stop(&host);
        assert_eq!(rc, 0, "{:?}", state.lines);
    }
    assert!(state.registered.is_none());
    for expected in ["VINT second script", "VINT loaded module"] {
        assert!(
            state.lines.iter().any(|s| s.contains(expected)),
            "{:?}",
            state.lines
        );
    }
}
