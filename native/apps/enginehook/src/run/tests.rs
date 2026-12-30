//! Unit tests of `run/`, kept beside it so that file stays under the line limit.

#[cfg(test)]
mod package_tests {
    use crate::run::archives::check_package_files;

    #[test]
    fn a_missing_required_file_stops_the_run_unless_skipped() {
        let build = &enginehook_game::KNOWN_BUILDS[0];
        assert!(!build.required_files.is_empty());
        let dir = std::env::temp_dir().join(format!("enginehook-package-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let err = check_package_files(build, &dir, true, None).unwrap_err().to_string();
        assert!(err.contains("ttdb_graphics.ttpf") && err.contains("ENGINEHOOK_SKIP_FILE_CHECK=1"), "{err}");
        assert!(check_package_files(build, &dir, true, Some("1")).is_ok());
        assert!(check_package_files(build, &dir, false, None).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod absent_tests {
    use crate::run::late_dlls::absent_title_dlls;

    #[test]
    fn title_dlls_missing_from_the_folder_are_named_once() {
        let wanted = |dll: &str| {
            !["KERNEL32.dll", "d3d12_xs.dll"]
                .iter()
                .any(|h| h.eq_ignore_ascii_case(dll))
        };
        let imported = [
            "KERNEL32.dll",
            "d3d12_xs.dll",
            "XboxBvhBuilder.dll",
            "MSVCP140.dll",
            "Bink2Scarlett.dll",
            "xboxbvhbuilder.dll",
        ];
        let mapped = ["msvcp140.dll"];
        assert_eq!(
            absent_title_dlls(&imported, &mapped, &wanted),
            ["XboxBvhBuilder.dll", "Bink2Scarlett.dll"]
        );
    }

    #[test]
    fn a_complete_package_has_nothing_absent() {
        let wanted = |dll: &str| dll.starts_with("Title");
        assert!(absent_title_dlls(&["Title.dll", "Host.dll"], &["TITLE.DLL"], &wanted).is_empty());
        assert!(absent_title_dlls(&[], &[], &wanted).is_empty());
    }

    #[test]
    fn the_graphics_system_dlls_are_not_required() {
        use crate::run::late_dlls::title_dll;
        let host = enginehook_hle::HostPolicy::none();
        assert!(
            !title_dll(&host, "xmem.dll"),
            "the native host backend owns xmem"
        );
        assert!(
            !title_dll(&host, "d3d12_xs.dll"),
            "the native host backend owns D3D12.X"
        );
        assert!(
            !title_dll(&host, "xcrdapi.dll"),
            "the native host backend owns DStorage"
        );
        assert!(!title_dll(&host, "xg_xs.dll"), "the native host serves the XG library");
        assert!(!title_dll(&host, "amd_fidelityfx_loader_xbox.dll"), "the upscaler seam owns its four imports");
        assert!(
            title_dll(&host, "Title.dll"),
            "an ordinary title DLL is still required"
        );
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, Mutex};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("enginehook-late-dll-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_unique_dll(dir: &Path, name: &str, tag: &[u8]) {
        let mut bytes = std::fs::read(
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\version.dll"),
        )
        .unwrap();
        bytes.extend_from_slice(tag);
        std::fs::write(dir.join(name), bytes).unwrap();
    }

    fn load_prepared(
        title_dir: &Path,
        cache_dir: &Path,
        name: &str,
    ) -> enginehook_loader::LoadedImage {
        let original = std::fs::read(title_dir.join(name)).unwrap();
        let prepared = enginehook_loader::prepare(&original).unwrap();
        enginehook_loader::load(&prepared, cache_dir).unwrap()
    }

    fn is_module_mapped(base: usize) -> bool {
        const FROM_ADDRESS: u32 = 0x4;
        const UNCHANGED_REFCOUNT: u32 = 0x2;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleHandleExW(
                flags: u32,
                module_name: *const u16,
                module: *mut *mut c_void,
            ) -> i32;
        }
        let mut handle = std::ptr::null_mut();
        unsafe {
            GetModuleHandleExW(
                FROM_ADDRESS | UNCHANGED_REFCOUNT,
                base as *const u16,
                &mut handle,
            ) != 0
        }
    }

    fn wide_nul(text: &str) -> Vec<u16> {
        std::ffi::OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn late_dlls(title_dir: &Path, cache_dir: &Path) -> Arc<crate::run::late_dlls::LateDlls> {
        let mut host = enginehook_hle::HostPolicy::default();
        host.allow.push("msvcrt.dll".to_owned());
        Arc::new(crate::run::late_dlls::LateDlls {
            host,
            title_dir: title_dir.to_owned(),
            cache_dir: cache_dir.to_owned(),
            policy: enginehook_loader::UnimplementedPolicy::Trap,
            mapped: Mutex::new(Vec::new()),
            lock: crate::run::late_dlls::LoaderLock::default(),
        })
    }

    fn cleanup_loaded(late: &crate::run::late_dlls::LateDlls, bases: &[usize]) {
        let mut removed = Vec::new();
        {
            let mut mapped = late.mapped.lock().unwrap();
            let mut i = 0;
            while i < mapped.len() {
                if bases.contains(&mapped[i].1.base()) {
                    removed.push(mapped.remove(i).1);
                } else {
                    i += 1;
                }
            }
        }
        for dll in removed.into_iter().rev() {
            enginehook_hle::runtime::forget_image(dll.base());
            unsafe {
                dll.detach();
                dll.unload();
            }
        }
    }

    static MODULE_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn late_dll_stays_hidden_from_other_threads_during_attach_and_rolls_back_on_failure() {
        let _serial = MODULE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use enginehook_hle::modules::kernel::{GetModuleFileNameW, GetModuleHandleW};
        use enginehook_hle::runtime::{image_named, image_path};

        let title = TempDir::new("fail-title");
        let cache = TempDir::new("fail-cache");
        let dep_name = "late_fail_dep.dll";
        let top_name = "late_fail_top.dll";
        write_unique_dll(title.path(), dep_name, b"late-fail-dep-1");
        write_unique_dll(title.path(), top_name, b"late-fail-top-1");
        let late = late_dlls(title.path(), cache.path());

        let entered = Arc::new(Barrier::new(2));
        let checked = Arc::new(Barrier::new(2));
        let bases = Arc::new(Mutex::new((0usize, 0usize)));

        let observer_entered = entered.clone();
        let observer_checked = checked.clone();
        let observer_bases = bases.clone();
        let observer = std::thread::spawn(move || {
            observer_entered.wait();
            let (dep_base, top_base) = *observer_bases.lock().unwrap();
            let seen = (
                image_named(dep_name),
                image_named(top_name),
                GetModuleHandleW(wide_nul(dep_name).as_ptr()) as usize,
                GetModuleHandleW(wide_nul(top_name).as_ptr()) as usize,
                image_path(dep_base),
                image_path(top_base),
            );
            observer_checked.wait();
            seen
        });

        let title_dir = title.path().to_owned();
        let cache_dir = cache.path().to_owned();
        let outcome = late.load_with(
            top_name,
            |_| {
                let dep = load_prepared(&title_dir, &cache_dir, dep_name);
                let top = load_prepared(&title_dir, &cache_dir, top_name);
                *bases.lock().unwrap() = (dep.base(), top.base());
                Ok(vec![(dep_name.to_owned(), dep), (top_name.to_owned(), top)])
            },
            |_, dll, resolver| {
                dll.bind_imports(resolver, late.policy)?;
                Ok(())
            },
            |name, dll| {
                unsafe { dll.attach() }?;
                if name == top_name {
                    let (dep_base, top_base) = *bases.lock().unwrap();
                    assert_eq!(image_named(dep_name), Some(dep_base));
                    assert_eq!(image_named(top_name), Some(top_base));
                    let mut buf = [0u16; 512];
                    let len = GetModuleFileNameW(
                        dll.base() as *mut c_void,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                    ) as usize;
                    let reported = String::from_utf16_lossy(&buf[..len]);
                    assert!(
                        reported.to_ascii_lowercase().ends_with(top_name),
                        "loading thread should see title path during DllMain, got {reported}"
                    );
                    entered.wait();
                    checked.wait();
                    anyhow::bail!("DllMain returned FALSE");
                }
                Ok(())
            },
        );

        let (other_dep, other_top, other_dep_h, other_top_h, other_dep_path, other_top_path) =
            observer.join().unwrap();
        assert!(outcome.is_err(), "failed attach must propagate error");

        assert_eq!(
            other_dep, None,
            "other thread observed dep before attach finished"
        );
        assert_eq!(
            other_top, None,
            "other thread observed top before attach finished"
        );
        assert_eq!(other_dep_h, 0, "GetModuleHandleW exposed unattached dep");
        assert_eq!(other_top_h, 0, "GetModuleHandleW exposed unattached top");
        assert_eq!(
            other_dep_path, None,
            "image_path exposed unattached dep to other thread"
        );
        assert_eq!(
            other_top_path, None,
            "image_path exposed unattached top to other thread"
        );

        let (dep_base, top_base) = *bases.lock().unwrap();
        assert_eq!(image_named(dep_name), None);
        assert_eq!(image_named(top_name), None);
        assert_eq!(image_path(dep_base), None);
        assert_eq!(image_path(top_base), None);
        assert!(late.mapped.lock().unwrap().is_empty());
        assert_eq!(enginehook_loader::disable_thread_calls(dep_base), None);
        assert_eq!(enginehook_loader::disable_thread_calls(top_base), None);
        assert!(
            !is_module_mapped(dep_base),
            "dep must be unmapped after rollback"
        );
        assert!(
            !is_module_mapped(top_base),
            "top must be unmapped after rollback"
        );
    }

    #[test]
    fn late_dll_publishes_to_other_threads_only_after_attach_succeeds() {
        let _serial = MODULE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use enginehook_hle::modules::kernel::GetModuleHandleW;
        use enginehook_hle::runtime::image_named;

        let title = TempDir::new("ok-title");
        let cache = TempDir::new("ok-cache");
        let dll_name = "late_ok_pub.dll";
        write_unique_dll(title.path(), dll_name, b"late-ok-pub-1");
        let late = late_dlls(title.path(), cache.path());

        let entered = Arc::new(Barrier::new(2));
        let checked = Arc::new(Barrier::new(2));
        let published = Arc::new(Barrier::new(2));

        let o_entered = entered.clone();
        let o_checked = checked.clone();
        let o_published = published.clone();
        let o_late = late.clone();
        let observer = std::thread::spawn(move || {
            o_entered.wait();
            let during_named = image_named(dll_name);
            let during_handle = GetModuleHandleW(wide_nul(dll_name).as_ptr()) as usize;
            o_checked.wait();
            o_published.wait();
            let after_named = image_named(dll_name);
            let after_handle = GetModuleHandleW(wide_nul(dll_name).as_ptr()) as usize;
            let after_load = o_late.load(dll_name, |_, _| {}).unwrap();
            (
                during_named,
                during_handle,
                after_named,
                after_handle,
                after_load,
            )
        });

        let title_dir = title.path().to_owned();
        let cache_dir = cache.path().to_owned();
        let loaded_base = late
            .load_with(
                dll_name,
                |wanted| enginehook_loader::load_title_dll(dll_name, &title_dir, &cache_dir, wanted),
                |_, dll, resolver| {
                    dll.bind_imports(resolver, late.policy)?;
                    Ok(())
                },
                |_, dll| {
                    unsafe { dll.attach() }?;
                    entered.wait();
                    checked.wait();
                    Ok(())
                },
            )
            .unwrap()
            .expect("title DLL loaded");
        published.wait();

        let (during_named, during_handle, after_named, after_handle, after_load) =
            observer.join().unwrap();
        let mapped_count = late.mapped.lock().unwrap().len();
        cleanup_loaded(&late, &[loaded_base]);

        assert_eq!(
            during_named, None,
            "other thread saw DLL before attach finished"
        );
        assert_eq!(
            during_handle, 0,
            "GetModuleHandleW saw DLL before attach finished"
        );
        assert_eq!(after_named, Some(loaded_base));
        assert_eq!(after_handle, loaded_base);
        assert_eq!(after_load, Some(loaded_base));
        assert_eq!(
            mapped_count, 1,
            "re-loading published DLL must not map a duplicate"
        );
        assert!(late.mapped.lock().unwrap().is_empty());
        assert!(!is_module_mapped(loaded_base));
    }

    #[test]
    fn late_dll_bind_failure_unloads_all_mapped_dlls_and_leaves_no_stale_paths() {
        let _serial = MODULE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use enginehook_hle::runtime::{image_named, image_path};

        let title = TempDir::new("bind-title");
        let cache = TempDir::new("bind-cache");
        let dep_name = "late_bind_dep.dll";
        let top_name = "late_bind_top.dll";
        write_unique_dll(title.path(), dep_name, b"late-bind-dep-1");
        write_unique_dll(title.path(), top_name, b"late-bind-top-1");
        let late = late_dlls(title.path(), cache.path());

        let title_dir = title.path().to_owned();
        let cache_dir = cache.path().to_owned();
        let mut bases = (0usize, 0usize);
        let outcome = late.load_with(
            top_name,
            |_| {
                let dep = load_prepared(&title_dir, &cache_dir, dep_name);
                let top = load_prepared(&title_dir, &cache_dir, top_name);
                bases = (dep.base(), top.base());
                Ok(vec![(dep_name.to_owned(), dep), (top_name.to_owned(), top)])
            },
            |name, dll, resolver| {
                if name == top_name {
                    anyhow::bail!("simulated bind failure on {name}");
                }
                dll.bind_imports(resolver, late.policy)?;
                Ok(())
            },
            |_, _| panic!("attach must never run after bind failure"),
        );

        assert!(outcome.is_err(), "bind failure must return Err");
        let (dep_base, top_base) = bases;
        assert_eq!(
            image_named(dep_name),
            None,
            "dep path leaked into IMAGE_PATHS after bind failure"
        );
        assert_eq!(image_named(top_name), None);
        assert_eq!(image_path(dep_base), None);
        assert_eq!(image_path(top_base), None);
        assert!(late.mapped.lock().unwrap().is_empty());
        assert_eq!(
            enginehook_loader::disable_thread_calls(dep_base),
            None,
            "dep stayed in threads::IMAGES"
        );
        assert_eq!(
            enginehook_loader::disable_thread_calls(top_base),
            None,
            "top stayed in threads::IMAGES"
        );
        assert!(
            !is_module_mapped(dep_base),
            "dep remained mapped after bind failure"
        );
        assert!(
            !is_module_mapped(top_base),
            "top remained mapped after bind failure"
        );
    }

    #[test]
    fn late_dll_reentrant_load_keeps_outer_hidden_and_inner_published_independently() {
        let _serial = MODULE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use enginehook_hle::runtime::image_named;

        let title = TempDir::new("reent-title");
        let cache = TempDir::new("reent-cache");
        let outer_name = "late_reent_outer.dll";
        let inner_name = "late_reent_inner.dll";
        write_unique_dll(title.path(), outer_name, b"late-reent-outer-1");
        write_unique_dll(title.path(), inner_name, b"late-reent-inner-1");
        let late = late_dlls(title.path(), cache.path());

        let entered = Arc::new(Barrier::new(2));
        let checked = Arc::new(Barrier::new(2));

        let o_entered = entered.clone();
        let o_checked = checked.clone();
        let observer = std::thread::spawn(move || {
            o_entered.wait();
            let during = (image_named(outer_name), image_named(inner_name));
            o_checked.wait();
            during
        });

        let title_dir = title.path().to_owned();
        let cache_dir = cache.path().to_owned();
        let mut outer_base = 0usize;
        let mut inner_base = 0usize;
        let outcome = late.load_with(
            outer_name,
            |wanted| enginehook_loader::load_title_dll(outer_name, &title_dir, &cache_dir, wanted),
            |_, dll, resolver| {
                dll.bind_imports(resolver, late.policy)?;
                Ok(())
            },
            |_, dll| {
                unsafe { dll.attach() }?;
                outer_base = dll.base();
                assert_eq!(late.load(outer_name, |_, _| {}).unwrap(), Some(outer_base));
                inner_base = late
                    .load(inner_name, |_, _| {})
                    .unwrap()
                    .expect("inner loaded");
                assert_ne!(inner_base, outer_base);
                entered.wait();
                checked.wait();
                anyhow::bail!("outer DllMain returned FALSE");
            },
        );

        let (other_outer, other_inner) = observer.join().unwrap();
        assert!(outcome.is_err());

        let inner_still_visible = image_named(inner_name);
        let outer_after = image_named(outer_name);
        let mapped_bases: Vec<usize> = late
            .mapped
            .lock()
            .unwrap()
            .iter()
            .map(|(_, d)| d.base())
            .collect();
        let outer_still_mapped = is_module_mapped(outer_base);
        let inner_still_mapped = is_module_mapped(inner_base);
        cleanup_loaded(&late, &[inner_base]);

        assert_eq!(
            other_outer, None,
            "other thread saw outer while outer DllMain ran"
        );
        assert_eq!(
            other_inner,
            Some(inner_base),
            "completed inner DLL should be published"
        );
        assert_eq!(outer_after, None, "failed outer DLL must be forgotten");
        assert_eq!(
            inner_still_visible,
            Some(inner_base),
            "inner DLL must stay published after outer rollback"
        );
        assert_eq!(mapped_bases, [inner_base]);
        assert!(
            !outer_still_mapped,
            "outer DLL must be unmapped after rollback"
        );
        assert!(inner_still_mapped, "inner DLL must remain mapped");
    }

    #[test]
    fn loader_lock_is_reentrant_and_exclusive() {
        let lock = Arc::new(crate::run::late_dlls::LoaderLock::default());
        assert_eq!(lock.hold(|| lock.hold(|| 7)), 7);
        let order = Arc::new(Mutex::new(Vec::new()));
        let other = lock.hold(|| {
            let (theirs, their_order) = (lock.clone(), order.clone());
            let other = std::thread::spawn(move || {
                theirs.hold(|| their_order.lock().unwrap().push(2));
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            order.lock().unwrap().push(1);
            other
        });
        other.join().unwrap();
        assert_eq!(*order.lock().unwrap(), [1, 2]);
    }
}

#[cfg(all(test, windows))]
mod startup_archive_tests {
    #[test]
    fn the_startup_archive_is_checked_before_the_title_runs() {
        let build = enginehook_game::identify("B99F876B74D4A77F03AF5F878223B27BD647B5C35A79D5DECD9F716504239E93").unwrap();
        assert_eq!((build.label, build.startup_archive), ("Xbox Series master", "appdata0.rpf"));
        let dir = std::env::temp_dir().join(format!("enginehook-startup-archive-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        assert!(crate::run::archives::check_startup_archive(&file("rpf9.rpf", b"9FPR\0\0\0\0")).is_ok());
        let cases = [
            (file("rpf7.rpf", b"RPF7\0\0\0\0"), "is not an RPF9 archive"),
            (file("short.rpf", b"9F"), "cannot read the startup archive"),
            (dir.join("missing.rpf"), "cannot read the startup archive"),
        ];
        for (path, says) in cases {
            let error = format!("{:#}", crate::run::archives::check_startup_archive(&path).unwrap_err());
            assert!(error.contains(says) && error.contains(&path.display().to_string()), "{error}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_archives_of_the_package_are_named() {
        let dir = std::env::temp_dir().join(format!("enginehook-archives-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["pack/story000_restofworld", "pack/story000/data", "backup"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let file = |name: &str, bytes: &[u8]| std::fs::write(dir.join(name), bytes).unwrap();
        file("appdata0.rpf", b"9FPR\0\0\0\0");
        file("levels.RPF", b"9FPR\0\0\0\0");
        file("audio.rpf", &[0; 64]);
        file("pack/story000/data/maps.rpf", b"9FPR\0\0\0\0");
        file("pack/story000_restofworld/story000_restofworld.rpf", &[0; 64]);
        file("pack/story000/data/short.rpf", b"9F");
        file("pack/story000/data/maps.ttpf", &[0; 64]);
        file("backup/appdata0.rpf", &[0; 64]);
        file("notes.txt", b"not an archive");
        let damaged: Vec<String> = crate::run::archives::damaged_archives(&dir)
            .iter()
            .map(|p| p.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/"))
            .collect();
        assert_eq!(
            damaged,
            ["audio.rpf", "pack/story000/data/short.rpf", "pack/story000_restofworld/story000_restofworld.rpf"]
        );
        let error = format!("{:#}", crate::run::archives::check_archives(&dir, &[]).unwrap_err());
        assert!(error.starts_with("3 of the game's archives") && error.contains("audio.rpf"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
        let whole = std::env::temp_dir().join(format!("enginehook-archives-whole-{}", std::process::id()));
        std::fs::create_dir_all(whole.join("pack/a")).unwrap();
        std::fs::write(whole.join("common.rpf"), b"9FPR\0\0\0\0").unwrap();
        std::fs::write(whole.join("pack/a/b.rpf"), b"9FPR\0\0\0\0").unwrap();
        assert!(crate::run::archives::check_archives(&whole, &["common.rpf"]).is_ok());
        let _ = std::fs::remove_dir_all(&whole);
    }

    #[test]
    fn missing_archives_are_named_with_their_look_alikes() {
        let build = enginehook_game::identify("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93").unwrap();
        assert_eq!(build.archives.len(), 12);
        assert!(build.archives.contains(&build.startup_archive));
        let dir = std::env::temp_dir().join(format!("enginehook-archives-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in build.archives.iter().filter(|n| !["appdata0.rpf", "levels.rpf", "data.rpf"].contains(n)) {
            std::fs::write(dir.join(name), b"9FPR\0\0\0\0").unwrap();
        }
        std::fs::write(dir.join("appdata0 (1).rpf"), b"9FPR\0\0\0\0").unwrap();
        std::fs::write(dir.join("levels(2).rpf"), b"9FPR\0\0\0\0").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        let missing = crate::run::archives::missing_archives(&dir, build.archives);
        assert_eq!(
            missing,
            [
                ("appdata0.rpf".to_owned(), vec!["appdata0 (1).rpf".to_owned()]),
                ("data.rpf".to_owned(), vec![]),
                ("levels.rpf".to_owned(), vec!["levels(2).rpf".to_owned()]),
            ]
        );
        let error = format!("{:#}", crate::run::archives::check_archives(&dir, build.archives).unwrap_err());
        assert!(error.starts_with("3 of the game's archives are not beside"), "{error}");
        assert!(error.contains("appdata0.rpf (there is appdata0 (1).rpf: rename it"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod known_build_tests {
    use crate::run::known_build;

    #[test]
    fn a_game_of_another_version_is_refused_and_the_right_one_named() {
        let known = &enginehook_game::KNOWN_BUILDS[0];
        assert_eq!(known_build(known.blake3).unwrap().label, known.label);
        let error = known_build(&"0".repeat(64)).unwrap_err().to_string();
        assert!(error.contains(&"0".repeat(64)) && error.contains(known.blake3) && error.contains(known.label), "{error}");
    }
}
