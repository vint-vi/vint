use enginehook_telemetry::entry::{Area, timed};

use super::*;

#[test]
fn disable_thread_library_calls_accepts_pseudo_modules() {
    let module = GetModuleHandleA(c"xgameruntime.dll".as_ptr().cast());
    assert!(!module.is_null());
    assert_eq!(DisableThreadLibraryCalls(module), 1);
    assert_eq!(DisableThreadLibraryCalls(std::ptr::null_mut()), 0);
}

#[test]
fn seen_logs_each_value_once_and_caps_quietly_or_loudly() {
    let quiet: super::seen::Seen<2> = super::seen::Seen::new(false);
    assert!(quiet.first(0));
    assert!(!quiet.first(0));
    assert!(quiet.first(u64::MAX));
    assert!(!quiet.first(u64::MAX));
    assert!(quiet.first(7));
    assert!(!quiet.first(9), "full and quiet");
    let loud: super::seen::Seen<1> = super::seen::Seen::new(true);
    assert!(loud.first(1));
    assert!(loud.first(2) && loud.first(2), "full and loud");
    assert!(!loud.first(1));
}

#[cfg(windows)]
#[test]
fn module_handle_ex_finds_title_images_by_address() {
    let mut image = vec![0u8; 0x2000];
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    image[0xd0..0xd4].copy_from_slice(&0x2000u32.to_le_bytes());
    let base = image.as_ptr() as usize;
    runtime::set_image_path(base, std::path::Path::new("fake_title.dll"));
    let mut out = std::ptr::null_mut();
    let inside = (base + 0x1234) as *const u16;
    assert_eq!(GetModuleHandleExW(FROM_ADDRESS | 2, inside, &mut out), 1);
    assert_eq!(out as usize, base);
    out = std::ptr::null_mut();
    assert_eq!(GetModuleHandleExA(0, c"fake_title.dll".as_ptr().cast(), &mut out), 1);
    assert_eq!(out as usize, base, "by name");
    let past = (base + 0x2000) as *const u8;
    assert_eq!(GetModuleHandleExA(FROM_ADDRESS, past, &mut out), 0);
    runtime::forget_image(base);
}

#[test]
fn no_title_thread_waits_for_idle_processors() {
    let given: Vec<i32> = [-15, -2, -1, 0, 1, 2, 15]
        .into_iter()
        .map(title_priority)
        .collect();
    assert_eq!(given, [-1, -1, -1, 0, 1, 2, 15]);
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
    std::thread::spawn(|| {
        let thread = unsafe { GetCurrentThread() };
        assert_eq!(SetThreadPriority(thread, -15), 1);
        assert_eq!(unsafe { GetThreadPriority(thread) }, -1);
    })
    .join()
    .unwrap();
}

#[test]
fn title_images_report_their_original_path() {
    let base = 0x7000_0000_0000;
    runtime::set_image_path(base, std::path::Path::new(r"C:\title\game.exe"));
    let module = base as *mut c_void;
    let mut buf = [0xFFFFu16; 32];
    let n = GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32);
    assert_eq!(
        String::from_utf16_lossy(&buf[..n as usize]),
        r"C:\title\game.exe"
    );
    assert_eq!(buf[n as usize], 0);

    let mut small = [0u8; 4];
    assert_eq!(GetModuleFileNameA(module, small.as_mut_ptr(), 4), 4);
    assert_eq!(&small, &[b'C', b':', b'\\', 0]);
}

#[cfg(windows)]
#[test]
fn a_module_name_that_fits_clears_the_last_error() {
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    let last_error = || unsafe { GetLastError() };
    let stale = || unsafe { SetLastError(ERROR_INSUFFICIENT_BUFFER) };
    let base = 0x7200_0000_0000;
    runtime::set_image_path(base, std::path::Path::new(r"C:\title\game.exe"));
    let module = base as *mut c_void;
    let (mut wide, mut narrow) = ([0u16; 512], [0u8; 512]);
    stale();
    assert_eq!(GetModuleFileNameW(module, wide.as_mut_ptr(), 512), 17);
    assert_eq!(last_error(), 0, "a title image, wide");
    stale();
    assert_eq!(GetModuleFileNameA(module, narrow.as_mut_ptr(), 512), 17);
    assert_eq!(last_error(), 0, "a title image, narrow");
    stale();
    assert_eq!(GetModuleFileNameA(module, narrow.as_mut_ptr(), 18), 17);
    assert_eq!(last_error(), 0);
    assert_eq!(GetModuleFileNameA(module, narrow.as_mut_ptr(), 17), 17);
    assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
}

#[test]
fn the_title_gets_its_own_arguments() {
    let read = |made: &TitleArgv| {
        unsafe {
            let (count, list) = (*made.count.get() as usize, *made.list.get());
            assert!((*list.add(count)).is_null());
            (0..count)
                .map(|i| CStr::from_ptr(*list.add(i)).to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    let some = title_argv("enginehook.exe", &["-skipToIIS".into(), "-x=1".into()]);
    assert_eq!(read(&some), ["enginehook.exe", "-skipToIIS", "-x=1"]);
    assert_eq!(read(&title_argv("enginehook.exe", &[])), ["enginehook.exe"]);
    assert_eq!(__p___argc(), __p___argc());
    unsafe { assert_eq!((*__p___argc(), (**__p___argv()).is_null()), (1, false)) };
}

fn w(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
#[test]
fn the_command_line_reads_back_as_the_title_arguments() {
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
    let split = |line: &[u16]| -> Vec<String> {
        let mut count = 0;
        unsafe {
            let list = CommandLineToArgvW(line.as_ptr(), &mut count);
            assert!(!list.is_null());
            let args = (0..count as usize).map(|i| wide(*list.add(i))).collect();
            windows_sys::Win32::Foundation::LocalFree(list.cast());
            args
        }
    };
    let program = r"C:\Program Files\leila\enginehook.exe";
    #[rustfmt::skip]
    let args: Vec<String> = [
        "-skipToIIS", "", "a b", "say \"hi\"", r"C:\dir\", r"C:\dir with space\",
        r"back\\slash", r#"x\"y"#, "tab\there", r"trailing\\",
    ]
    .map(String::from)
    .into();
    let line = command_line(program, &args);
    let mut expected = vec![program.to_owned()];
    expected.extend(args.iter().cloned());
    assert_eq!(split(&w(&line)), expected, "{line}");
    assert_eq!(command_line("enginehook.exe", &[]), "enginehook.exe");

    assert_eq!(GetCommandLineA(), GetCommandLineA());
    assert_eq!(GetCommandLineW(), GetCommandLineW());
    let (narrow, wide_line) = unsafe { (CStr::from_ptr(GetCommandLineA()), GetCommandLineW()) };
    let given = split(&w(&wide(wide_line)));
    assert_eq!(split(&w(narrow.to_str().unwrap())), given);
    let argv: Vec<String> = unsafe {
        let list = *__p___argv();
        (0..*__p___argc() as usize)
            .map(|i| CStr::from_ptr(*list.add(i)).to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(given, argv);
    for ours in ["play", "--res", "--dlss", "--fps"] {
        assert!(!given[1..].iter().any(|a| a == ours), "{ours} in {given:?}");
    }
    let dll = "api-ms-win-core-processenvironment-l1-1-0.dll";
    assert_eq!(
        crate::registry::lookup(dll, "GetCommandLineA"),
        Some(timed(Area::Kernel, GetCommandLineA as *const () as usize))
    );
}

#[cfg(windows)]
#[test]
fn the_narrow_command_line_is_in_the_ansi_code_page() {
    use windows_sys::Win32::Globalization::{
        CP_ACP, GetACP, MultiByteToWideChar, WideCharToMultiByte,
    };
    let line = command_line(r"C:\enginehook.exe", &["-name=Zoë".into(), "日本".into()]);
    let wide = w(&line);
    let narrow = host::ansi(&wide);
    let (mut expected, mut defaulted) = (vec![0u8; 256], 0);
    let null = std::ptr::null();
    let len = unsafe {
        let out = expected.as_mut_ptr();
        WideCharToMultiByte(CP_ACP, 0, wide.as_ptr(), -1, out, 256, null, &mut defaulted)
    };
    assert!(len > 0);
    expected.truncate(len as usize - 1);
    assert_eq!(narrow.as_bytes(), expected, "as the host encodes it");
    if unsafe { GetACP() } != 65001 {
        assert_ne!(narrow.as_bytes(), line.as_bytes(), "not UTF-8");
    }
    if defaulted == 0 {
        let mut back = vec![0u16; 256];
        let len = unsafe {
            let out = back.as_mut_ptr();
            MultiByteToWideChar(CP_ACP, 0, narrow.as_ptr().cast(), -1, out, 256)
        };
        assert_eq!(&back[..len as usize], wide, "round trip");
    }
    let ascii = r#"C:\enginehook.exe -skipToIIS "a b""#;
    assert_eq!(host::ansi(&w(ascii)).as_bytes(), ascii.as_bytes());
    assert_eq!(host::ansi(&w("a\0b")).as_bytes(), b"a");
}

#[cfg(windows)]
#[test]
fn host_lookups_by_name_get_our_overrides() {
    let kernel32 = GetModuleHandleW(w("kernel32.dll").as_ptr());
    assert!(!kernel32.is_null());
    let ours = crate::registry::lookup("kernel32.dll", "CreateFileW").unwrap();
    assert_eq!(
        GetProcAddress(kernel32, c"CreateFileW".as_ptr().cast()) as usize,
        ours
    );
    let host = host::get_proc_address(kernel32, c"GetTickCount".as_ptr().cast());
    assert!(!host.is_null());
    assert_eq!(
        GetProcAddress(kernel32, c"GetTickCount".as_ptr().cast()),
        host
    );
    assert!(LoadLibraryW(w("wininet.dll").as_ptr()).is_null());
    assert!(LoadLibraryA(c"C:\\Windows\\System32\\urlmon".as_ptr().cast()).is_null());
    assert!(GetModuleHandleW(w("WININET.DLL").as_ptr()).is_null());
    assert_eq!(
        unsafe { windows_sys::Win32::Foundation::GetLastError() },
        ERROR_MOD_NOT_FOUND
    );
    assert!(!LoadLibraryW(w("kernel32").as_ptr()).is_null());
    let ws2 = LoadLibraryW(w("ws2_32.dll").as_ptr());
    assert_eq!(
        GetProcAddress(ws2, 4 as *const u8) as usize,
        crate::registry::lookup("ws2_32.dll", "connect").unwrap()
    );
    let sys32 = system32_dir().expect("System32 resolved from kernel32.dll");
    let sys_kernel32 = format!(r"{sys32}\kernel32.dll");
    assert_eq!(LoadLibraryW(w(&sys_kernel32).as_ptr()), kernel32);
    let verbatim_kernel32 = format!(r"\\?\{sys_kernel32}");
    assert_eq!(GetModuleHandleW(w(&verbatim_kernel32).as_ptr()), kernel32);
    let as_data = LoadLibraryExW(w("kernel32.dll").as_ptr(), std::ptr::null_mut(), 0x2);
    assert!(!as_data.is_null());
    assert_eq!(FreeLibrary(as_data), 1);
}

#[cfg(windows)]
#[test]
fn load_library_refuses_paths_outside_system32() {
    let dir = tempfile::tempdir().unwrap();
    let planted_wildcard = dir.path().join("vcruntime140_hijack.dll");
    let planted_exact = dir.path().join("dbghelp.dll");
    std::fs::copy(r"C:\Windows\System32\version.dll", &planted_wildcard).unwrap();
    std::fs::copy(r"C:\Windows\System32\version.dll", &planted_exact).unwrap();

    let sys32 = system32_dir().expect("System32 resolved from kernel32.dll");
    let bad_paths = [
        planted_wildcard.to_string_lossy().into_owned(),
        planted_exact.to_string_lossy().into_owned(),
        r"\\127.0.0.1\share\cabinet.dll".to_owned(),
        r"//127.0.0.1/share/cabinet.dll".to_owned(),
        r"vcruntime140\..\ws2_32.dll".to_owned(),
        r"vcruntime140/../wininet.dll".to_owned(),
        r".\dbghelp.dll".to_owned(),
        r"C:dbghelp.dll".to_owned(),
        format!(r"{sys32}\..\System32\kernel32.dll"),
        format!(r"{sys32}\kernel32.dll:stream"),
    ];
    for path in &bad_paths {
        assert!(
            LoadLibraryW(w(path).as_ptr()).is_null(),
            "LoadLibraryW should refuse {path}"
        );
        assert_eq!(
            unsafe { windows_sys::Win32::Foundation::GetLastError() },
            ERROR_MOD_NOT_FOUND,
            "{path}"
        );
        let narrow = std::ffi::CString::new(path.as_str()).unwrap();
        assert!(
            LoadLibraryA(narrow.as_ptr().cast()).is_null(),
            "LoadLibraryA should refuse {path}"
        );
        assert!(
            GetModuleHandleW(w(path).as_ptr()).is_null(),
            "GetModuleHandleW should refuse {path}"
        );
    }
}

#[cfg(windows)]
#[test]
fn host_lookups_by_name_get_overrides_served_under_api_sets() {
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW as HostLoadLibraryW;
    let lookup = |dll, name| crate::registry::lookup(dll, name).unwrap();
    let window_set = "ext-ms-win-rtcore-ntuser-window-l1-1-0.dll";
    let window = lookup(window_set, "CreateWindowExW");
    let user32 = unsafe { HostLoadLibraryW(w("user32.dll").as_ptr()) };
    assert!(!user32.is_null());
    let proc = |module, name: &CStr| GetProcAddress(module, name.as_ptr().cast()) as usize;
    assert_eq!(proc(user32, c"CreateWindowExW"), window);
    let api_set = LoadLibraryW(w(window_set).as_ptr());
    assert_eq!(api_set, user32);
    let host = host::get_proc_address(user32, c"GetSystemMetrics".as_ptr().cast());
    assert!(!host.is_null());
    assert_eq!(proc(user32, c"GetSystemMetrics"), host as usize);
    assert!(LoadLibraryW(w("user32.dll").as_ptr()).is_null());
}

#[test]
fn title_dlls_and_pseudo_modules_are_found_by_name() {
    let base = 0x7100_0000_0000usize;
    runtime::set_image_path(base, std::path::Path::new(r"C:\title\Mapped.dll"));
    runtime::set_title_dll_loader(Box::new(|file| match file {
        "late.dll" => Ok(Some(0x7200_0000_0000)),
        "broken.dll" => Err("bad image".into()),
        _ => Ok(None),
    }));
    let mapped = base as *mut c_void;
    assert_eq!(GetModuleHandleW(w("MAPPED").as_ptr()), mapped);
    assert_eq!(GetModuleHandleA(c"sub\\mapped.dll".as_ptr().cast()), mapped);
    assert_eq!(LoadLibraryW(w("mapped.dll").as_ptr()), mapped);
    assert_eq!(FreeLibrary(mapped), 1, "title images stay loaded");

    assert!(GetModuleHandleW(w("late.dll").as_ptr()).is_null());
    assert_eq!(
        LoadLibraryA(c"late".as_ptr().cast()) as usize,
        0x7200_0000_0000
    );
    assert!(LoadLibraryA(c"broken.dll".as_ptr().cast()).is_null());
    let data = LoadLibraryExW(w("late.dll").as_ptr(), std::ptr::null_mut(), 0x2);
    assert_ne!(data as usize, 0x7200_0000_0000);

    let runtime = LoadLibraryA(c"xgameruntime.dll".as_ptr().cast());
    assert!(!runtime.is_null());
    assert_eq!(GetModuleHandleW(w("XGameRuntime.dll").as_ptr()), runtime);
}

#[cfg(windows)]
#[test]
fn a_title_dll_not_loaded_yet_is_not_refused() {
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    let folder = tempfile::tempdir().unwrap();
    let name = "amd_fidelityfx_upscaler_xbox.dll";
    std::fs::write(folder.path().join(name), b"").unwrap();
    std::fs::create_dir(folder.path().join("folder.dll")).unwrap();
    let dir = Some(folder.path());
    assert_eq!(resolve(name, Ask::Probe, dir), Found::NotLoaded);
    let upper = dll_file("AMD_FidelityFX_Upscaler_Xbox");
    assert_eq!(resolve(&upper, Ask::Probe, dir), Found::NotLoaded);
    let refused = |file, dir| resolve(file, Ask::Probe, dir) == Found::Refused;
    assert!(refused("folder.dll", dir), "a folder");
    assert!(refused(name, None), "no title yet");
    assert_eq!(resolve("wininet.dll", Ask::Probe, dir), Found::Refused);
    assert_eq!(resolve(name, Ask::Load, dir), Found::Refused);

    unsafe { SetLastError(0) };
    assert!(matches!(answer(name, Found::NotLoaded), ModuleLookup::Resolved(p) if p.is_null()));
    assert_eq!(unsafe { GetLastError() }, ERROR_MOD_NOT_FOUND);
    assert!(!REFUSED.contains(name_key(&name.to_ascii_lowercase())));
    assert!(matches!(answer("kernel32.dll", Found::Host), ModuleLookup::Host(_)));
}

#[cfg(windows)]
#[test]
fn title_dlls_load_as_data_from_the_title_folder() {
    use windows_sys::Win32::Foundation::FreeLibrary as HostFreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::FindResourceW;
    let folder = tempfile::tempdir().unwrap();
    let system = std::env::var_os("SystemRoot").unwrap();
    let source = std::path::Path::new(&system).join(r"System32\version.dll");
    let name = "title_resources.dll";
    std::fs::copy(source, folder.path().join(name)).unwrap();
    let dir = Some(folder.path());
    let path = folder.path().join(name);
    for flags in [0x2, 0x20, 0x40, 0x22] {
        let found = resolve(name, Ask::library(flags), dir);
        assert_eq!(found, Found::DataFile(path.clone(), flags));
    }
    assert_eq!(Ask::library(0x8), Ask::Load);
    assert_eq!(resolve(name, Ask::Load, dir), Found::Refused);
    assert_eq!(resolve(name, Ask::Probe, dir), Found::NotLoaded);
    assert_eq!(resolve("wininet.dll", Ask::Data(0x2), dir), Found::Refused);

    let found = resolve(name, Ask::library(0x20), dir);
    let ModuleLookup::Resolved(module) = answer(name, found) else { panic!("a data file is loaded") };
    assert!(!module.is_null());
    let id = |n: usize| std::ptr::without_provenance::<u16>(n);
    unsafe {
        assert!(!FindResourceW(module, id(1), id(16)).is_null());
        assert_ne!(HostFreeLibrary(module), 0);
    }
}

#[test]
fn a_title_image_name_into_no_buffer() {
    let base = 0x7300_0000_0000;
    runtime::set_image_path(base, std::path::Path::new(r"C:\title\game.exe"));
    let module = base as *mut c_void;
    assert_eq!(GetModuleFileNameW(module, std::ptr::null_mut(), 0), 0);
    assert_eq!(GetModuleFileNameA(module, std::ptr::null_mut(), 0), 0);
    #[cfg(windows)]
    {
        let last = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        assert_eq!(last, ERROR_INSUFFICIENT_BUFFER);
    }
}
