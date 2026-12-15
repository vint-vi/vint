//! Keep the installed translator cache warm through the switch rename.
//! Only these complete, reviewed files can use their previous key bytes.
//! An edit (even a comment) keys that file by its own bytes immediately.
//! Remove that row when modifying a file. Never re-pin a changed translator.

use std::borrow::Cow;

#[rustfmt::skip]
const RENAMED: &[(&str, &str)] = &[
    ("emit/bitcode.rs", "86437d51fd71aeda491aa1b083ce6202959336600d46ea48ac18a48e565d2724"),
    ("emit/bitcode/opt.rs", "def8efe8633de04c1b0d0d6a6580dbdb6ae954fb1ca0cb85dcc48026f2e17fe6"),
    ("emit/by_hash.rs", "e3ad33e7a2408c3e32ce34cfaf1b66081d42b43e28d4c1436c7c8c2f1642a5cc"),
    ("emit/host.rs", "4c8cac251bfb7f0fb1d7d7cf438c01fb0b85db67d6e35c737d8380bbaba86d17"),
    ("emit/lower.rs", "44f4fbbc8e749a8db626567fcc87e189b8c5b316fb87326ff82cd4194692b419"),
    ("emit/mod.rs", "e976d105c5cbd12e63642a0d1b34175083a0c5333466d0bf28488ce4926a4d4c"),
    ("emit/rayquery.rs", "fd66f3aeabab443cd9bac48188dd297f858268e32fc1a3af6ec825b5f489d218"),
    ("emit/shader.rs", "4f8c27ce1f8a0a8c5aafa5cff4469d476a19b8dc0de40580b9c057bff6b5f1f1"),
    ("emit/sites.rs", "d393170b472940a4f515905913048a8108b3e5bcec86147aa417fa76ca60469f"),
    ("emit/validator.rs", "f9c053f340dc30c60da30cc5e0b2783e0954a1fcdd8f5e9d16514dc6623b0817"),
    ("io.rs", "c09f61fd077036a27e252ae0585b0f7d663ffe333493ff7e10f045d0cc5dc1dc"),
    ("lib.rs", "1c1fe42b8574ad13678fdc414432e7617d789f10a200c79aa98c9f835a0f1e8c"),
    ("native.rs", "c10c39d21da426fd30596bac475ee0bf3f884de602b793d608c99f0a9777084b"),
    ("resource.rs", "12a2a48faf8c360095e368e25ba72a1ada2e6d415877614f96e5077d4dfa9757"),
    ("spill.rs", "5b76e7176fc348bdf5cb139c4b715bf423c4cfb5a0d9e52ce59dd47c08a355d6"),
    ("structure.rs", "1bfe555db40a2250d3d606134c2c09d30dbf0afa1169180e5d3078666ae5c9bb"),
];

pub(crate) fn keyed(path: &str, text: &'static str) -> Cow<'static, str> {
    let Some(&(_, digest)) = RENAMED.iter().find(|&&(p, _)| p == path) else {
        return Cow::Borrowed(text);
    };
    if blake3::hash(text.as_bytes()).to_hex().as_str() != digest {
        return Cow::Borrowed(text);
    }
    if path == "lib.rs" {
        // Only this source also changed how it visits the key inputs.
        return Cow::Borrowed(include_str!("../key-sources/lib.rs.txt"));
    }
    // Both substitutions preserve byte offsets and cannot overlap. Use the
    // original match positions to avoid a second whole-file allocation.
    let mut key = text.replace("VINT_", "JAXE_");
    for (at, name) in text.match_indices("vint") {
        key.replace_range(at..at + name.len(), "jaxe");
    }
    Cow::Owned(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    #[test]
    fn translator_sources_are_accounted_for() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") {
                    continue;
                }
                let file = path.strip_prefix(&root).unwrap();
                // Rule tables are keyed per program by emit::rules_for.
                if file == Path::new("key_sources.rs")
                    || file == Path::new("emit/sites/table.rs")
                    || file.starts_with("emit/by_hash")
                {
                    continue;
                }
                let text = fs::read_to_string(&path).unwrap();
                // The shipped source list omitted this pass. Catch edits in
                // tests until the next translator revision can include it.
                if file == Path::new("emit/bitcode/uniform.rs") {
                    assert_eq!(
                        blake3::hash(text.as_bytes()).to_hex().as_str(),
                        "8e6cc579a03304cb37c32f04e3cf98664ac422d9046f8c3fd11afe1ea29a806b",
                        "add uniform.rs to OWN_SOURCES and remove this check"
                    );
                    continue;
                }
                assert!(
                    crate::OWN_SOURCES
                        .iter()
                        .any(|&(name, source)| file == Path::new(name) && text == source),
                    "add {} to OWN_SOURCES",
                    file.display()
                );
            }
        }
    }

    #[test]
    fn only_the_reviewed_files_are_remapped() {
        for &(path, hash) in RENAMED {
            let &(_, text) = crate::OWN_SOURCES
                .iter()
                .find(|&&(p, _)| p == path)
                .unwrap();
            assert_eq!(
                blake3::hash(text.as_bytes()).to_hex().as_str(),
                hash,
                "retire {path}"
            );
            assert_ne!(keyed(path, text), text);
            assert_eq!(keyed(path, "// VINT_NEW"), "// VINT_NEW");
        }
    }

    #[test]
    fn pre_rename_translator_bytes() {
        let mut hash = blake3::Hasher::new();
        for text in crate::sources() {
            hash.update(&(text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        }
        assert_eq!(
            hash.finalize().to_hex().as_str(),
            "75975ddf636518b13406fe6f091b541aeb0aed3be9707fc63f130ba61853b8d1"
        );
    }
}
