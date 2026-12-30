use enginehook_telemetry::entry::{Area, timed};

use super::*;

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[test]
fn mount_in_rejects_failed_host_drive_query() {
    let existing = vec![(u16::from(b'Y'), root_wide(Path::new(r"C:\existing")))];
    let mut drives = existing.clone();

    assert_eq!(mount_in(&mut drives, Path::new(r"C:\new"), || 0), None);
    assert_eq!(drives, existing);
}

#[test]
fn mount_in_uses_only_d_through_z() {
    let root = Path::new(r"C:\new");
    for host in [0x03ff_ffff, 0x03ff_fff8] {
        let mut drives = Vec::new();
        assert_eq!(mount_in(&mut drives, root, || host), None);
        assert!(drives.is_empty());
    }
}

#[test]
fn mount_in_chooses_highest_free_letter_and_reuses_mounts() {
    let mut drives = Vec::new();
    let first = Path::new(r"C:\first");
    let second = Path::new(r"C:\second");
    let host = || 1 << (b'C' - b'A');

    assert_eq!(mount_in(&mut drives, first, host), Some('Z'));
    assert_eq!(mount_in(&mut drives, second, host), Some('Y'));
    let cached = mount_in(&mut drives, first, || panic!("queried host drives"));
    assert_eq!(cached, Some('Z'));
    assert_eq!(
        drives,
        [
            (u16::from(b'Z'), root_wide(first)),
            (u16::from(b'Y'), root_wide(second)),
        ]
    );
}

#[test]
fn kernel_reads_reach_the_buffer() {
    use std::os::windows::io::AsRawHandle;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.bin");
    std::fs::write(&path, b"0123456789").unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let (mut out, mut n) = ([0u8; 10], 0);
    let handle = file.as_raw_handle().cast();
    assert_ne!(ReadFile(handle, out.as_mut_ptr(), 10, &mut n, std::ptr::null_mut()), 0);
    assert_eq!((&out, n), (b"0123456789", 10));
}

#[test]
fn fread_reads_beside_in_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.bin");
    let bytes: Vec<u8> = (0..(5 << 19) + 1).map(|i| (i * 7 + i / 251) as u8).collect();
    std::fs::write(&path, &bytes).unwrap();
    let fclose = host!("ucrtbase.dll", "fclose": extern "C" fn(File) -> i32);
    let open = || {
        let f = _wfopen(w(&path.to_string_lossy()).as_ptr(), w("rb").as_ptr());
        assert!(!f.is_null());
        f
    };

    let f = open();
    let mut out = vec![0xaau8; bytes.len() + 64];
    let items = fread(out.as_mut_ptr(), 3, out.len() / 3, f);
    assert_eq!(items, bytes.len() / 3);
    assert_eq!(&out[..bytes.len()], &bytes[..], "the partial last item's bytes too");
    assert!(out[bytes.len()..].iter().all(|&b| b == 0xaa), "nothing past what was read");
    fclose(f);

    let f = open();
    let mut a = vec![0u8; 1000];
    let mut b = vec![0u8; (1 << 20) + 5];
    assert_eq!(fread(a.as_mut_ptr(), 1000, 1, f), 1);
    assert_eq!(fread(b.as_mut_ptr(), 1, b.len(), f), b.len());
    assert_eq!(a, bytes[..1000]);
    assert_eq!(b, bytes[1000..1000 + b.len()]);
    fclose(f);
}

fn text(v: &[u16]) -> String {
    String::from_utf16_lossy(&v[..v.len() - 1])
}

#[test]
fn crash_report_files_are_registered_by_their_host_path() {
    let dir = tempfile::tempdir().unwrap();
    let letter = mount(dir.path()).unwrap();
    let host = dir.path().join("title.log");
    std::fs::write(&host, b"log").unwrap();
    type Unregister = extern "system" fn(*const u16) -> i32;
    let unregister = crate::host::function("kernel32.dll", "WerUnregisterFile").unwrap();
    let unregister = unsafe { std::mem::transmute::<usize, Unregister>(unregister) };
    let host = w(&host.to_string_lossy());
    let virtual_path = w(&format!(r"{letter}:\title.log"));
    assert_eq!(WerRegisterFile(virtual_path.as_ptr(), 2, 0), 0);
    assert_eq!(unregister(host.as_ptr()), 0, "registered by the host path");
    assert_ne!(unregister(host.as_ptr()), 0, "and only once");
    let dll = "api-ms-win-core-windowserrorreporting-l1-1-0.dll";
    let ours = timed(Area::Files, WerRegisterFile as *const () as usize);
    assert_eq!(crate::registry::lookup(dll, "WerRegisterFile"), Some(ours));
}

#[test]
fn rewrites_only_paths_on_mounted_drives() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let letter = mount(dir.path()).unwrap();
    assert_eq!(
        mount(dir.path()),
        Some(letter),
        "mounting twice reuses the letter"
    );
    let tr = |s: String| translate(&w(&s)[..s.encode_utf16().count()]).map(|v| text(&v));
    assert_eq!(
        tr(format!("{letter}:/a/b.txt")),
        Some(format!("{root}/a/b.txt"))
    );
    let lower = letter.to_ascii_lowercase();
    assert_eq!(tr(format!("{lower}:\\a")), Some(format!("{root}\\a")));
    assert_eq!(tr(format!("{letter}:")), Some(format!("{root}\\")));
    assert_eq!(
        tr(format!(r"\\?\{letter}:/a/b")),
        Some(format!(r"\\?\{root}\a\b"))
    );
    assert_eq!(tr(r"C:\Windows".into()), None);
    assert_eq!(tr("relative/path".into()), None);
    assert_eq!(tr(String::new()), None);

    let package = tempfile::tempdir().unwrap();
    mount_at('g', dir.path());
    mount_at('G', package.path());
    assert_eq!(
        tr(r"G:\appdata0.rpf".into()),
        Some(format!(r"{}\appdata0.rpf", package.path().display()))
    );
    assert_ne!(mount(dir.path()), Some('G'), "free letters skip fixed ones");

    let long = "d".repeat(250);
    assert_eq!(
        tr(format!(r"G:/a/./b/../{long}//f")),
        Some(format!(r"\\?\{}\a\{long}\f", package.path().display()))
    );
    assert_eq!(
        verbatim(&w(r"\\server\share\")[..15], &w("/x/../../y")[..10]),
        w(r"\\?\UNC\server\share\y")[..22].to_vec()
    );
}

#[test]
fn more_of_the_file_api_reaches_virtual_drives() {
    let dir = tempfile::tempdir().unwrap();
    let letter = mount(dir.path()).unwrap();
    let a = |s: &str| std::ffi::CString::new(format!("{letter}:{s}")).unwrap();
    let wv = |s: &str| w(&format!("{letter}:{s}"));
    assert_ne!(CreateDirectoryA(a(r"\d").as_ptr(), std::ptr::null()), 0);
    assert!(dir.path().join("d").is_dir());
    std::fs::write(dir.path().join("d").join("one.txt"), b"1").unwrap();
    assert_ne!(CopyFileA(a(r"\d\one.txt").as_ptr(), a(r"\d\two.txt").as_ptr(), 1), 0);
    assert_ne!(CopyFileW(wv(r"\d\two.txt").as_ptr(), wv(r"\three.txt").as_ptr(), 1), 0);
    assert_ne!(MoveFileW(wv(r"\three.txt").as_ptr(), wv(r"\four.txt").as_ptr()), 0);
    assert_ne!(MoveFileExA(a(r"\four.txt").as_ptr(), a(r"\d\four.txt").as_ptr(), 0), 0);
    let names = |d: &Path| {
        let mut n: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name()).collect();
        n.sort();
        n
    };
    assert_eq!(names(&dir.path().join("d")), ["four.txt", "one.txt", "two.txt"]);
    assert_eq!(names(dir.path()), ["d"]);

    let mut data = [0u8; 320];
    let find = FindFirstFileA(a(r"\d\one*").as_ptr(), data.as_mut_ptr().cast());
    assert_ne!(find as isize, -1);
    assert_eq!(&data[0x2c..0x2c + 8], b"one.txt\0");
    unsafe { windows_sys::Win32::Storage::FileSystem::FindClose(find) };

    const DRIVE_FIXED: u32 = 3;
    assert_eq!(GetDriveTypeW(wv("\\").as_ptr()), DRIVE_FIXED);
    assert_eq!(GetDriveTypeA(a("\\").as_ptr()), DRIVE_FIXED);
    let mut fs = [0u16; 32];
    assert_ne!(
        GetVolumeInformationW(
            wv("\\").as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs.as_mut_ptr(),
            32,
        ),
        0
    );

    assert_eq!(RemoveDirectoryA(a(r"\empty").as_ptr()), 0, "nothing to remove");
    assert_ne!(CreateDirectoryExW(wv(r"\d").as_ptr(), wv(r"\empty").as_ptr(), std::ptr::null()), 0);
    assert_ne!(RemoveDirectoryA(a(r"\empty").as_ptr()), 0);
    assert!(!dir.path().join("empty").exists());
}

#[test]
fn an_empty_root_is_the_current_directory() {
    let letter = mount(Path::new("")).unwrap();
    let path = format!(r"{letter}:\a.rpf");
    let host = translate(&w(&path)[..path.len()]).map(|v| text(&v));
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(host, Some(cwd.join("a.rpf").display().to_string()));
}

#[test]
fn long_title_paths_work_on_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let letter = mount(dir.path()).unwrap();
    let deep = format!("{letter}:/{}/{}", "a".repeat(200), "b".repeat(100));
    let null = std::ptr::null_mut();
    let first = w(&deep[..203]);
    assert_ne!(CreateDirectoryW(first.as_ptr(), null), 0);
    assert_ne!(CreateDirectoryW(w(&deep).as_ptr(), null), 0);
    let file = format!("{deep}/../{}/f.txt", "b".repeat(100));
    let f = _wfopen(w(&file).as_ptr(), w("wb").as_ptr());
    assert!(!f.is_null(), "{file}");
    host!("ucrtbase.dll", "fclose": extern "C" fn(File) -> i32)(f);
    assert_ne!(DeleteFileW(w(&format!("{deep}/f.txt")).as_ptr()), 0);
    assert_ne!(RemoveDirectoryW(w(&deep).as_ptr()), 0);
}

#[test]
fn title_file_calls_land_in_the_host_folder() {
    let dir = tempfile::tempdir().unwrap();
    let letter = mount(dir.path()).unwrap();
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const CREATE_ALWAYS: u32 = 2;
    let close = host!("kernel32.dll", "CloseHandle": extern "system" fn(Handle) -> i32);
    let fclose = host!("ucrtbase.dll", "fclose": extern "C" fn(File) -> i32);

    let path = w(&format!(r"{letter}:\created.bin"));
    let null = std::ptr::null_mut();
    let h = CreateFileW(
        path.as_ptr(),
        GENERIC_WRITE,
        0,
        null,
        CREATE_ALWAYS,
        0,
        null,
    );
    assert_ne!(h as isize, -1);
    close(h);
    assert!(dir.path().join("created.bin").is_file());

    let path = format!("{letter}:/opened.txt\0");
    let f = fopen(path.as_ptr().cast(), c"wb".as_ptr());
    assert!(!f.is_null());
    fclose(f);
    assert!(dir.path().join("opened.txt").is_file());

    let path = format!("{letter}:/stream.txt\0");
    const OUT: i32 = 2;
    let f = fiopen(path.as_ptr().cast(), OUT, 0x40);
    assert!(!f.is_null());
    fclose(f);
    assert!(dir.path().join("stream.txt").is_file());

    assert_eq!(remove(path.as_ptr().cast()), 0);
    assert!(!dir.path().join("stream.txt").exists());
    let f = fiopen_wide(w(&format!("{letter}:/wide.txt")).as_ptr(), OUT, 0x40);
    assert!(!f.is_null());
    fclose(f);
    assert!(dir.path().join("wide.txt").is_file());

    const OPEN_EXISTING: u32 = 3;
    let path = w(&format!(r"{letter}:\created.bin"));
    let h = CreateFile2(path.as_ptr(), GENERIC_WRITE, 0, OPEN_EXISTING, null);
    assert_ne!(h as isize, -1);
    close(h);
    const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
    assert_ne!(GetFileAttributesW(path.as_ptr()), INVALID_FILE_ATTRIBUTES);

    const O_WRONLY: i32 = 1;
    const O_CREAT: i32 = 0x100;
    const S_IWRITE: i32 = 0x80;
    let path = format!("{letter}:/low.bin\0");
    let fd = _open(path.as_ptr().cast(), O_WRONLY | O_CREAT, S_IWRITE);
    assert!(fd >= 0);
    host!("ucrtbase.dll", "_close": extern "C" fn(i32) -> i32)(fd);
    assert!(dir.path().join("low.bin").is_file());

    let host_path = format!("{}\0", dir.path().join("plain.txt").display());
    let f = fopen(host_path.as_ptr().cast(), c"wb".as_ptr());
    assert!(!f.is_null());
    fclose(f);
    assert!(dir.path().join("plain.txt").is_file());
}

fn null_path(open: impl FnOnce(*const u16) -> Handle) -> (isize, u32) {
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    unsafe { SetLastError(0) };
    let h = open(std::ptr::null());
    (h as isize, unsafe { GetLastError() })
}

const GENERIC_READ: u32 = 0x8000_0000;
const OPEN_EXISTING: u32 = 3;
const REFUSED: (isize, u32) = (-1, 3);

#[test]
fn create_file_w_gives_the_hosts_error_for_a_null_path() {
    let null = std::ptr::null_mut();
    let open = |path| CreateFileW(path, GENERIC_READ, 0, null, OPEN_EXISTING, 0, null);
    assert_eq!(null_path(open), REFUSED);
}

#[test]
fn create_file_2_gives_the_hosts_error_for_a_null_path() {
    let block = [32u64, 0, 0, 0];
    for params in [std::ptr::null(), block.as_ptr().cast()] {
        let open = |path| CreateFile2(path, GENERIC_READ, 0, OPEN_EXISTING, params);
        assert_eq!(null_path(open), REFUSED);
    }
}

#[test]
fn narrow_paths_are_rewritten_once() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("inner");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("present.txt"), b"").unwrap();
    let outer = mount(dir.path()).unwrap();
    let inner = mount(Path::new(&format!(r"{outer}:\inner"))).unwrap();
    let path = |name: &str| format!("{inner}:/{name}\0");

    const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
    let wide = GetFileAttributesW(w(&format!("{inner}:/present.txt")).as_ptr());
    assert_eq!(wide, INVALID_FILE_ATTRIBUTES);
    let narrow = GetFileAttributesA(path("present.txt").as_ptr().cast());
    assert_eq!(narrow, wide, "GetFileAttributesA agrees with its wide twin");

    const GENERIC_WRITE: u32 = 0x4000_0000;
    const CREATE_ALWAYS: u32 = 2;
    let null = std::ptr::null_mut();
    let h = CreateFileA(
        path("a.bin").as_ptr().cast(),
        GENERIC_WRITE,
        0,
        null,
        CREATE_ALWAYS,
        0,
        null,
    );
    assert_eq!(h as isize, -1);
    assert!(fopen(path("b.txt").as_ptr().cast(), c"wb".as_ptr()).is_null());
    let mut f: File = std::ptr::null_mut();
    let error = fopen_s(&mut f, path("c.txt").as_ptr().cast(), c"wb".as_ptr());
    assert_ne!(error, 0);
    const OUT: i32 = 2;
    assert!(fiopen(path("d.txt").as_ptr().cast(), OUT, 0x40).is_null());

    let names: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["present.txt"]);
}

#[test]
fn dots_stop_at_the_mounted_root() {
    let dir = tempfile::tempdir().unwrap();
    let storage = dir.path().join("storage");
    std::fs::create_dir(&storage).unwrap();
    let letter = mount(&storage).unwrap();
    let tr = |s: String| translate(&w(&s)[..s.encode_utf16().count()]).map(|v| text(&v));
    assert_eq!(
        tr(format!(r"{letter}:\a\..\..\b.txt")),
        Some(format!(r"{}\b.txt", storage.display()))
    );
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const CREATE_ALWAYS: u32 = 2;
    let path = w(&format!(r"{letter}:\..\escaped.bin"));
    let h = CreateFileW(
        path.as_ptr(),
        GENERIC_WRITE,
        0,
        std::ptr::null_mut(),
        CREATE_ALWAYS,
        0,
        std::ptr::null_mut(),
    );
    assert_ne!(h as isize, -1);
    host!("kernel32.dll", "CloseHandle": extern "system" fn(Handle) -> i32)(h);
    assert!(
        storage.join("escaped.bin").is_file(),
        "a path one level above the drive's root stays in the folder"
    );
}

fn in_game_of(root: &str, drives: &[&str], path: &str) -> bool {
    let text = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let drives: Vec<Vec<u16>> = drives.iter().map(|d| text(d)).collect();
    in_game(&text(root), drives.iter().map(|d| &d[..]), &text(path))
}

#[test]
fn the_games_folder_is_known_in_any_spelling_and_no_neighbour_is_taken_for_it() {
    let game = r"C:\Games\Title";
    for path in [r"C:\Games\Title", r"c:\GAMES\title\x64\a.rpf", r"\\?\C:\Games\Title\a.rpf"] {
        assert!(in_game_of(game, &[game], path), "{path}");
    }
    for path in [r"C:\Games\Title 2\a.rpf", r"C:\Games", r"D:\Games\Title\a.rpf"] {
        assert!(!in_game_of(game, &[game], path), "{path}");
    }
    assert!(in_game_of(r"\\server\games", &[], r"\\?\UNC\server\games\a.rpf"));
    assert!(in_game_of(r"C:\", &[], r"C:\a.rpf"));
}

#[test]
fn our_own_folders_inside_the_games_folder_stay_open() {
    let (game, saves) = (r"C:\Title", r"C:\Title\play\saves");
    assert!(!in_game_of(game, &[game, saves], r"C:\Title\play\saves\settings.xml"));
    assert!(in_game_of(game, &[game, saves], r"C:\Title\play\a.rpf"));
    assert!(in_game_of(game, &[r"C:\"], r"C:\Title\a.rpf"));
}

#[test]
fn a_mode_that_writes_is_told_from_one_that_reads() {
    let mode = |s: &str| mode_changes(s.encode_utf16());
    assert!(["w", "a", "r+", "rb+", "wb", "rD"].into_iter().all(mode));
    assert!(!["r", "rb", "rt", "r, ccs=UNICODE", "rt, ccs=UTF-16LE"].into_iter().any(mode));
    assert!(low_changes(1) && low_changes(2) && low_changes(0x100) && low_changes(0x200) && !low_changes(0x8000));
    assert!(stream_changes(2) && stream_changes(8) && !stream_changes(1 | 0x20));
}

/// The game's own copy of the C++ library imports calls that write and that
/// nobody guards (docs/debugging.md, "Reading a log"): it must never be the one
/// that runs.
#[test]
fn the_cpp_library_is_windows_own() {
    let host = crate::HostPolicy::default();
    for dll in ["msvcp140.dll", "MSVCP140.dll", "msvcp140_1.dll", "msvcp140_2.dll", "msvcp140_atomic_wait.dll", "msvcp140_codecvt_ids.dll"] {
        assert!(host.allows(dll), "{dll}");
    }
}

/// Every call that writes, against a folder named as the game's: each answers
/// its failure with "access denied" and the folder stays as it was.
#[test]
fn no_call_of_the_title_changes_the_games_folder() {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError, SetLastError};
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir_all(game.join("sub")).unwrap();
    std::fs::write(game.join("a.rpf"), b"data").unwrap();
    std::fs::write(dir.path().join("mine"), b"mine").unwrap();
    protect(&game);
    let letter = mount(&game).unwrap();
    let ours = mount(dir.path()).unwrap();
    let null = std::ptr::null_mut();
    let (a, new, mine) = (format!(r"{letter}:\a.rpf"), format!(r"{letter}:\new"), format!(r"{ours}:\mine"));
    let (aw, nw, mw) = (w(&a), w(&new), w(&mine));
    let (an, nn, mn) = (format!("{a}\0"), format!("{new}\0"), format!("{mine}\0"));
    let (an, nn, mn): (*const c_char, *const c_char, *const c_char) = (an.as_ptr().cast(), nn.as_ptr().cast(), mn.as_ptr().cast());
    let sub = w(&format!(r"{letter}:\sub"));
    let subn = format!("{letter}:\\sub\0");
    let (aw, nw, mw) = (aw.as_ptr(), nw.as_ptr(), mw.as_ptr());
    let real = w(&game.join("a.rpf").display().to_string());
    let denied = |what: &str, answered: bool| {
        assert!(answered, "{what}");
        // SAFETY: trivially.
        unsafe {
            assert_eq!(GetLastError(), ERROR_ACCESS_DENIED, "{what}");
            SetLastError(0);
        }
    };
    const READ: u32 = 0x8000_0000;
    const WRITE: u32 = 0x4000_0000;
    let none = INVALID_HANDLE_VALUE;
    denied("write", CreateFileW(aw, WRITE, 0, null, 3, 0, null) == none);
    denied("real path", CreateFileW(real.as_ptr(), WRITE, 0, null, 3, 0, null) == none);
    denied("delete", CreateFileW(aw, 0x1_0000, 0, null, 3, 0, null) == none);
    denied("on close", CreateFileW(aw, READ, 0, null, 3, 0x0400_0000, null) == none);
    denied("truncate", CreateFileA(an, READ, 0, null, 5, 0, null) == none);
    denied("make", CreateFile2(nw, READ, 0, 4, null) == none);
    denied("DeleteFileW", DeleteFileW(aw) == 0);
    denied("DeleteFileA", DeleteFileA(an) == 0);
    denied("RemoveDirectoryW", RemoveDirectoryW(sub.as_ptr()) == 0);
    denied("RemoveDirectoryA", RemoveDirectoryA(subn.as_ptr().cast()) == 0);
    denied("SetFileAttributesW", SetFileAttributesW(aw, 1) == 0);
    denied("SetFileAttributesA", SetFileAttributesA(an, 1) == 0);
    denied("CreateDirectoryW", CreateDirectoryW(nw, null) == 0);
    denied("CreateDirectoryA", CreateDirectoryA(nn, null) == 0);
    denied("CreateDirectoryExW", CreateDirectoryExW(sub.as_ptr(), nw, null) == 0);
    denied("CreateDirectoryExA", CreateDirectoryExA(subn.as_ptr().cast(), nn, null) == 0);
    denied("MoveFileW out", MoveFileW(aw, mw) == 0);
    denied("MoveFileA in", MoveFileA(mn, nn) == 0);
    denied("MoveFileExW", MoveFileExW(mw, aw, 1) == 0);
    denied("MoveFileExA", MoveFileExA(an, nn, 0) == 0);
    denied("CopyFileW", CopyFileW(mw, aw, 0) == 0);
    denied("CopyFileA", CopyFileA(mn, an, 0) == 0);
    denied("CopyFileExW", CopyFileExW(mw, nw, null, null, std::ptr::null_mut(), 0) == 0);
    denied("CopyFileExA", CopyFileExA(mn, nn, null, null, std::ptr::null_mut(), 0) == 0);
    denied("CopyFile2", CopyFile2(mw, nw, null) < 0);
    denied("ReplaceFileW", ReplaceFileW(aw, mw, std::ptr::null(), 0, null, null) == 0);
    denied("ReplaceFileA", ReplaceFileA(an, mn, std::ptr::null(), 0, null, null) == 0);
    denied("GetTempFileNameW", GetTempFileNameW(sub.as_ptr(), w("x").as_ptr(), 0, [0u16; 260].as_mut_ptr()) == 0);
    denied("_wfopen", _wfopen(aw, w("r+b").as_ptr()).is_null());
    denied("_wfsopen", _wfsopen(nw, w("w").as_ptr(), 0x40).is_null());
    denied("fopen", fopen(an, c"ab".as_ptr()).is_null());
    let mut file = 1usize as File;
    denied("_wfopen_s", _wfopen_s(&mut file, aw, w("w").as_ptr()) == EACCES && file.is_null());
    denied("fopen_s", fopen_s(&mut file, an, c"w".as_ptr()) == EACCES);
    denied("_open", _open(an, 2, 0) == -1);
    denied("_wopen", _wopen(nw, 0x101, 0x80) == -1);
    denied("fiopen", fiopen(an, 2, 0x40).is_null());
    denied("fiopen_wide", fiopen_wide(aw, 1 | 8, 0x40).is_null());
    denied("remove", remove(an) == -1);
    denied("_wchmod", _wchmod(aw, 0x80) == -1);
    denied("_wutime64", _wutime64(aw, null) == -1);

    let names: Vec<_> = std::fs::read_dir(&game).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(std::fs::read(game.join("a.rpf")).unwrap(), b"data");
    assert_eq!(std::fs::read(dir.path().join("mine")).unwrap(), b"mine");

    // Reading goes on, also through an open that would make a missing file,
    // and so does copying out of the folder.
    let close = host!("kernel32.dll", "CloseHandle": extern "system" fn(Handle) -> i32);
    for disposition in [3, 4] {
        let h = CreateFileW(aw, READ, 1, null, disposition, 0, null);
        assert_ne!(h, none);
        close(h);
    }
    assert_ne!(CopyFileW(aw, mw, 0), 0);
    assert_eq!(std::fs::read(dir.path().join("mine")).unwrap(), b"data");
}
