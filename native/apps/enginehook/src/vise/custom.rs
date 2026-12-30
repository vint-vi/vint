// VINT, 2026-12-30. A custom selection is a snapshot, never a search
// through the user's installation. Keep all selected code locked until
// bootstrap has checked the plugin count and native site fingerprints.
use super::*;
use std::collections::BTreeMap;
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

const LUAU: &str = "ef5f02fe979e9c710a0e7053baea1f783dfbf9b8a508637ea6a77ac6a59354c3";
const MANIFEST: &str = "selection.sha256";

pub(super) fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn sha256(bytes: &[u8]) -> Result<String> {
    let mut hash = [0u8; 32];
    // SAFETY: the Windows SHA-256 pseudo-handle needs no secret. The input
    // slice and all 32 output bytes are live for the synchronous call.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            bytes.as_ptr(),
            u32::try_from(bytes.len())?,
            hash.as_mut_ptr(),
            32,
        )
    };
    ensure!(status >= 0, "cannot verify VISE selection");
    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
}

fn checked_bytes(path: &Path, limit: u64, digest: &str, held: &mut Vec<File>) -> Result<Vec<u8>> {
    plain(path)?;
    let mut file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let len = file.metadata()?.len();
    ensure!(len <= limit, "oversized VISE selection");
    let mut bytes = Vec::with_capacity(len as usize);
    Read::by_ref(&mut file)
        .take(len + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == len && sha256(&bytes)? == digest,
        "VISE selection changed"
    );
    held.push(file);
    Ok(bytes)
}

#[derive(Default)]
pub(super) struct Selection {
    pending: BTreeMap<String, String>,
    pub(super) plugins: u32,
    pub(super) kerosene: bool,
    pub(super) menu: bool,
    remaining: u64,
}

impl Selection {
    pub(super) fn read(root: &Path, digest: &str, held: &mut Vec<File>) -> Result<Self> {
        let bytes = checked_bytes(&root.join(MANIFEST), 4 << 20, digest, held)?;
        let mut selection = Self {
            remaining: 320 << 20,
            ..Self::default()
        };
        let mut interpreter = false;
        let mut scripts = false;
        for line in std::str::from_utf8(&bytes)?.lines() {
            let (hash, name) = line
                .split_once("  ")
                .context("invalid VISE selection line")?;
            ensure!(
                valid_hash(hash)
                    && !name.contains(['\\', ':', '\0'])
                    && name
                        .split('/')
                        .all(|s| !s.is_empty() && !s.starts_with('.') && !s.ends_with([' ', '.'])),
                "invalid VISE selection entry"
            );
            let key = name.to_ascii_lowercase();
            if key.starts_with("plugins/") && key.matches('/').count() == 1 && key.ends_with(".asi")
            {
                selection.plugins += 1;
                match key.as_str() {
                    "plugins/vise-luau.asi" => {
                        ensure!(hash == LUAU, "VISE requires the bundled Luau interpreter");
                        interpreter = true;
                    }
                    "plugins/kerosene.asi" => selection.kerosene = true,
                    "plugins/vise-menu.asi" => selection.menu = true,
                    "plugins/vise-vfs.asi"
                    | "plugins/vise-textures.asi"
                    | "plugins/vise-mnk.asi" => bail!("unsupported VISE component"),
                    _ => {}
                }
            } else {
                ensure!(
                    key.ends_with(".luau")
                        && (key.starts_with("scripts/lib/")
                            || key.starts_with("scripts/") && key.matches('/').count() == 1),
                    "unexpected VISE script path"
                );
                scripts = true;
            }
            ensure!(
                selection.pending.len() < 1027
                    && selection.pending.insert(key, hash.to_owned()).is_none(),
                "duplicate or excessive VISE entries"
            );
        }
        ensure!(
            selection.plugins > 0 && scripts == interpreter,
            "incomplete VISE selection"
        );
        Ok(selection)
    }

    pub(super) fn check(&mut self, name: &str, path: &Path, held: &mut Vec<File>) -> Result<bool> {
        if name == MANIFEST {
            return Ok(true);
        }
        let key = name.to_ascii_lowercase();
        if let Some(hash) = self.pending.remove(&key) {
            let bytes = checked_bytes(path, self.remaining.min(128 << 20), &hash, held)?;
            self.remaining -= bytes.len() as u64;
            return Ok(true);
        }
        Ok(key.starts_with("plugins/")
            && [".json", ".ini", ".log", ".txt"]
                .iter()
                .any(|suffix| key.ends_with(suffix)))
    }

    pub(super) fn complete(&self) -> Result<()> {
        ensure!(self.pending.is_empty(), "missing files in VISE selection");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_is_bound_to_filenames_contents_and_interpreter() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join(MANIFEST);
        let mut held = Vec::new();
        let hash = sha256(b"abc").unwrap();
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        for invalid in [
            "plugins/../abc.asi",
            "plugins/test.dll",
            "scripts/demo.luau",
            "scripts/.disabled/test.luau",
            "plugins/vise-luau.asi",
            "plugins/vise-vfs.asi",
        ] {
            let text = format!("{hash}  {invalid}\n");
            fs::write(&file, &text).unwrap();
            assert!(
                Selection::read(root.path(), &sha256(text.as_bytes()).unwrap(), &mut held).is_err()
            );
            held.clear();
        }
        let text = format!(
            "{hash}  plugins/hello.asi\n{LUAU}  plugins/vise-luau.asi\n{hash}  scripts/demo.luau\n"
        );
        fs::write(&file, &text).unwrap();
        assert!(Selection::read(root.path(), &hash, &mut held).is_err());
        let mut s =
            Selection::read(root.path(), &sha256(text.as_bytes()).unwrap(), &mut held).unwrap();
        assert_eq!(s.plugins, 2);
        assert!(s.complete().is_err());
        let fixture = root.path().join("fixture");
        fs::write(&fixture, b"abc").unwrap();
        assert!(
            !s.check("plugins/not-selected.asi", &fixture, &mut held)
                .unwrap()
        );
        assert!(s.check("plugins/hello.asi", &fixture, &mut held).unwrap());
        assert!(
            s.check("plugins/vise-luau.asi", &fixture, &mut held)
                .is_err()
        );
    }
}
