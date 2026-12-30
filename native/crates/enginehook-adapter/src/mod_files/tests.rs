use std::ffi::{CStr, CString, c_char};
use std::sync::Mutex;

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, Role, decode, rows_text, shape};
use super::*;

fn file(key: &str) -> File {
    File { key: key.to_owned(), attributes: 0x20 }
}

fn one(prefix: &str, folder: &str, key: &str) -> Vec<Mount> {
    vec![Mount { prefix: prefix.to_owned(), folders: vec![Folder { owner: "a".to_owned(), folder: folder.to_owned(), files: vec![file(key)] }] }]
}

#[test]
fn a_title_path_gives_the_name_under_the_mount() {
    let mut buffer = [0u8; MAX_PATH + 1];
    let mut key = |path: &str| key_of(path.as_bytes(), b"common:/", &mut buffer).map(|k| String::from_utf8(k.to_vec()).unwrap());
    assert_eq!(key("common:/data/Levels/x.XML").as_deref(), Some("data/levels/x.xml"));
    assert_eq!(key("COMMON:\\data\\\\levels//x.xml").as_deref(), Some("data/levels/x.xml"));
    assert_eq!(key("common://data/x").as_deref(), Some("data/x"));
    assert_eq!(key("common:/"), None, "the mount itself is no file");
    assert_eq!(key("platform:/data/x"), None);
    assert_eq!(key("common"), None);
    assert_eq!(key(&format!("common:/{}", "a".repeat(MAX_PATH + 1))), None, "a name that does not fit is not ours");
    assert_eq!(key(&format!("common:/{}", "a".repeat(MAX_PATH))).map(|k| k.len()), Some(MAX_PATH));
}

#[test]
fn a_plan_the_hooks_could_not_answer_is_refused() {
    assert_eq!(check(&one("common:/", "z:/a/data/common", "data/x.xml")), Ok(()));
    assert_eq!(check(&[]), Ok(()));
    for (prefix, folder, key) in [
        ("common", "z:/a", "x"),
        ("Common:/", "z:/a", "x"),
        ("common:/", "z:/a/", "x"),
        ("common:/", "a/b", "x"),
        ("common:/", "z:\\a", "x"),
        ("common:/", "z:/a", ""),
        ("common:/", "z:/a", "/x"),
        ("common:/", "z:/a", "Data/x"),
        ("common:/", "z:/a", "data\\x"),
        ("common:/", "z:/a", "data//x"),
    ] {
        assert_eq!(check(&one(prefix, folder, key)), Err(BAD_PLAN), "{prefix} {folder} {key}");
    }
    let long = "d".repeat(MAX_PATH - "z:/a".len());
    assert_eq!(check(&one("common:/", "z:/a", &long)), Err(BAD_PLAN), "folder, slash and name must fit the title's 256 bytes");
    assert_eq!(check(&one("common:/", "z:/a", &long[1..])), Ok(()));
    let mut none = one("common:/", "z:/a", "x");
    none[0].folders[0].files[0].attributes = u32::MAX;
    assert_eq!(check(&none), Err(BAD_PLAN), "the title reads all ones as no file");
    none[0].folders.clear();
    assert_eq!(check(&none), Err(BAD_PLAN));
}

#[test]
fn the_rows_are_two_calls_of_one_mount_and_the_four_functions_called() {
    let table = SiteTable::parse(rows_text()).unwrap();
    let rows: Vec<_> = table.by_seam(SEAM).into_iter().map(|e| decode(e).unwrap()).collect();
    assert_eq!(rows.len(), table.sites.len());
    let shape = shape(&rows).unwrap();
    assert_eq!((shape.mount, shape.construct, shape.init, shape.mount_as, shape.unmount), (0x12c5670, 0x165fa50, 0x28cb210, 0x1fb2210, 0x28cb640));
    assert_eq!([rows[shape.calls[0]].rva, rows[shape.calls[1]].rva], [0x12c5646, 0x1fb222a]);
    assert_eq!((shape.class.object_size, shape.class.has_file_slot, shape.class.slots), (280, 45, 81));
    assert!(rows.iter().any(|r| r.form == Form::Entry { role: Role::Unmount, class: None }));
}

#[test]
fn rows_that_do_not_fit_are_refused_by_name() {
    let refused = |from: &str, to: &str| {
        let text = rows_text().replacen(from, to, 1);
        assert_ne!(text, rows_text(), "{from}");
        let table = SiteTable::parse(&text).unwrap();
        let rows: Result<Vec<_>, _> = table.by_seam(SEAM).into_iter().map(decode).collect();
        rows.and_then(|rows| shape(&rows).map(drop)).unwrap_err().name()
    };
    // Another function called, another count of entries, a missing role.
    assert_eq!(refused("target_rva = 0x12c5670", "target_rva = 0x12c5671"), "mod-data-site-row");
    assert_eq!(refused("has_file_slot = 45", "has_file_slot = 81"), "mod-data-site-row");
    assert_eq!(refused("role = \"unmount\"", "role = \"init\""), "mod-data-site-row");
    assert_eq!(refused("object_size = 280", "object_size = 272"), "mod-data-site-row");
    // Bytes that are not the row's digest.
    assert_eq!(refused("bytes = \"5657534883ec20\"", "bytes = \"5657534883ec28\""), "mod-data-site-row");
}

// A stand-in for the title, for the one test that runs both hooks: its
// functions do what the image's do to the object and the table, as read.
static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static FAKE_TABLE: [usize; 4] = [0; 4];

fn note(line: String) {
    CALLS.lock().unwrap().push(line);
}

extern "system" fn title_mount(prefix: *const c_char, device: usize, flag: u8) -> u32 {
    let prefix = unsafe { CStr::from_ptr(prefix) }.to_str().unwrap();
    note(format!("mount {prefix} {} flag={flag}", if device == 0x7171 { "title".to_owned() } else { owner(device) }));
    0xAB01
}

extern "system" fn title_construct(object: *mut u8) -> *mut u8 {
    unsafe { object.cast::<usize>().write(FAKE_TABLE.as_ptr() as usize) };
    object
}

extern "system" fn title_init(object: *mut u8, folder: *const c_char, read_only: u8, parent: usize) -> usize {
    let bytes = unsafe { CStr::from_ptr(folder) }.to_bytes_with_nul();
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), object.add(16), bytes.len());
        object.add(8).cast::<usize>().write(parent);
        object.add(276).write(read_only);
    }
    0
}

extern "system" fn title_mount_as(object: *mut u8, prefix: *const c_char) -> u32 {
    // The call inside the title's "mount as" is one of the two redirected.
    mounted(prefix, object as usize, unsafe { object.add(276).read() })
}

extern "system" fn title_unmount(device: usize) -> i64 {
    note(format!("unmount {}", owner(device)));
    0
}

fn owner(device: usize) -> String {
    let installed = INSTALLED.get().unwrap();
    installed.devices.iter().find(|d| d.object.load(Relaxed) == device).map_or("?".to_owned(), |d| d.owner.clone())
}

#[test]
fn the_mods_folders_go_last_on_the_titles_mount_and_answer_from_memory() {
    let folder = |owner: &str, keys: &[&str]| Folder { owner: owner.to_owned(), folder: format!("z:/{owner}/data/common"), files: keys.iter().map(|k| file(k)).collect() };
    let plan = vec![Mount { prefix: "common:/".to_owned(), folders: vec![folder("first", &["data/a.xml"]), folder("second", &["data/b.xml", "data/never.xml"])] }];
    assert_eq!(check(&plan), Ok(()));
    let title = Title {
        mount: title_mount as *const () as usize,
        construct: title_construct as *const () as usize,
        init: title_init as *const () as usize,
        mount_as: title_mount_as as *const () as usize,
        unmount: title_unmount as *const () as usize,
        vtable: FAKE_TABLE.as_ptr() as usize,
        local_device: 0x5150,
        object_size: 280,
    };
    let mut vtable: Box<[usize]> = vec![0; 2 + 81].into();
    vtable[2 + 45] = has_file as *const () as usize;
    let ours = vtable.as_ptr() as usize + 16;
    set_installed(title, vtable, &plan).unwrap();
    let installed = INSTALLED.get().unwrap();

    // A mount of another name is the title's alone.
    let other = CString::new("platform:/").unwrap();
    assert_eq!(mounted(other.as_ptr(), 0x7171, 0), 0xAB01, "the title's answer, whole");
    assert_eq!(std::mem::take(&mut *CALLS.lock().unwrap()), ["mount platform:/ title flag=0"]);

    // The title mounts the name: both mods follow, first then second.
    let common = CString::new("COMMON:/").unwrap();
    mounted(common.as_ptr(), 0x7171, 1);
    assert_eq!(std::mem::take(&mut *CALLS.lock().unwrap()), ["mount COMMON:/ title flag=1", "mount COMMON:/ first flag=1", "mount COMMON:/ second flag=1"]);
    let objects: Vec<usize> = installed.devices.iter().map(|d| d.object.load(Relaxed)).collect();
    for (&object, device) in objects.iter().zip(&installed.devices) {
        let object = object as *const u8;
        unsafe {
            assert_eq!(object.cast::<usize>().read(), ours, "our table of functions");
            assert_eq!(object.add(8).cast::<usize>().read(), 0x5150, "the title's local-disk device is the parent");
            assert_eq!(CStr::from_ptr(object.add(16).cast()), device.folder.as_c_str());
        }
    }

    // The title mounts one more source there: ours are taken off and put last again.
    mounted(common.as_ptr(), 0x7171, 0);
    assert_eq!(
        std::mem::take(&mut *CALLS.lock().unwrap()),
        ["mount COMMON:/ title flag=0", "unmount first", "mount COMMON:/ first flag=1", "unmount second", "mount COMMON:/ second flag=1"]
    );
    assert_eq!(objects, installed.devices.iter().map(|d| d.object.load(Relaxed)).collect::<Vec<_>>(), "made once");

    // Each device answers for its own files only, however the title writes the path.
    let ask = |device: usize, path: &str| has_file(objects[device] as *const u8, CString::new(path).unwrap().as_ptr());
    assert_eq!(ask(0, "common:/data/a.xml"), 0x20);
    assert_eq!(ask(0, "common:/data/b.xml"), -1);
    assert_eq!(ask(1, "Common:\\DATA\\b.xml"), 0x20);
    assert_eq!(ask(1, "common:/data/b.xml"), 0x20);
    assert_eq!(ask(1, "common:/data/missing.xml"), -1);
    assert_eq!(ask(1, "platform:/data/b.xml"), -1);
    assert_eq!(has_file(objects[1] as *const u8, std::ptr::null()), -1);

    let second = &installed.devices[1];
    assert_eq!(second.files[&b"data/b.xml"[..]].asked.load(Relaxed), 2);
    assert_eq!(second.files[&b"data/never.xml"[..]].asked.load(Relaxed), 0);
    assert_eq!((second.served.load(Relaxed), second.missed.load(Relaxed)), (1, 3));
    assert_eq!(installed.lookups.load(Relaxed), 7);
    log_run();
    assert_eq!(listed((0..30).map(|i| format!("{i:02}")).collect()).split(' ').count(), LISTED + 2, "the first names and how many more");
}
