use std::io::{BufRead, Write as _};
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::modules::xgameruntime::method;

#[test]
fn the_game_save_table_has_room_after_its_last_method() {
    crate::modules::xgameruntime::assert_room(&super::VTABLE, 33);
}

fn block() -> AsyncBlock {
    AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    }
}

static STEPS: AtomicU32 = AtomicU32::new(0);

/// Run at every step of the store in the child of the kill test
/// ([`crash_child`]): the step the parent named does not return.
fn crash_point() {
    let Ok(stop) = std::env::var("ENGINEHOOK_SAVE_STOP") else {
        return;
    };
    if stop.parse() == Ok(STEPS.fetch_add(1, Ordering::SeqCst) + 1) {
        println!("STOPPED");
        let _ = std::io::stdout().flush();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }
}

#[test]
fn a_full_disk_is_not_the_quota() {
    let mb = 1 << 20;
    assert_eq!(no_room(2 * mb, 0, 0, mb), Some(OUT_OF_LOCAL_STORAGE));
    assert_eq!(no_room(2 * mb, 0, QUOTA - mb, 100 * mb), Some(QUOTA_EXCEEDED));
    assert_eq!(no_room(mb, mb, QUOTA, 100 * mb), None);
    assert_eq!(no_room(mb, 0, 0, mb), None);
}

#[cfg(windows)]
#[test]
fn an_older_version_that_cannot_be_removed_does_not_fail_the_saves_after_it() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir().unwrap();
    let dir = container_dir(root.path(), "Slot");
    let versions = || {
        let entries = std::fs::read_dir(&dir).unwrap().flatten();
        entries
            .filter(|e| e.file_name().to_string_lossy().starts_with('v'))
            .count()
    };
    assert_eq!(update(root.path(), "one", &[("a", Some("first a"))]), S_OK);
    let first = current(&dir).unwrap().unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(first.blob(0))
        .unwrap();
    assert_eq!(update(root.path(), "two", &[("a", Some("second a"))]), S_OK);
    assert_eq!(
        state(root.path()),
        Some(("two".into(), vec![("a".into(), "second a".into())]))
    );
    assert_eq!(update(root.path(), "three", &[("a", Some("third a"))]), S_OK);
    assert_eq!(
        state(root.path()),
        Some(("three".into(), vec![("a".into(), "third a".into())]))
    );
    assert!(first.blob(0).exists(), "the held file is still there");
    drop(held);
    assert_eq!(update(root.path(), "four", &[("a", Some("fourth a"))]), S_OK);
    assert_eq!(
        state(root.path()),
        Some(("four".into(), vec![("a".into(), "fourth a".into())]))
    );
    assert_eq!(versions(), 1);
}

#[cfg(windows)]
#[test]
fn an_old_layout_blob_that_cannot_be_read_waits_for_a_later_conversion() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir().unwrap();
    let old = root.path().join(file_name("Slot"));
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join(".display"), "one").unwrap();
    std::fs::write(old.join(file_name("a")), "old a").unwrap();
    std::fs::write(old.join(file_name("b")), "old b").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(old.join(file_name("b")))
        .unwrap();
    assert!(containers(root.path()).is_empty(), "not converted while a blob is held");
    assert!(old.join(file_name("b")).exists());
    drop(held);
    assert_eq!(containers(root.path()).len(), 1);
    assert_eq!(state(root.path()), old_state());
    assert!(!old.exists(), "the old folder goes once converted");
}

fn update(root: &Path, display: &str, changes: &[(&str, Option<&str>)]) -> HRESULT {
    Update {
        name: "Slot".into(),
        dir: container_dir(root, "Slot"),
        display: Some(display.into()),
        changes: changes
            .iter()
            .map(|(n, d)| (n.to_string(), d.map(|d| d.as_bytes().to_vec())))
            .collect(),
    }
    .submit()
}

fn state(root: &Path) -> Option<(String, Vec<(String, String)>)> {
    let c = Provider { root: root.into() }.container("Slot");
    let blobs = read(&c, None).ok()?;
    let display = current_named(&c.dir, "Slot").unwrap()?.display;
    let text = |(n, d): (String, Vec<u8>)| (n, String::from_utf8(d).unwrap());
    Some((display, blobs.into_iter().map(text).collect()))
}

fn old_state() -> Option<(String, Vec<(String, String)>)> {
    Some(("one".into(), vec![("a".into(), "old a".into()), ("b".into(), "old b".into())]))
}

#[test]
fn crash_child() {
    let (Ok(root), Ok(op)) = (std::env::var("ENGINEHOOK_SAVE_CHILD"), std::env::var("ENGINEHOOK_SAVE_OP")) else {
        return;
    };
    let root = PathBuf::from(root);
    at_step(crash_point);
    let hr = if op == "update" {
        update(&root, "two", &[("a", Some("new a")), ("b", None), ("c", Some("new c"))])
    } else {
        delete(&root, "Slot")
    };
    assert_eq!(hr, S_OK);
    println!("FINISHED");
}

#[test]
fn a_kill_at_any_step_leaves_old_or_new() {
    let new = Some(("two".into(), vec![("a".into(), "new a".into()), ("c".into(), "new c".into())]));
    for (op, after) in [("update", new), ("delete", None)] {
        let mut seen = (0, 0);
        for stop in 1.. {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            assert_eq!(update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
            // The child has the saves alone, as the one process of a data folder
            // does: the photo thread of this process (there once another test
            // has set the title's folder) takes a version being written for a
            // leftover.
            let alone = saves_lock();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "modules::xgamesave::tests::crash_child", "--nocapture"])
                .args(["--test-threads=1"])
                .env("ENGINEHOOK_SAVE_CHILD", root)
                .env("ENGINEHOOK_SAVE_OP", op)
                .env("ENGINEHOOK_SAVE_STOP", stop.to_string())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let out = std::io::BufReader::new(child.stdout.take().unwrap());
            let mut finished = false;
            for line in out.lines() {
                let line = line.unwrap();
                if line.contains("STOPPED") {
                    break;
                }
                finished |= line.contains("FINISHED");
            }
            let _ = child.kill();
            child.wait().unwrap();
            drop(alone);
            let left = state(root);
            if left == old_state() {
                seen.0 += 1;
            } else {
                assert_eq!(left, after, "{op}, killed at step {stop}");
                seen.1 += 1;
            }
            if finished {
                break;
            }
        }
        assert!(seen.0 > 0 && seen.1 > 1, "{op}: {seen:?}");
    }
}

#[cfg(windows)]
#[test]
fn a_kept_blob_past_the_link_limit_is_copied() {
    let dir = tempfile::tempdir().unwrap();
    let links = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(
        update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]),
        S_OK
    );
    const NTFS: &str = "the temp folder must be on NTFS, which allows 1024 links to a file";
    let old_b = container_dir(root, "Slot").join("v1").join("1");
    for i in 0..1023 {
        std::fs::hard_link(&old_b, links.path().join(i.to_string())).expect(NTFS);
    }
    let full = std::fs::hard_link(&old_b, links.path().join("full")).expect_err(NTFS);
    assert_eq!(full.kind(), std::io::ErrorKind::TooManyLinks, "{NTFS}");

    assert_eq!(update(root, "two", &[("a", Some("new a"))]), S_OK);

    let new = (
        "two".into(),
        vec![("a".into(), "new a".into()), ("b".into(), "old b".into())],
    );
    assert_eq!(state(root), Some(new));
    assert!(!old_b.exists());
    assert_eq!(std::fs::read(links.path().join("0")).unwrap(), b"old b");
}

#[test]
fn names_are_exact() {
    for name in ["Save_1", "slot/2", "a.b c%", "\u{e9}t\u{e9}"] {
        let file = file_name(name);
        assert!(!file.contains(['.', '/', ' ']), "{file}");
        assert_eq!(decode(&file).as_deref(), Some(name));
    }
    assert_eq!(decode("x.new"), None);
    for good in ["Profile/Slot_1", "a/b/Save-2.sav", "x", &"a".repeat(256)] {
        assert!(valid_container(good), "{good}");
    }
    for bad in ["a b", "", "a/", "a.", "a..b", "a.b/c", "a-b/c", &"a".repeat(257)] {
        assert!(!valid_container(bad), "{bad}");
    }

    let dir = tempfile::tempdir().unwrap();
    let p = Provider { root: dir.path().into() };
    let long = "n".repeat(300);
    let blobs = ["A", "a", "CON", "nul.txt", "x/y:z*?\"<>|", long.as_str(), "end. "];
    for container in ["Save", "save", "SAVE/CON.x"] {
        let c = p.container(container);
        let u = Update {
            name: c.name.clone(),
            dir: c.dir.clone(),
            display: None,
            changes: blobs
                .iter()
                .map(|b| (b.to_string(), Some(format!("{container}:{b}").into_bytes())))
                .collect(),
        };
        assert_eq!(u.submit(), S_OK, "{container}");
    }
    let _saves = saves_lock();
    let names: Vec<String> = containers(dir.path()).into_iter().map(|c| c.0).collect();
    drop(_saves);
    assert_eq!(names, ["SAVE/CON.x", "Save", "save"]);
    for container in ["Save", "save", "SAVE/CON.x"] {
        let read = read(&p.container(container), None).unwrap();
        let mut expected: Vec<_> = blobs
            .iter()
            .map(|b| (b.to_string(), format!("{container}:{b}").into_bytes()))
            .collect();
        expected.sort();
        assert_eq!(read, expected, "{container}");
    }
}

#[test]
fn the_old_layout_moves_over() {
    let saves = tempfile::tempdir().unwrap();
    let root = saves.path().join(format!("{:016X}", xuser::XUID)).join("scid");
    let old = root.join("Player");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("Save%20Game%20Data"), b"data").unwrap();
    std::fs::write(old.join("Save%20Game%20Header"), b"header").unwrap();
    std::fs::write(old.join("Save%20Game%20Data.new"), b"half").unwrap();
    std::fs::write(old.join(".display"), b"Chapter 1").unwrap();
    let p = Provider::open(saves.path(), Some("scid")).unwrap();
    assert!(!old.exists());
    let c = p.container("Player");
    let blobs = read(&c, None).unwrap();
    assert_eq!(
        blobs,
        [
            ("Save Game Data".into(), b"data".to_vec()),
            ("Save Game Header".into(), b"header".to_vec())
        ]
    );
    let v = current_named(&c.dir, "Player").unwrap().unwrap();
    assert_eq!((v.dir.file_name(), v.display.as_str()), (Some("v1".as_ref()), "Chapter 1"));
}

#[test]
fn an_empty_configuration_id_is_the_default_one() {
    let saves = tempfile::tempdir().unwrap();
    let scid = Provider::open(saves.path(), Some("scid")).unwrap();
    assert_eq!(update(&scid.root, "one", &[("a", Some("kept"))]), S_OK);
    let kept = Some(("one".into(), vec![("a".into(), "kept".into())]));
    assert_eq!(state(&scid.root), kept);

    let empty = Provider::open(saves.path(), Some("")).unwrap();
    assert!(scid.root.is_dir(), "another configuration's saves are gone");
    assert_eq!(state(&scid.root), kept);
    let default = Provider::open(saves.path(), None).unwrap();
    assert_eq!(empty.root, default.root);

    assert_ne!(empty.root, scid.root);
    assert_eq!(state(&empty.root), None);
    let other = Provider::open(saves.path(), Some("other")).unwrap();
    assert_eq!(state(&other.root), None);
    assert_eq!(state(&scid.root), kept);
}

#[test]
fn the_blocking_calls_save_and_enumerate() {
    let this: This = &OBJECT;
    let saves = tempfile::tempdir().unwrap();
    let provider = give(Provider::open(saves.path(), Some("sync")).unwrap());
    type Quota = extern "system" fn(This, *const Provider, *mut i64) -> HRESULT;
    let mut left = 0i64;
    assert_eq!(method::<Quota>(&OBJECT, 0x38)(this, provider, &mut left), S_OK);
    assert!(left > 0 && left as u64 <= QUOTA, "{left}");

    type Submit = extern "system" fn(This, *const Update) -> HRESULT;
    for name in ["Slot_1", "Slot_2", "Other"] {
        let update = give(Update {
            name: name.into(),
            dir: container_dir(&get(provider).unwrap().root, name),
            display: None,
            changes: vec![("a".into(), Some(b"aa".to_vec())), ("b".into(), Some(b"b".to_vec()))],
        });
        assert_eq!(method::<Submit>(&OBJECT, 0xd8)(this, update), S_OK);
        close_update(this, update);
    }

    extern "system" fn container(info: *const ContainerInfo, context: *mut c_void) -> bool {
        let (info, out) = unsafe { (&*info, &mut *context.cast::<Vec<String>>()) };
        out.push(text(info.name).unwrap());
        true
    }
    type ByName = extern "system" fn(This, *const Provider, *const c_char, *mut c_void, Option<ContainerCallback>) -> HRESULT;
    let mut found: Vec<String> = Vec::new();
    let by_name = method::<ByName>(&OBJECT, 0x78);
    assert_eq!(by_name(this, provider, c"Slot".as_ptr(), (&raw mut found).cast(), Some(container)), S_OK);
    found.sort();
    assert_eq!(found, ["Slot_1", "Slot_2"]);

    extern "system" fn blob(info: *const BlobInfo, context: *mut c_void) -> bool {
        let (info, out) = unsafe { (&*info, &mut *context.cast::<Vec<(String, u32)>>()) };
        out.push((text(info.name).unwrap(), info.size));
        true
    }
    type AllBlobs = extern "system" fn(This, *const Container, *mut c_void, Option<BlobCallback>) -> HRESULT;
    let slot = give(get(provider).unwrap().container("Slot_1"));
    let mut blobs: Vec<(String, u32)> = Vec::new();
    assert_eq!(method::<AllBlobs>(&OBJECT, 0x90)(this, slot, (&raw mut blobs).cast(), Some(blob)), S_OK);
    assert_eq!(blobs, [("a".into(), 2), ("b".into(), 1)]);
    close_container(this, slot);

    type Delete = extern "system" fn(This, *const Provider, *const c_char) -> HRESULT;
    let delete = method::<Delete>(&OBJECT, 0x50);
    assert_eq!(delete(this, provider, c"bad name".as_ptr()), INVALID_CONTAINER_NAME);
    assert_eq!(delete(this, provider, c"Slot_2".as_ptr()), S_OK);
    found.clear();
    assert_eq!(by_name(this, provider, c"".as_ptr(), (&raw mut found).cast(), Some(container)), S_OK);
    found.sort();
    assert_eq!(found, ["Other", "Slot_1"]);
    close_provider(this, provider);
}

#[test]
fn blocking_calls_answer_as_the_async_ones() {
    let this: This = &OBJECT;
    let saves = tempfile::tempdir().unwrap();
    let provider = give(Provider::open(saves.path(), Some("blocking")).unwrap());

    type Quota = extern "system" fn(This, *const Provider, *mut i64) -> HRESULT;
    let mut before = 0;
    assert_eq!(
        method::<Quota>(&OBJECT, 0x38)(this, provider, &mut before),
        S_OK
    );
    assert!(before > 0);
    assert_eq!(
        method::<Quota>(&OBJECT, 0x38)(this, std::ptr::null(), &mut before),
        E_INVALIDARG
    );

    let mut container = std::ptr::null_mut();
    assert_eq!(
        create_container(this, provider, c"Slot_2".as_ptr(), &mut container),
        S_OK
    );
    let mut update = std::ptr::null_mut();
    assert_eq!(create_update(this, container, c"Two".as_ptr(), &mut update), S_OK);
    let data = [9u8; 100];
    assert_eq!(write_blob(this, update, c"a".as_ptr(), data.as_ptr(), 100), S_OK);
    assert_eq!(write_blob(this, update, c"b".as_ptr(), data.as_ptr(), 10), S_OK);
    type Submit = extern "system" fn(This, *const Update) -> HRESULT;
    assert_eq!(method::<Submit>(&OBJECT, 0xd8)(this, update), S_OK);
    close_update(this, update);
    let mut after = 0;
    assert_eq!(
        method::<Quota>(&OBJECT, 0x38)(this, provider, &mut after),
        S_OK
    );
    assert!(after < before);

    extern "system" fn count_container(_: *const ContainerInfo, n: *mut c_void) -> bool {
        unsafe { *n.cast::<u32>() += 1 };
        true
    }
    type ByName = extern "system" fn(
        This,
        *const Provider,
        *const c_char,
        *mut c_void,
        Option<ContainerCallback>,
    ) -> HRESULT;
    let by_name = method::<ByName>(&OBJECT, 0x78);
    let found = |prefix: *const c_char| {
        let mut n = 0u32;
        let hr = by_name(
            this,
            provider,
            prefix,
            (&raw mut n).cast(),
            Some(count_container),
        );
        (hr, n)
    };
    assert_eq!(found(c"Slot".as_ptr()), (S_OK, 1));
    assert_eq!(found(c"Other".as_ptr()), (S_OK, 0));
    assert_eq!(found(std::ptr::null()), (S_OK, 1));

    extern "system" fn sum_blobs(info: *const BlobInfo, n: *mut c_void) -> bool {
        unsafe { *n.cast::<u32>() += (*info).size };
        true
    }
    type AllBlobs = extern "system" fn(
        This,
        *const Container,
        *mut c_void,
        Option<BlobCallback>,
    ) -> HRESULT;
    let mut total = 0u32;
    assert_eq!(
        method::<AllBlobs>(&OBJECT, 0x90)(
            this,
            container,
            (&raw mut total).cast(),
            Some(sum_blobs)
        ),
        S_OK
    );
    assert_eq!(total, 110);
    close_container(this, container);

    type Delete = extern "system" fn(This, *const Provider, *const c_char) -> HRESULT;
    let delete = method::<Delete>(&OBJECT, 0x50);
    assert_eq!(delete(this, provider, c"bad name".as_ptr()), INVALID_CONTAINER_NAME);
    assert_eq!(delete(this, provider, c"Slot_2".as_ptr()), S_OK);
    assert_eq!(found(std::ptr::null()), (S_OK, 0));

    type Init = extern "system" fn(
        This,
        *const c_void,
        *const c_char,
        bool,
        *mut *mut Provider,
    ) -> HRESULT;
    let init = method::<Init>(&OBJECT, 0x18);
    assert_eq!(
        init(
            this,
            std::ptr::null(),
            c"x".as_ptr(),
            false,
            std::ptr::null_mut()
        ),
        E_INVALIDARG
    );
    close_provider(this, provider);
}

#[test]
fn save_files_have_a_folder_per_configuration() {
    let saves = Path::new("saves");
    let a = files_folder_in(saves, Some("scid-a"));
    assert_eq!(a, files_folder_in(saves, Some("scid-a")));
    assert_ne!(a, files_folder_in(saves, Some("scid-b")));
    assert_eq!(
        files_folder_in(saves, None),
        files_folder_in(saves, Some(""))
    );
    assert!(a.starts_with(saves.join("files")));
}

#[test]
fn saves_persist_across_providers() {
    let this: This = &OBJECT;
    let saves = tempfile::tempdir().unwrap();
    let provider = give(Provider::open(saves.path(), Some("scid")).unwrap());

    let mut container = std::ptr::null_mut();
    type Create = extern "system" fn(
        This,
        *const Provider,
        *const c_char,
        *mut *mut Container,
    ) -> HRESULT;
    let create = method::<Create>(&OBJECT, 0x80);
    assert_eq!(
        create(this, provider, c"bad name".as_ptr(), &mut container),
        INVALID_CONTAINER_NAME
    );
    assert_eq!(
        create(this, provider, c"Slot_1".as_ptr(), &mut container),
        S_OK
    );
    let mut update = std::ptr::null_mut();
    type Update_ =
        extern "system" fn(This, *const Container, *const c_char, *mut *mut Update) -> HRESULT;
    assert_eq!(
        method::<Update_>(&OBJECT, 0xb8)(this, container, c"Chapter 1".as_ptr(), &mut update),
        S_OK
    );
    type Write =
        extern "system" fn(This, *mut Update, *const c_char, *const u8, usize) -> HRESULT;
    let write = method::<Write>(&OBJECT, 0xc8);
    assert_eq!(
        write(this, update, c"world".as_ptr(), b"hello".as_ptr(), 5),
        S_OK
    );
    assert_eq!(
        write(this, update, c"player.dat".as_ptr(), b"xy".as_ptr(), 2),
        S_OK
    );
    assert_eq!(
        write(this, update, c"gone".as_ptr(), b"z".as_ptr(), 1),
        S_OK
    );
    type Delete = extern "system" fn(This, *mut Update, *const c_char) -> HRESULT;
    assert_eq!(method::<Delete>(&OBJECT, 0xd0)(this, update, c"gone".as_ptr()), S_OK);
    type Submit = extern "system" fn(This, *const Update, *mut AsyncBlock) -> HRESULT;
    let mut b = block();
    assert_eq!(method::<Submit>(&OBJECT, 0xe0)(this, update, &mut b), S_OK);
    assert_eq!(xasync::XAsyncGetStatus(&mut b, true), S_OK);
    close_update(this, update);
    close_container(this, container);
    close_provider(this, provider);

    let provider = give(Provider::open(saves.path(), Some("scid")).unwrap());
    extern "system" fn seen(info: *const ContainerInfo, context: *mut c_void) -> bool {
        let (info, out) = unsafe {
            (
                &*info,
                &mut *context.cast::<Vec<(String, String, u32, u64)>>(),
            )
        };
        out.push((
            text(info.name).unwrap(),
            text(info.display_name).unwrap(),
            info.blob_count,
            info.total_size,
        ));
        true
    }
    let mut found: Vec<(String, String, u32, u64)> = Vec::new();
    let context = (&raw mut found).cast();
    assert_eq!(
        enumerate_containers(this, provider, context, Some(seen)),
        S_OK
    );
    assert_eq!(found, [("Slot_1".into(), "Chapter 1".into(), 2, 7)]);

    let mut container = std::ptr::null_mut();
    assert_eq!(
        create_container(this, provider, c"Slot_1".as_ptr(), &mut container),
        S_OK
    );
    let mut b = block();
    let wanted = [c"world".as_ptr(), c"player.dat".as_ptr()];
    assert_eq!(
        read_async(this, container, wanted.as_ptr(), 2, &mut b),
        S_OK
    );
    assert_eq!(xasync::XAsyncGetStatus(&mut b, true), S_OK);
    let mut size = 0;
    assert_eq!(xasync::XAsyncGetResultSize(&mut b, &mut size), S_OK);
    assert_eq!(
        size,
        2 * BLOB + "world\0hello".len() + "player.dat\0xy".len()
    );
    let mut buffer = vec![0u64; size.div_ceil(8)];
    let mut count = 0;
    assert_eq!(
        read_result(this, &mut b, 8, buffer.as_mut_ptr().cast(), &mut count),
        BUFFER_TOO_SMALL
    );
    assert_eq!(
        read_result(this, &mut b, size, buffer.as_mut_ptr().cast(), &mut count),
        S_OK
    );
    assert_eq!(count, 2);
    let blob = |i: usize| {
        unsafe {
            let entry = buffer.as_ptr().cast::<u8>().add(i * BLOB);
            let name = text(entry.cast::<*const c_char>().read_unaligned()).unwrap();
            let len = entry.add(8).cast::<u32>().read_unaligned() as usize;
            let data = std::slice::from_raw_parts(
                entry.add(16).cast::<*const u8>().read_unaligned(),
                len,
            );
            (name, data.to_vec())
        }
    };
    assert_eq!(blob(0), ("world".into(), b"hello".to_vec()));
    assert_eq!(blob(1), ("player.dat".into(), b"xy".to_vec()));

    let missing = [c"nothing".as_ptr()];
    let mut one = 1;
    let mut small = [0u8; 8];
    let read_now = method::<
        extern "system" fn(
            This,
            *const Container,
            *const *const c_char,
            *mut u32,
            usize,
            *mut u8,
        ) -> HRESULT,
    >(&OBJECT, 0xa0);
    assert_eq!(
        read_now(
            this,
            container,
            missing.as_ptr(),
            &mut one,
            8,
            small.as_mut_ptr()
        ),
        BLOB_NOT_FOUND
    );
    assert_eq!(
        read_now(
            this,
            container,
            wanted.as_ptr(),
            &mut 2,
            8,
            small.as_mut_ptr()
        ),
        BUFFER_TOO_SMALL
    );

    let mut b = block();
    assert_eq!(quota_async(this, provider, &mut b), S_OK);
    let mut left = 0i64;
    assert_eq!(quota_result(this, &mut b, &mut left), S_OK);
    assert!(left as u64 <= QUOTA - 7);
    let mut b = block();
    assert_eq!(
        delete_async(this, provider, c"Slot_1".as_ptr(), &mut b),
        S_OK
    );
    assert_eq!(delete_result(this, &mut b), S_OK);
    found.clear();
    let context = (&raw mut found).cast();
    assert_eq!(
        enumerate_containers(this, provider, context, Some(seen)),
        S_OK
    );
    assert!(found.is_empty());
    close_container(this, container);
    close_provider(this, provider);
}

#[test]
fn a_noncanonical_folder_does_not_remove_a_committed_save() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
    let slot = container_dir(root, "Slot");
    for stray in ["v01", "v001", "v+1", "v0", "v02"] {
        std::fs::create_dir(slot.join(stray)).unwrap();
    }
    assert_eq!(state(root), old_state());
    assert!(slot.join("v1").is_dir());
    for stray in ["v01", "v001", "v+1", "v0", "v02"] {
        assert!(slot.join(stray).exists(), "{stray} was removed");
    }
}

#[test]
fn an_unreadable_newer_version_does_not_cost_the_save() {
    type Make = fn(&Path);
    let strays: [(&str, Make); 3] = [
        ("empty folder", |p| std::fs::create_dir(p).unwrap()),
        ("file", |p| std::fs::write(p, b"not a version").unwrap()),
        ("broken manifest", |p| {
            std::fs::create_dir(p).unwrap();
            std::fs::write(p.join(MANIFEST), [9, 0, 0, 0, b'x']).unwrap();
        }),
    ];
    for (what, make) in strays {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
        let slot = container_dir(root, "Slot");
        make(&slot.join("v2"));

        assert_eq!(state(root), old_state(), "{what}: read");
        assert!(slot.join("v1").is_dir(), "{what}: v1 was removed");

        assert_eq!(update(root, "two", &[("a", Some("new a"))]), S_OK, "{what}: update");
        let blobs = vec![("a".into(), "new a".into()), ("b".into(), "old b".into())];
        let after = Some(("two".into(), blobs));
        assert_eq!(state(root), after, "{what}: after the update");
        assert!(slot.join("v3").is_dir(), "{what}: the update did not go above v2");
        assert_eq!(state(root), after, "{what}: second read");
    }
}

#[test]
fn a_newer_version_missing_a_blob_keeps_the_last_complete_save() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let slot = container_dir(root, "Slot");
    assert_eq!(update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
    let newer = [("a", Source::Data(b"new a")), ("b", Source::Data(b"new b"))];
    {
        // The first update can start a photo scan. Keep it from cleaning up
        // v2.new or observing v2 before the fixture removes its second blob.
        let _saves = saves_lock();
        commit(&slot, 2, "Slot", "two", &newer).unwrap();
        std::fs::remove_file(slot.join("v2").join("1")).unwrap();
    }

    assert_eq!(containers(root), [("Slot".into(), slot.clone())]);
    assert!(slot.join("v1").is_dir(), "listing saves removed the last complete version");
    assert_eq!(state(root), old_state());

    assert_eq!(update(root, "three", &[("a", Some("third a"))]), S_OK);
    assert!(slot.join("v3").is_dir());
    let blobs = vec![("a".into(), "third a".into()), ("b".into(), "old b".into())];
    assert_eq!(state(root), Some(("three".into(), blobs)));
}

fn aside(root: &Path, n: u32) -> PathBuf {
    container_dir(root, "Slot").with_extension(format!("damaged-{n}"))
}

#[test]
fn a_damaged_save_counts_as_empty_and_is_moved_aside_by_the_next_one() {
    type Break = fn(&Path);
    let ways: [(&str, Break); 5] = [
        ("broken manifest", |v| std::fs::write(v.join(MANIFEST), [1, 2, 3]).unwrap()),
        ("manifest of zeros", |v| std::fs::write(v.join(MANIFEST), [0; 64]).unwrap()),
        ("no manifest", |v| std::fs::remove_file(v.join(MANIFEST)).unwrap()),
        ("a blob is gone", |v| std::fs::remove_file(v.join("1")).unwrap()),
        ("a blob is cut", |v| std::fs::write(v.join("0"), "old").unwrap()),
    ];
    let whole = |display: &str, a: &str| Some((display.to_owned(), vec![("a".to_owned(), a.to_owned())]));
    for (what, break_it) in ways {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let slot = container_dir(root, "Slot");
        assert_eq!(update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
        break_it(&slot.join("v1"));

        let c = Provider { root: root.into() }.container("Slot");
        assert_eq!(read(&c, None).err(), Some(BLOB_NOT_FOUND), "{what}");
        assert!(containers(root).is_empty(), "{what}");
        assert_eq!(delete(root, "Slot"), S_OK, "{what}");
        assert!(slot.join("v1").is_dir(), "{what}: looking at it or deleting it took it away");

        assert_eq!(update(root, "two", &[("a", Some("new a"))]), S_OK, "{what}");
        assert_eq!(state(root), whole("two", "new a"), "{what}");
        assert_eq!(containers(root), [("Slot".to_owned(), slot.clone())], "{what}");
        let left = if what == "a blob is gone" { "0" } else { "1" };
        assert!(aside(root, 1).join("v1").join(left).is_file(), "{what}: the damaged files are gone");

        std::fs::remove_file(slot.join("v1").join(MANIFEST)).unwrap();
        assert_eq!(update(root, "three", &[("a", Some("third a"))]), S_OK, "{what}");
        assert_eq!(state(root), whole("three", "third a"), "{what}");
        assert_eq!(delete(root, "Slot"), S_OK, "{what}");
        assert_eq!(state(root), None, "{what}");
        assert!(aside(root, 1).is_dir() && aside(root, 2).is_dir(), "{what}: a damaged save was not kept");
    }
}

#[cfg(windows)]
#[test]
fn a_held_manifest_is_not_a_damaged_save() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
    let manifest = container_dir(root, "Slot").join("v1").join(MANIFEST);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(manifest).unwrap();
    let c = Provider { root: root.into() }.container("Slot");
    assert_eq!(read(&c, None).err(), Some(NO_ACCESS));
    assert_eq!(update(root, "two", &[("a", Some("new a"))]), NO_ACCESS);
    drop(held);
    assert!(!aside(root, 1).exists());
    assert_eq!(state(root), old_state());
}

/// A save as every version up to 2.1 wrote it, byte by byte.
fn save_without_check(root: &Path) -> PathBuf {
    let v1 = container_dir(root, "Slot").join("v1");
    std::fs::create_dir_all(&v1).unwrap();
    std::fs::write(v1.join(MANIFEST), b"\x04\0\0\0Slot\x03\0\0\0one\x01\0\0\0a\x01\0\0\0b").unwrap();
    std::fs::write(v1.join("0"), "old a").unwrap();
    std::fs::write(v1.join("1"), "old b").unwrap();
    v1
}

#[test]
fn a_save_of_an_earlier_version_opens_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let v1 = save_without_check(root);
    let files = |v: &Path| std::fs::read_dir(v).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>();
    let before = files(&v1);
    assert_eq!(containers(root), [("Slot".to_owned(), container_dir(root, "Slot"))]);
    assert_eq!(state(root), old_state());
    assert_eq!(files(&v1), before, "reading an old save changed it");

    assert_eq!(update(root, "two", &[("a", Some("new a"))]), S_OK);
    let blobs = vec![("a".into(), "new a".into()), ("b".into(), "old b".into())];
    assert_eq!(state(root), Some(("two".into(), blobs)));
    let v = current(&container_dir(root, "Slot")).unwrap().unwrap();
    assert_eq!((v.hashes[0] == NO_HASH, v.hashes[1]), (false, NO_HASH), "no hash is made up for a blob nobody checked");
    // The other way round: an earlier version finds the manifest it knows.
    let manifest = std::fs::read(v.dir.join(MANIFEST)).unwrap();
    assert_eq!(parse_manifest(&manifest).unwrap(), ["Slot", "two", "a", "b"]);
}

#[test]
fn a_check_the_disk_did_not_keep_says_nothing_against_the_save() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
    let file = container_dir(root, "Slot").join("v1").join(CHECK);
    let good = std::fs::read(&file).unwrap();
    assert_eq!(parse_check(&good, 2).unwrap().iter().map(|c| c.0).collect::<Vec<_>>(), [5, 5]);
    assert_eq!(parse_check(&good, 3), None);
    let mut flipped = good.clone();
    flipped[9] ^= 1;
    for bytes in [Vec::new(), vec![0; good.len()], good[..good.len() - 1].to_vec(), flipped] {
        std::fs::write(&file, bytes).unwrap();
        assert_eq!(state(root), old_state());
    }
    std::fs::remove_file(&file).unwrap();
    assert_eq!(state(root), old_state());
}

#[test]
fn bytes_changed_by_hand_still_reach_the_title() {
    for changed in ["old b", "a longer one"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(update(root, "one", &[("a", Some("old a"))]), S_OK);
        std::fs::write(container_dir(root, "Slot").join("v1").join("0"), changed).unwrap();
        assert_eq!(state(root).unwrap().1, [("a".to_owned(), changed.to_owned())]);
    }
}

#[test]
fn an_old_layout_beside_a_damaged_conversion_is_converted_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let v1 = save_without_check(root);
    std::fs::remove_file(v1.join("0")).unwrap();
    let old = root.join(file_name("Slot"));
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("a"), "from the old layout").unwrap();
    assert_eq!(containers(root).len(), 1);
    assert_eq!(state(root).unwrap().1, [("a".to_owned(), "from the old layout".to_owned())]);
    assert!(aside(root, 1).join("v1").join("1").is_file());
}

fn async_update(root: &Path, display: &str, a: &str, block: &mut AsyncBlock) -> HRESULT {
    let update = Update {
        name: "Slot".into(),
        dir: container_dir(root, "Slot"),
        display: Some(display.into()),
        changes: vec![("a".into(), Some(a.as_bytes().to_vec()))],
    };
    submit_async(&OBJECT, &update, block)
}

#[test]
fn an_async_submit_completes_with_the_commit_result() {
    let root = tempfile::tempdir().unwrap();
    let mut b = block();
    assert_eq!(async_update(root.path(), "one", "first a", &mut b), S_OK);
    assert_eq!(xasync::XAsyncGetStatus(&mut b, true), S_OK);
    assert_eq!(submit_result(&OBJECT, &mut b), S_OK);
    assert_eq!(
        state(root.path()),
        Some(("one".into(), vec![("a".into(), "first a".into())]))
    );
    let mut none = block();
    assert_eq!(submit_async(&OBJECT, std::ptr::null(), &mut none), S_OK);
    assert_eq!(submit_result(&OBJECT, &mut none), E_INVALIDARG);
}

#[test]
fn a_read_after_an_async_submit_sees_the_committed_data() {
    let root = tempfile::tempdir().unwrap();
    let mut blocks: Vec<AsyncBlock> = (0..8).map(|_| block()).collect();
    for (i, b) in blocks.iter_mut().enumerate() {
        assert_eq!(async_update(root.path(), "one", &format!("a{i}"), b), S_OK);
    }
    // No wait on the blocks: the read orders itself after every pending commit.
    assert_eq!(
        state(root.path()),
        Some(("one".into(), vec![("a".into(), "a7".into())]))
    );
    for b in &mut blocks {
        assert_eq!(xasync::XAsyncGetStatus(b, true), S_OK);
    }
}

#[test]
fn a_replace_leaves_one_whole_version_and_no_staging() {
    let root = tempfile::tempdir().unwrap();
    let dir = container_dir(root.path(), "Slot");
    let mut b = block();
    assert_eq!(update(root.path(), "one", &[("a", Some("old"))]), S_OK);
    assert_eq!(async_update(root.path(), "two", "new", &mut b), S_OK);
    assert_eq!(xasync::XAsyncGetStatus(&mut b, true), S_OK);
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["v2".to_owned()]);
    assert_eq!(
        state(root.path()),
        Some(("two".into(), vec![("a".into(), "new".into())]))
    );
}

#[test]
fn a_version_of_another_container_does_not_cost_the_save() {
    // Zeros in place of the names, as a disk can leave them after a power cut,
    // and a whole version of another container.
    for bytes in [vec![0; 8], manifest("Other", "x", &["a"])] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
        let newer = container_dir(root, "Slot").join("v2");
        std::fs::create_dir(&newer).unwrap();
        std::fs::write(newer.join("0"), "x").unwrap();
        std::fs::write(newer.join(MANIFEST), bytes).unwrap();
        assert_eq!(state(root), old_state());
        assert_eq!(update(root, "two", &[("a", Some("new a"))]), S_OK);
        assert_eq!(state(root).unwrap().0, "two");
    }
}

#[test]
fn a_converted_container_found_with_its_old_folder_is_listed_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(update(root, "one", &[("a", Some("old a"))]), S_OK);
    let old = root.join(file_name("Slot"));
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("a"), "older a").unwrap();
    assert_eq!(containers(root), [("Slot".to_owned(), container_dir(root, "Slot"))]);
    assert!(!old.exists());
}

#[cfg(windows)]
#[test]
fn a_save_waits_out_a_program_that_holds_a_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(update(root, "one", &[("a", Some("old a"))]), S_OK);
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(container_dir(root, "Slot").join("v1").join(MANIFEST))
        .unwrap();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            drop(held);
        });
        assert_eq!(update(root, "two", &[("a", Some("new a"))]), S_OK);
    });
    assert_eq!(state(root).unwrap().0, "two");
}

/// A virus scanner holds what was just written: the load waits for it.
#[cfg(windows)]
#[test]
fn a_file_held_for_a_moment_does_not_fail_the_load() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(update(root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
    for file in [MANIFEST, "1"] {
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(container_dir(root, "Slot").join("v1").join(file))
            .unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                drop(held);
            });
            let c = Provider { root: root.into() }.container("Slot");
            let blobs = read(&c, None).unwrap_or_else(|e| panic!("{file} was held: {e:#x}"));
            assert_eq!(blobs.len(), 2);
        });
    }
}

#[test]
fn only_a_held_file_is_tried_again() {
    let mut tries = 0;
    let result: std::io::Result<()> = while_held(|| {
        tries += 1;
        Err(std::io::Error::from(std::io::ErrorKind::NotFound))
    });
    assert!(result.is_err());
    assert_eq!(tries, 1);
}

#[test]
fn the_end_of_the_process_waits_for_a_submitted_save() {
    let root = tempfile::tempdir().unwrap();
    let mut block = block();
    assert_eq!(async_update(root.path(), "one", "a", &mut block), S_OK);
    assert!(worker::settle_all(std::time::Duration::from_secs(20)));
    assert_eq!(state(root.path()).unwrap().0, "one");
    xasync::XAsyncGetStatus(&mut block, true);
}
