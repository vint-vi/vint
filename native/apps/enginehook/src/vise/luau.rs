// VINT, 2026-12-30. VISE discovers flat scripts and sibling packages only
// through its directory watcher. Allow it to see one sealed selection.
use super::*;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION, GetAce, GetKernelObjectSecurity,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, SE_DACL_PROTECTED,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
};

pub(super) const INI: &[u8] = b"[vise]\ntick_hz = 60\ngame_tick = frame\nenable_plugin_watch = false\nenable_luau_watch = true\nscripts_dir = selected/scripts\nupdate_reminder = false\n";
pub(super) const SCRIPTS: &str = "selected/scripts/";
const DATA: &str = "selected/scripts/.data";

pub(super) fn storage(name: &str) -> bool {
    name.strip_prefix(DATA)
        .and_then(|s| s.strip_prefix('/'))
        .is_some_and(|s| !s.contains('/') && s.ends_with(".json"))
}

pub(super) fn pinned_file(path: &Path) -> Result<File> {
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the open file and the full output structure outlive the call.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    ensure!(
        ok != 0
            && info.nNumberOfLinks == 1
            && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "VISE refuses linked selection files"
    );
    Ok(file)
}

// The launcher creates one protected non-inheriting allow entry. The user
// can delete a stale selection after exit. During play sharing excludes
// deletion, replacement, and reparse writes to directories and code files.
fn sealed(file: &File) -> bool {
    let mut buf = [0u64; 64];
    let sd = buf.as_mut_ptr().cast();
    let mut size = 0;
    let (mut flags, mut rev) = (0, 0);
    let (mut present, mut defaulted) = (0, 0);
    let mut acl = std::ptr::null_mut();
    let mut ace = std::ptr::null_mut();
    // SAFETY: the OS constructs a self-relative descriptor in aligned buf.
    // All lookups are conditional on success and the pointers stay within it.
    unsafe {
        if GetKernelObjectSecurity(
            file.as_raw_handle(),
            DACL_SECURITY_INFORMATION,
            sd,
            size_of_val(&buf) as u32,
            &mut size,
        ) == 0
            || GetSecurityDescriptorControl(sd, &mut flags, &mut rev) == 0
            || flags & SE_DACL_PROTECTED == 0
            || GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) == 0
            || present == 0
            || acl.is_null()
            || (*acl).AceCount != 1
            || GetAce(acl, 0, &mut ace) == 0
            || ace.is_null()
        {
            return false;
        }
        let entry = ace.cast::<ACCESS_ALLOWED_ACE>();
        (*entry).Header.AceType == 0 // ACCESS_ALLOWED_ACE_TYPE
            && (*entry).Header.AceFlags == 0
            && usize::from((*entry).Header.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>()
            && (*entry).Mask == FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | DELETE
    }
}

pub(super) fn directory(path: &Path, seal: bool) -> Result<File> {
    let file = File::options()
        .read(true)
        .share_mode(if seal {
            FILE_SHARE_READ
        } else {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "VISE refuses linked directories"
    );
    ensure!(
        !seal || sealed(&file),
        "Luau selection needs locked script folders"
    );
    Ok(file)
}

pub(super) fn guard(name: &str, path: &Path, held: &mut Vec<File>) -> Result<()> {
    if name == "selected" || name.starts_with("selected/") {
        ensure!(
            matches!(
                name,
                "selected" | "selected/scripts" | "selected/scripts/lib" | DATA
            ) || name.starts_with("selected/scripts/lib/"),
            "unexpected Luau directory"
        );
        held.push(directory(path, name != DATA)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writable_folders_hardlinks_and_package_trees_are_not_script_snapshots() {
        let root = tempfile::tempdir().unwrap();
        let mut held = Vec::new();
        assert!(guard("selected", root.path(), &mut held).is_err());
        assert!(guard("selected/packages", root.path(), &mut held).is_err());
        assert!(guard("selected/scripts/.data", root.path(), &mut held).is_ok());
        assert!(storage("selected/scripts/.data/save.json"));
        assert!(!storage("selected/scripts/.data/save.luau"));
        assert!(!storage("selected/scripts/.data/unexpected/save.json"));
        let path = root.path().join("sample.luau");
        fs::write(&path, b"return 1").unwrap();
        let temp = root.path().join("tmp.json");
        fs::write(&temp, b"{}").unwrap();
        fs::rename(temp, root.path().join("state.json")).unwrap();
        let lock = pinned_file(&path).unwrap();
        assert!(fs::write(&path, b"return 2").is_err());
        assert!(fs::remove_file(&path).is_err());
        drop(lock);
        fs::hard_link(&path, root.path().join("alias")).unwrap();
        assert!(pinned_file(&path).is_err());
    }
}
