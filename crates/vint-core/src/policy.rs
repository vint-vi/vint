//! Keep game-derived data outside every VINT source tree.
//!
//! Everything VINT produces from the user's files (converted assets,
//! prepared images, shader caches, crash dumps) is as much "from the game"
//! as the files themselves. Every tool that writes such output must call
//! [`ensure_outside_repo`] on the destination first.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// Marker file at the root of the source tree.
pub const ROOT_MARKER: &str = ".vint-root";

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error(
        "refusing to use {path} for game-derived data: it is inside the VINT source tree \
         ({root}). Keep game files, caches and outputs outside the repository"
    )]
    InsideRepo { path: PathBuf, root: PathBuf },
    #[error("cannot resolve {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// Checks for [`ROOT_MARKER`] above both the requested and resolved destinations.
///
/// A link can point into a checkout or lead out of one. As in the launcher,
/// reject either case, even when the final directories do not exist yet.
pub fn ensure_outside_repo(path: &Path) -> Result<(), PolicyError> {
    let io = |source| PolicyError::Io {
        path: path.to_path_buf(),
        source,
    };
    let absolute = std::path::absolute(path).map_err(io)?;
    let mut existing = absolute.as_path();
    // Missing children cannot contain a marker. A dangling link, however,
    // could create a file in a different tree when opened for writing.
    while let Err(err) = existing.symlink_metadata() {
        if err.kind() != ErrorKind::NotFound || existing.file_name().is_none() {
            return Err(io(err));
        }
        existing = existing.parent().ok_or_else(|| io(err))?;
    }
    let resolved = existing.canonicalize().map_err(io)?;
    let entered = normalize(existing);
    let check = |dir: &Path| {
        for root in dir.ancestors() {
            match root.join(ROOT_MARKER).metadata() {
                Ok(meta) if meta.is_file() => {
                    return Err(PolicyError::InsideRepo {
                        path: path.to_path_buf(),
                        root: root.to_path_buf(),
                    });
                }
                Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                    return Err(io(e));
                }
                _ => {}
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

/// Preserve the entered link names but skip directories cancelled by `..`.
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
