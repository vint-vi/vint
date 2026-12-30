use super::*;

pub(super) fn files_folder(config: Option<&str>) -> Option<PathBuf> {
    let saves = runtime::title().saves();
    if saves.parent().is_none_or(|p| p.as_os_str().is_empty()) {
        return None;
    }
    Some(files_folder_in(&saves, config))
}

pub(super) fn files_folder_in(saves: &Path, config: Option<&str>) -> PathBuf {
    let config = config.filter(|c| !c.is_empty()).unwrap_or("default");
    saves
        .join("files")
        .join(format!("{:016X}", xuser::XUID))
        .join(file_name(config))
}

pub(super) static FILES_FOLDER: u8 = 0;

pub(super) extern "system" fn files_folder_async(
    _: This,
    _user: *const c_void,
    config: *const c_char,
    block: *mut AsyncBlock,
) -> HRESULT {
    let folder = files_folder(text(config).as_deref()).ok_or(NO_ACCESS);
    let result = folder.and_then(|dir| {
        std::fs::create_dir_all(&dir).map_err(|_| NO_ACCESS)?;
        #[cfg(windows)]
        let path = super::super::files::mount(&dir).map(|letter| format!("{letter}:\\"));
        #[cfg(not(windows))]
        let path = Some(dir.display().to_string());
        let mut bytes = path.ok_or(NO_ACCESS)?.into_bytes();
        bytes.push(0);
        Ok(bytes)
    });
    xasync::finished_with(block, (&raw const FILES_FOLDER).cast(), result)
}

pub(super) extern "system" fn files_folder_result(
    _: This,
    block: *mut AsyncBlock,
    size: usize,
    out: *mut c_char,
) -> HRESULT {
    let none = std::ptr::null_mut();
    xasync::XAsyncGetResult(
        block,
        (&raw const FILES_FOLDER).cast(),
        size,
        out.cast(),
        none,
    )
}

pub(super) extern "system" fn files_quota(
    _: This,
    _user: *const c_void,
    config: *const c_char,
    out: *mut i64,
) -> HRESULT {
    let Some(dir) = files_folder(text(config).as_deref()) else {
        return NO_ACCESS;
    };
    let used = storage::used_bytes(&dir);
    let left = QUOTA.saturating_sub(used).min(storage::disk_free(&dir));
    put(out, left as i64)
}
