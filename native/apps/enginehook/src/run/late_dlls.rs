//! The title's own DLLs: which ones are its, and the ones it loads after its start.

use anyhow::Result;

#[cfg(windows)]
pub(super) fn title_dll(host: &enginehook_hle::HostPolicy, dll: &str) -> bool {
    // Graphics system DLLs and host-served libraries are never package files.
    !crate::native_host::not_a_package_dll(dll)
        && !host.allows(dll)
        && !enginehook_hle::registry().iter().any(|m| m.serves(dll))
}

#[cfg(any(windows, test))]
pub(super) fn absent_title_dlls(
    imported: &[&str],
    mapped: &[&str],
    wanted: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut absent: Vec<String> = Vec::new();
    for &dll in imported {
        let known = |list: &[&str]| list.iter().any(|m| m.eq_ignore_ascii_case(dll));
        if wanted(dll) && !known(mapped) && !absent.iter().any(|a| a.eq_ignore_ascii_case(dll)) {
            absent.push(dll.to_owned());
        }
    }
    absent
}

#[cfg(windows)]
pub(super) struct LateDlls {
    pub(super) host: enginehook_hle::HostPolicy,
    pub(super) title_dir: std::path::PathBuf,
    pub(super) cache_dir: std::path::PathBuf,
    pub(super) policy: enginehook_loader::UnimplementedPolicy,
    pub(super) mapped: std::sync::Mutex<Vec<(String, enginehook_loader::LoadedImage)>>,
    pub(super) lock: LoaderLock,
}

#[cfg(windows)]
impl LateDlls {
    pub(super) fn load(
        &self,
        file: &str,
        show: impl Fn(&str, enginehook_loader::BindReport),
    ) -> Result<Option<usize>> {
        self.load_with(
            file,
            |wanted| enginehook_loader::load_title_dll(file, &self.title_dir, &self.cache_dir, wanted),
            |name, dll, resolver| {
                println!(
                    "title dll      {name} at {:#x} (loaded by the title)",
                    dll.base()
                );
                show(name, dll.bind_imports(resolver, self.policy)?);
                Ok(())
            },
            |_, dll| {
                unsafe { dll.attach() }
            },
        )
    }

    pub(super) fn load_with(
        &self,
        file: &str,
        map: impl FnOnce(&dyn Fn(&str) -> bool) -> Result<Vec<(String, enginehook_loader::LoadedImage)>>,
        mut bind: impl FnMut(
            &str,
            &enginehook_loader::LoadedImage,
            &dyn enginehook_loader::ImportResolver,
        ) -> Result<()>,
        mut attach: impl FnMut(&str, &enginehook_loader::LoadedImage) -> Result<()>,
    ) -> Result<Option<usize>> {
        use enginehook_hle::runtime::{forget_image, image_named, publish_images, stage_image_path};
        self.lock.hold(|| {
            if let Some(base) = image_named(file) {
                return Ok(Some(base));
            }
            let new = {
                let mut mapped = self.mapped.lock().unwrap_or_else(|e| e.into_inner());
                let wanted = |dll: &str| title_dll(&self.host, dll) && image_named(dll).is_none();
                let new = map(&wanted)?;
                let hle = enginehook_hle::HleResolver::new(self.host.clone());
                let host = crate::native_host::HostExports { inner: &hle };
                let old = enginehook_loader::WithTitleDlls { inner: &host, dlls: &mapped };
                let resolver = enginehook_loader::WithTitleDlls {
                    inner: &old,
                    dlls: &new,
                };
                let bound = (|| -> Result<()> {
                    for (name, dll) in &new {
                        bind(name, dll, &resolver)?;
                    }
                    Ok(())
                })();
                if let Err(error) = bound {
                    for (_, dll) in new.into_iter().rev() {
                        unsafe { dll.unload() };
                    }
                    return Err(error);
                }
                for (name, dll) in &new {
                    stage_image_path(dll.base(), &self.title_dir.join(name));
                }
                mapped.extend(new.iter().cloned());
                new
            };
            if new.is_empty() {
                return Ok(None);
            }
            let failed = new.iter().enumerate().find_map(|(i, (name, dll))| {
                attach(name, dll)
                    .err()
                    .map(|e| (i, e.context(format!("attaching {name}"))))
            });
            let bases: Vec<_> = new.iter().map(|(_, d)| d.base()).collect();
            let Some((i, error)) = failed else {
                publish_images(&bases);
                return Ok(new.last().map(|(_, dll)| dll.base()));
            };
            self.mapped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(_, d)| !bases.contains(&d.base()));
            for (_, done) in new[..=i].iter().rev() {
                unsafe { done.detach() };
            }
            for (_, dll) in new.into_iter().rev() {
                forget_image(dll.base());
                unsafe { dll.unload() };
            }
            Err(error)
        })
    }
}

#[cfg(windows)]
#[derive(Default)]
pub(super) struct LoaderLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

#[cfg(windows)]
impl LoaderLock {
    pub(super) fn hold<T>(&self, f: impl FnOnce() -> T) -> T {
        let me = std::thread::current().id();
        let lock = || self.owner.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut owner = lock();
            while owner.0.is_some_and(|o| o != me) {
                owner = self.free.wait(owner).unwrap_or_else(|e| e.into_inner());
            }
            *owner = (Some(me), owner.1 + 1);
        }
        let result = f();
        let mut owner = lock();
        owner.1 -= 1;
        if owner.1 == 0 {
            owner.0 = None;
            self.free.notify_one();
        }
        result
    }
}
