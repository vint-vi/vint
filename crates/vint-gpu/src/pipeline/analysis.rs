//! Bench-only inputs for offline analysis of selected compute and vertex/pixel
//! pipelines. Capture the final host code including any runtime replacement.
//! Each process writes into a fresh folder outside the source tree.
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

struct Capture {
    folder: PathBuf,
    programs: HashSet<String>,
    seen: Mutex<HashSet<String>>,
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn selection(text: &str) -> Option<HashSet<String>> {
    let mut set = HashSet::new();
    for name in text.split(',').map(str::trim) {
        if !hex(name, 16) || !set.insert(name.to_owned()) || set.len() > 32 {
            return None;
        }
    }
    Some(set)
}

fn configure(key: &str, kind: &str) -> anyhow::Result<Option<Capture>> {
    let Ok(list) = std::env::var(key) else {
        return Ok(None);
    };
    let programs = selection(&list).ok_or_else(|| {
        anyhow::anyhow!("expected 1 to 32 different 16-digit lowercase program hashes")
    })?;
    let folder = std::env::current_dir()?.join(format!("{kind}-{}", std::process::id()));
    vint_core::ensure_outside_repo(&folder)?;
    std::fs::create_dir(&folder)?;
    tracing::info!(
        selected = programs.len(),
        kind,
        "Vint private pipeline analysis enabled"
    );
    Ok(Some(Capture {
        folder,
        programs,
        seen: Mutex::new(HashSet::new()),
    }))
}

fn write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    vint_core::ensure_outside_repo(path)?;
    std::fs::File::create_new(path)?.write_all(bytes)?;
    Ok(())
}

pub(super) fn record(program: &str, name: &str, root: &[u8], dxil: &[u8]) {
    static DEST: OnceLock<Option<Capture>> = OnceLock::new();
    let Some(base) = output(&DEST, "VINT_ANALYSE_COMPUTE", "compute", program, name) else {
        return;
    };
    let pair = format!("{program}-{name}");
    if let Err(error) = write(&base.with_extension("rootsig"), root)
        .and_then(|_| write(&base.with_extension("dxil"), dxil))
    {
        tracing::warn!(%error, %pair, "Vint incomplete compute analysis pair");
    } else {
        tracing::info!(%pair, "Vint compute analysis pair saved");
    }
}

fn output(
    dest: &OnceLock<Option<Capture>>,
    key: &str,
    kind: &str,
    program: &str,
    name: &str,
) -> Option<PathBuf> {
    let capture = dest
        .get_or_init(|| {
            configure(key, kind).unwrap_or_else(|error| {
                tracing::warn!(%error, kind, "Vint pipeline analysis disabled");
                None
            })
        })
        .as_ref()?;
    if !capture.programs.contains(program) || !hex(name, 32) {
        return None;
    }
    let pair = format!("{program}-{name}");
    if !capture
        .seen
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(pair.clone())
    {
        return None;
    }
    Some(capture.folder.join(&pair))
}

pub(super) fn pixel(
    program: &str,
    name: &str,
    root: &[u8],
    stages: impl FnOnce() -> (Vec<u8>, Vec<u8>, Option<Vec<u8>>, String),
) {
    static DEST: OnceLock<Option<Capture>> = OnceLock::new();
    let Some(base) = output(&DEST, "VINT_ANALYSE_PIXEL", "pixel", program, name) else {
        return;
    };
    let (vertex, pixel, geometry, state) = stages();
    if let Err(error) = write(&base.with_extension("rootsig"), root)
        .and_then(|_| write(&base.with_extension("vs.dxil"), &vertex))
        .and_then(|_| write(&base.with_extension("ps.dxil"), &pixel))
        .and_then(|_| match geometry {
            Some(gs) => write(&base.with_extension("gs.dxil"), &gs),
            None => Ok(()),
        })
        .and_then(|_| write(&base.with_extension("state"), state.as_bytes()))
    {
        tracing::warn!(%error, program, name, "Vint incomplete graphics analysis inputs");
    } else {
        tracing::info!(program, name, "Vint graphics analysis inputs saved");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analysis_requires_explicit_programs_and_fixed_safe_names() {
        let good = "0123456789abcdef";
        assert_eq!(
            selection(&format!("{good}, 0000000000000000"))
                .unwrap()
                .len(),
            2
        );
        for bad in [
            "",
            "*",
            "../outside",
            "ABCDEF0123456789",
            "1",
            "0123456789abcdef,",
        ] {
            assert!(selection(bad).is_none());
        }
        assert!(selection(&format!("{good},{good}")).is_none());
        let list = (0..33).map(|i| format!("{i:016x}")).collect::<Vec<_>>();
        assert!(selection(&list.join(",")).is_none());
        assert!(selection(&list[..32].join(",")).is_some());
        assert!(!hex("abc/../../file", 32));
    }

    #[test]
    fn analysis_refuses_output_in_the_repository() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(vint_core::ensure_outside_repo(&dir.join("compute-test")).is_err());
    }
}
