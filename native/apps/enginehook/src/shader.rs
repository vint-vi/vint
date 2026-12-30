use std::borrow::Cow;
use std::path::PathBuf;

use anyhow::Result;
use enginehook_d3d12::dxbc::{Container, FourCC};
use enginehook_game::sgd5;

pub(crate) const MAX_FILE: u64 = 2 << 30;

pub(crate) enum Source<'a> {
    Raw { offset: usize, data: &'a [u8] },
    Packed(sgd5::Record<'a>),
}

impl Source<'_> {
    pub(crate) fn bytes(&self) -> Option<Cow<'_, [u8]>> {
        match self {
            Source::Raw { data, .. } => Some(Cow::Borrowed(data)),
            Source::Packed(r) => r.unpack().map(Cow::Owned),
        }
    }

    /// The container's size without unpacking it (the precompile's order hint).
    pub(crate) fn size_hint(&self) -> usize {
        match self {
            Source::Raw { data, .. } => data.len(),
            Source::Packed(r) => r.unpacked_size(),
        }
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Source::Raw { offset, .. } => format!("@{offset:#x}"),
            Source::Packed(r) => format!("@{:#x} {}", r.offset, r.name.unwrap_or("?")),
        }
    }
}

pub(crate) fn sources(data: &[u8]) -> Vec<Source<'_>> {
    let mut out: Vec<Source<'_>> = Vec::new();
    if sgd5::is_sgd5(data) {
        out.extend(sgd5::records(data).map(Source::Packed));
    }
    let raw = memchr::memmem::find_iter(data, b"DXBC")
        .filter_map(|offset| {
            let tail = &data[offset..];
            let size = u32::from_le_bytes(tail.get(0x18..0x1c)?.try_into().ok()?) as usize;
            let data = tail.get(..size)?;
            Container::parse(data)?;
            Some(Source::Raw { offset, data })
        });
    out.extend(raw);
    out
}

/// What `shader-info` prints: the shader containers in the files under `paths`.
/// `ENGINEHOOK_SHADER_ONLY` (first 16 digits of a container's BLAKE3, by comma)
/// picks some, and `ENGINEHOOK_SHADER_SAVE` names a folder to write those to;
/// `shader-decomp code` prints the instructions of a saved one.
pub fn run(paths: Vec<PathBuf>, verbose: bool) -> Result<()> {
    let paths = crate::default_paths(paths)?;
    let only: Option<Vec<String>> = std::env::var("ENGINEHOOK_SHADER_ONLY")
        .ok()
        .map(|v| v.split(',').map(|h| h.trim().to_ascii_lowercase()).filter(|h| !h.is_empty()).collect());
    let save = std::env::var_os("ENGINEHOOK_SHADER_SAVE").map(PathBuf::from);
    let (mut containers, mut files, mut with_program) = (0usize, 0usize, 0usize);
    for root in &paths {
        for entry in walkdir::WalkDir::new(root).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if entry.metadata().map(|m| m.len()).unwrap_or(0) > MAX_FILE {
                eprintln!("skipping large file {}", path.display());
                continue;
            }
            let Ok(data) = std::fs::read(path) else {
                continue;
            };
            let before = containers;
            for source in sources(&data) {
                let Some(bytes) = source.bytes() else {
                    eprintln!("corrupt record {}{}", path.display(), source.label());
                    continue;
                };
                let hash = &blake3::hash(&bytes).to_hex()[..16];
                if let Some(only) = &only {
                    if !only.iter().any(|h| h == hash) {
                        continue;
                    }
                    if let Some(dir) = &save {
                        std::fs::create_dir_all(dir)?;
                        std::fs::write(dir.join(format!("{hash}.bin")), &bytes)?;
                    }
                }
                let Some(container) = Container::parse(&bytes) else {
                    continue;
                };
                containers += 1;
                with_program += usize::from(container.part(FourCC::DXIL).is_some());
                if verbose {
                    let parts: Vec<_> = container.parts.iter().map(|p| p.fourcc.0.escape_ascii().to_string()).collect();
                    println!("{}{} #{hash}: {} B, parts {}", path.display(), source.label(), bytes.len(), parts.join(" "));
                }
            }
            files += usize::from(containers > before);
        }
    }
    println!("containers found       {containers} (in {files} files)");
    println!("  with a DXIL part     {with_program}");
    if containers == 0 {
        println!("(none found: shaders may sit in compressed or encrypted archives)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::sources;

    #[test]
    fn embedded_containers_keep_runtime_hashes() {
        let shader = b"DXBC\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\x20\0\0\0\0\0\0\0";
        let first = [b"MZ".as_slice(), shader, b"first suffix"].concat();
        let second = [b"PE header".as_slice(), shader, b"other suffix", b"DXBC"].concat();
        let runtime_hash = blake3::hash(shader);
        for (carrier, label) in [(&first, "@0x2"), (&second, "@0x9")] {
            let entries = sources(carrier);
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].label(), label);
            assert_eq!(blake3::hash(&entries[0].bytes().unwrap()), runtime_hash);
        }
    }
}
