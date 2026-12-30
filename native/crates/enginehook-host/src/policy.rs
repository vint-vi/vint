//! Modified by VINT on 2026-12-30 to protect both checkouts when EngineHook
//! is nested under VINT, including output paths that cross directory links.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

pub const ROOT_MARKER: &str = ".enginehook-root";
const REPO_MARKERS: [&str; 2] = [ROOT_MARKER, ".vint-root"];

#[cfg(test)]
fn compiled_workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error(
        "refusing to use {path} for game-derived data: it is inside a source tree \
         ({root}). Keep game files, caches and outputs outside the repository \
         (see docs/asset-policy.md)"
    )]
    InsideRepo { path: PathBuf, root: PathBuf },
    #[error("cannot resolve {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Like VINT's output policy, check both names of the deepest existing
/// ancestor. A link can lead out of a checkout as well as into one.
pub fn ensure_outside_repo(path: &Path) -> Result<(), PolicyError> {
    let io = |source| PolicyError::Io { path: path.to_path_buf(), source };
    let absolute = std::path::absolute(path).map_err(io)?;
    let mut existing = absolute.as_path();
    // Only missing children may be skipped. A dangling link is itself an
    // existing entry whose destination must resolve before any write.
    while let Err(error) = existing.symlink_metadata() {
        if error.kind() != ErrorKind::NotFound || existing.file_name().is_none() {
            return Err(io(error));
        }
        existing = existing.parent().ok_or_else(|| io(error))?;
    }
    let entered = normalize(existing);
    let resolved = existing.canonicalize().map_err(io)?;
    let check = |dir: &Path| {
        for root in dir.ancestors() {
            for marker in REPO_MARKERS {
                match root.join(marker).metadata() {
                    Ok(meta) if meta.is_file() => {
                        return Err(PolicyError::InsideRepo { path: path.to_path_buf(), root: root.to_path_buf() });
                    }
                    Err(error) if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                        return Err(io(error));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    };
    check(&entered)?;
    if resolved != entered {
        check(&resolved)?;
    }
    Ok(())
}

pub fn is_within(path: &Path, root: &Path) -> Result<bool, PolicyError> {
    Ok(starts_with(&resolve(path)?, &resolve(root)?))
}

/// Whether `path` is a game folder or inside one: `game`, or any folder that
/// holds the game's executable, also when nobody has named it yet. A `game`
/// that cannot be resolved (its drive is not there) holds nothing. Only reads.
pub fn in_game_folder(path: &Path, game: &Path) -> Result<bool, PolicyError> {
    let path = resolve(path)?;
    Ok(resolve(game).is_ok_and(|game| starts_with(&path, &game))
        || path.ancestors().any(|folder| folder.join(crate::layout::GAME_EXE).is_file()))
}

/// Of two resolved paths. What exists has its one true spelling by then; a
/// folder that is not there yet is still as somebody wrote it, and Windows
/// does not tell its letters' case apart.
fn starts_with(path: &Path, root: &Path) -> bool {
    let same = |a: &OsStr, b: &OsStr| a == b || cfg!(windows) && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
    let mut parts = path.components();
    root.components().all(|r| parts.next().is_some_and(|p| same(p.as_os_str(), r.as_os_str())))
}

/// Whether `path` is inside a folder a build made (cargo's marks): `cargo
/// clean`, or anyone who frees disk space, deletes it whole.
pub fn in_build_output(path: &Path) -> Result<bool, PolicyError> {
    Ok(resolve(path)?.ancestors().any(made_by_cargo))
}

/// The folder that `enginehook.toml`, `data` and `game` are in: the program's
/// own. For a program in cargo's `target`: `EngineHook-play` beside the source
/// code, so that neither `cargo clean` nor git can delete saves.
pub fn play_folder(program: &Path) -> PathBuf {
    let program = std::path::absolute(program).unwrap_or_else(|_| program.to_path_buf());
    let mut folder = program.clone();
    for above in program.ancestors() {
        if made_by_cargo(above) || REPO_MARKERS.iter().any(|marker| above.join(marker).is_file()) {
            folder = above.with_file_name(crate::layout::PLAY);
        }
    }
    folder
}

fn made_by_cargo(dir: &Path) -> bool {
    [".rustc_info.json", ".cargo-lock"].iter().any(|file| dir.join(file).is_file())
        || std::fs::read_to_string(dir.join("CACHEDIR.TAG")).is_ok_and(|text| text.contains("cargo"))
}

fn resolve(path: &Path) -> Result<PathBuf, PolicyError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|source| PolicyError::Io {
                path: path.to_path_buf(),
                source,
            })?
            .join(path)
    };

    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    loop {
        match std::fs::canonicalize(existing) {
            Ok(canon) => {
                let mut out = canon;
                for component in rest.iter().rev() {
                    out.push(component);
                }
                return Ok(normalize(&out));
            }
            Err(source) => match (existing.parent(), existing.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_os_string());
                    existing = parent;
                }
                (Some(parent), None) if existing.ends_with("..") => {
                    rest.push("..".into());
                    existing = parent;
                }
                _ => {
                    return Err(PolicyError::Io {
                        path: path.to_path_buf(),
                        source,
                    });
                }
            },
        }
    }
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_inside_this_repo() {
        let inside = compiled_workspace_root().join("cache").join("textures");
        assert!(matches!(
            ensure_outside_repo(&inside),
            Err(PolicyError::InsideRepo { .. })
        ));
        let sneaky = std::env::temp_dir().join("..").join("x");
        let _ = ensure_outside_repo(&sneaky);
    }

    #[test]
    fn rejects_dotdot_escapes_back_into_repo() {
        let root = compiled_workspace_root();
        let path = root
            .join("crates")
            .join("..")
            .join("not-yet-created")
            .join("out");
        assert!(ensure_outside_repo(&path).is_err());
    }

    #[test]
    fn rejects_other_clones_via_marker() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(ROOT_MARKER), "").unwrap();
        assert!(ensure_outside_repo(&tmp.path().join("cache")).is_err());
    }

    #[test]
    fn a_build_plays_beside_the_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let release = tmp.path().join("source/target/release");
        std::fs::create_dir_all(&release).unwrap();
        assert_eq!(play_folder(&release), release, "an ordinary folder");
        std::fs::write(tmp.path().join("source/target/.rustc_info.json"), "").unwrap();
        assert_eq!(play_folder(&release), tmp.path().join("source/EngineHook-play"), "a target folder elsewhere");
        std::fs::write(tmp.path().join("source").join(ROOT_MARKER), "").unwrap();
        assert_eq!(play_folder(&release), tmp.path().join("EngineHook-play"));
    }

    #[test]
    fn a_nested_build_plays_outside_both_checkouts() {
        let tmp = tempfile::tempdir().unwrap();
        let vint = tmp.path().join("vint");
        let native = vint.join("native");
        let release = native.join("target/release");
        std::fs::create_dir_all(&release).unwrap();
        std::fs::write(native.join("target/.rustc_info.json"), "").unwrap();
        std::fs::write(native.join(ROOT_MARKER), "").unwrap();
        std::fs::write(vint.join(".vint-root"), "").unwrap();

        let play = play_folder(&release);
        assert_eq!(play, tmp.path().join("EngineHook-play"));
        ensure_outside_repo(&play.join("data")).unwrap();
        for dir in [&vint, &native] {
            let output = dir.join("EngineHook-play/data");
            assert!(matches!(ensure_outside_repo(&output), Err(PolicyError::InsideRepo { .. })));
            assert!(!output.exists());
        }
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn output_links_check_both_trees_and_refuse_dangling_destinations() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        let target = real.join("target");
        let alias = tmp.path().join("alias");
        let link = alias.join("link");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir(&alias).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        {
            // A junction needs no elevated privileges or Developer Mode.
            let made = std::process::Command::new("cmd")
                .current_dir(tmp.path())
                .args(["/d", "/c", "mklink", "/J", r"alias\link", r"real\target"])
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        assert_eq!(link.canonicalize().unwrap(), target.canonicalize().unwrap());
        let output = link.join("new/cache");
        ensure_outside_repo(&output).unwrap();
        for root in [&alias, &real] {
            let marker = root.join(".vint-root");
            std::fs::write(&marker, "").unwrap();
            assert!(matches!(ensure_outside_repo(&output), Err(PolicyError::InsideRepo { .. })));
            std::fs::remove_file(marker).unwrap();
        }
        std::fs::remove_dir(&target).unwrap();
        assert!(matches!(ensure_outside_repo(&output), Err(PolicyError::Io { .. })));
    }

    #[test]
    fn invalid_paths_are_not_treated_as_missing_folders() {
        let invalid = std::env::temp_dir().join("invalid\0path/data");
        assert!(matches!(ensure_outside_repo(&invalid), Err(PolicyError::Io { .. })));
    }

    #[test]
    fn accepts_unrelated_directories() {
        let tmp = tempfile::tempdir().unwrap();
        ensure_outside_repo(&tmp.path().join("does").join("not").join("exist")).unwrap();
    }

    #[test]
    fn resolves_dot_dot_in_a_path_that_does_not_exist_yet() {
        let base = std::env::temp_dir().join("enginehook-policy-no-such");
        let path = base.join("a").join("..").join("b");
        let resolved = resolve(&path).expect("a `..` in the missing tail must resolve lexically");
        assert_eq!(resolved, resolve(&base.join("b")).unwrap());
    }
}
