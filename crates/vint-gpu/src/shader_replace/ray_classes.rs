//! Opt in only when a reviewed ray replacement and all declared views
//! match. The original translation, binding checks and helper slots stay
//! with the ordinary replacement loader.
use super::{Container, File, FourCC};
use std::sync::OnceLock;

#[cfg(test)]
mod filter;

struct Kernel {
    id: &'static str,
    control_digest: &'static str,
    views: &'static [(u32, bool)],
    code: &'static [u8],
    routes: Option<Routes>,
    #[cfg(test)]
    control: &'static [u8],
}

struct Routes {
    plain: &'static [u8],
    classes: &'static [u8],
}

#[derive(Clone, Copy)]
struct Options {
    classes: bool,
    routes: bool,
}

fn options() -> Options {
    if !cfg!(test) {
        return Options { classes: false, routes: false };
    }
    static OPTIONS: OnceLock<Options> = OnceLock::new();
    *OPTIONS.get_or_init(|| Options {
        classes: std::env::var("VINT_NATIVE_RAY_CLASSES").as_deref() == Ok("1"),
        routes: std::env::var("VINT_NATIVE_RAY_ROUTES").as_deref() == Ok("1"),
    })
}

#[cfg(windows)]
static KERNELS: &[Kernel] = include!(concat!(env!("OUT_DIR"), "/ray_classes.rs"));
#[cfg(not(windows))]
static KERNELS: &[Kernel] = &[];

fn compatible(original: &[u8], trial: &[u8]) -> bool {
    let (Ok(a), Ok(b)) = (Container::parse(original), Container::parse(trial)) else {
        return false;
    };
    // In particular, PSV0 includes the full bindings, thread and wave
    // shape. The build pins both validated DXIL containers in full.
    [FourCC::PSV0, FourCC::SFI0, FourCC::ISG1, FourCC::OSG1]
        .into_iter()
        .all(|tag| matches!((a.part(tag), b.part(tag)), (Some(x), Some(y)) if x.data == y.data))
        && b.part(FourCC::RTS0).is_none()
}

fn select(opts: Options, hash: &str, stage: &str, file: &File) -> Option<&'static [u8]> {
    if !(opts.classes || opts.routes)
        || stage != "compute"
        || file.heap
        || file.interface.is_some()
        || file.digest_set
    {
        return None;
    }
    let kernel = KERNELS.iter().find(|k| k.id == hash)?;
    let code = match (opts.classes, opts.routes, kernel.routes.as_ref()) {
        (false, true, Some(routes)) => routes.plain,
        (true, true, Some(routes)) => routes.classes,
        (true, _, _) => kernel.code,
        _ => return None,
    };
    let views = file
        .views
        .iter()
        .map(|v| (v.k, v.slot, v.dword, v.positions));
    let wanted = kernel
        .views
        .iter()
        .enumerate()
        .map(|(k, &(word, positions))| (k as u8, 1, word, positions));
    if !views.eq(wanted)
        || blake3::hash(&file.bytes).to_hex().as_str() != kernel.control_digest
        || !compatible(&file.bytes, code)
    {
        return None;
    }
    Some(code)
}

pub(super) fn code(hash: &str, stage: &str, file: &File) -> Option<&'static [u8]> {
    let opts = options();
    let code = select(opts, hash, stage, file)?;
    let routes = KERNELS
        .iter()
        .any(|k| k.id == hash && k.routes.is_some() && opts.routes);
    if routes {
        tracing::info!(hash, classes = opts.classes, "native ray routes selected");
    } else {
        tracing::info!(hash, "native ray class tests selected");
    }
    Some(code)
}

// The driver can reject even a validated companion. Recheck the exact
// selection against the original immutable file before allowing a retry.
fn original<'a>(opts: Options, hash: &str, rejected: &[u8], file: &'a File) -> Option<&'a [u8]> {
    (select(opts, hash, "compute", file)? == rejected).then_some(file.bytes.as_slice())
}

pub(crate) fn ray_fallback(hash: &str, rejected: &[u8]) -> Option<&'static [u8]> {
    let files = super::FOLDER.get()?.as_ref().ok()?;
    let file = files.get(&(hash.to_owned(), "compute"))?;
    if super::quiet::select(hash, "compute", file) == Some(rejected) {
        return Some(&file.bytes);
    }
    original(options(), hash, rejected, file)
}

#[cfg(all(test, windows))]
mod tests {
    use super::super::{View, bindings};
    use super::*;

    #[test]
    #[ignore = "requires DXR 1.1 and private VINT_NATIVE_GATHER_DIR with the far ray PSO"]
    fn ray_routes_reference_pipelines() -> anyhow::Result<()> {
        use anyhow::{Context, ensure};
        use std::{fs, path::PathBuf};

        let stem = PathBuf::from(
            std::env::var_os("VINT_NATIVE_GATHER_DIR")
                .context("private compute analysis directory")?,
        )
        .join("f22a76fcb967ee59-fe2d907ea1e24ced7a76a7a6ae4bf8f5");
        let read = |extension: &str| -> anyhow::Result<Vec<u8>> {
            let path = stem.with_extension(extension);
            vint_core::ensure_outside_repo(&path)?;
            Ok(fs::read(path)?)
        };
        let bytes = read("rootsig")?;
        ensure!(
            blake3::hash(&bytes).to_hex().as_str()
                == "4b06ed5cd3249a8e497ce79561308ea0aa66b438516ac3ce9900b4dac9aa3277",
            "unexpected ray root"
        );
        let kernel = KERNELS
            .iter()
            .find(|k| k.id == "f22a76fcb967ee59")
            .context("pinned class companion")?;
        let routes = kernel
            .routes
            .as_ref()
            .context("both pinned route companions")?;
        ensure!(kernel.control == read("dxil")?, "unexpected ray control");
        let h = crate::host::host().context("D3D12 adapter")?;
        // SAFETY: the pinned root bytes live through signature creation.
        let root = unsafe { h.device.CreateRootSignature(0, &bytes)? };
        for (name, shader) in [
            ("ordinary", kernel.control),
            ("classes", kernel.code),
            ("routes", routes.plain),
            ("routes + classes", routes.classes),
        ] {
            ensure!(compatible(kernel.control, shader));
            crate::native_pass::companion(&h.device, &root, shader, name)
                .with_context(|| format!("could not create {name} ray PSO"))?;
            println!("{name}: {} bytes, {}", shader.len(), blake3::hash(shader));
        }
        Ok(())
    }

    #[test]
    fn ray_class_companions_require_original_code_and_exact_views() {
        // A different source revision or DXC version intentionally leaves
        // the matching entry out. Check every compiled pair.
        for k in KERNELS {
            let make = || File {
                path: Default::default(),
                vignette: None,
                bytes: k.control.to_vec(),
                digest_set: false,
                bindings: bindings(&Container::parse(k.control).unwrap()).unwrap(),
                views: k
                    .views
                    .iter()
                    .enumerate()
                    .map(|(i, &(dword, positions))| View {
                        k: i as u8,
                        slot: 1,
                        dword,
                        positions,
                    })
                    .collect(),
                heap: false,
                interface: None,
            };
            let off = Options {
                classes: false,
                routes: false,
            };
            let class = Options {
                classes: true,
                ..off
            };
            let route = Options {
                routes: true,
                ..off
            };
            let both = Options {
                classes: true,
                routes: true,
            };
            let mut variants = vec![(class, k.code)];
            if let Some(r) = &k.routes {
                assert_eq!(k.id, "f22a76fcb967ee59");
                assert_ne!(r.plain, r.classes);
                assert_ne!(r.plain, k.code);
                assert_ne!(r.classes, k.code);
                variants.extend([(route, r.plain), (both, r.classes)]);
            } else {
                assert!(select(route, k.id, "compute", &make()).is_none());
                assert_eq!(select(both, k.id, "compute", &make()), Some(k.code));
            }
            for (opts, code) in variants {
                let mut file = make();
                let choose = |f: &File| select(opts, k.id, "compute", f);
                assert_ne!(k.control, code);
                assert_eq!(choose(&file), Some(code));
                assert_eq!(original(opts, k.id, code, &file), Some(k.control));
                assert!(original(opts, k.id, &code[1..], &file).is_none());
                assert!(original(opts, k.id, k.control, &file).is_none());
                assert!(original(off, k.id, code, &file).is_none());
                assert!(select(off, k.id, "compute", &file).is_none());
                assert!(select(opts, k.id, "pixel", &file).is_none());
                assert!(select(opts, "0123456789abcdef", "compute", &file).is_none());
                file.views[0].positions ^= true;
                assert!(choose(&file).is_none());
                assert!(original(opts, k.id, code, &file).is_none());
                file.views[0].positions ^= true;
                file.views[0].dword += 1;
                assert!(choose(&file).is_none());
                file = make();
                file.views.swap(0, 1);
                assert!(choose(&file).is_none());
                file = make();
                file.heap = true;
                assert!(choose(&file).is_none());
                file.heap = false;
                file.interface = Some(Default::default());
                assert!(choose(&file).is_none());
                file.interface = None;
                file.digest_set = true;
                assert!(choose(&file).is_none());
                file.digest_set = false;
                file.bytes[30] ^= 1;
                assert!(choose(&file).is_none());
                assert!(!compatible(k.control, &code[..64]));
            }
        }
    }
}
