//! Cache identity for the name-only migration and translation settings
//! whose raw switch text alone cannot identify the generated DXIL.

use std::borrow::Cow;

fn codec(current: &'static str) -> &'static str {
    // A codec change must always invalidate translations. Retire this
    // exception and the frozen text at the next codec revision.
    if blake3::hash(current.as_bytes()).to_hex().as_str()
        == "119963288304b3f139f6b93d198e76b5f93fed9791fe17e7a18855b410f2dd70"
    {
        include_str!("../../key-sources/shader_cache.rs.txt")
    } else {
        current
    }
}

/// This length-prefixed part of the build key normally stays borrowed.
/// Keep existing Windows entries for the original translation defaults.
/// Some other settings depend on the build or host, and the forced
/// barrier mode is absent from the original list of switch names.
pub(super) fn source(current: &'static str) -> impl Into<Cow<'static, str>> {
    let mut key = Cow::Borrowed(codec(current));
    if std::env::var("VINT_BARRIER_FENCE").is_ok_and(|v| v.trim() == "all") {
        key.to_mut().push_str("\0barrier-fence=all");
    }
    if vint_shader::emit::loop_report() {
        key.to_mut().push_str("\0loop-report=on");
    }
    if !vint_shader::emit::uniform_loads() {
        key.to_mut().push_str("\0uniform-loads=off");
    }
    key
}

pub(super) fn field(name: &str) -> String {
    name.replacen("VINT_", "JAXE_", 1)
}

// Keep the audit outside shader_cache.rs. That file's verbatim contents
// are part of every translation key, even for test-only declarations.
#[cfg(windows)]
impl crate::pipeline::BindingDigest for super::HostShader {
    fn translation_digest(&self) -> blake3::Hash {
        blake3::hash(&super::encode(self))
    }

    #[cfg(test)]
    fn binding_digest(&self) -> blake3::Hash {
        assert!(self.dxil.is_empty());
        self.translation_digest()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_translation_settings_separate_cache_entries() {
        // Translator settings are fixed on first use. Give each combination
        // a fresh process without mutating the test runner's environment.
        const CHILD: &str = "CACHE_IDENTITY_TEST_CHILD";
        const CASE: &str =
            "shader_cache::identity::tests::effective_translation_settings_separate_cache_entries";
        if std::env::var_os(CHILD).is_some() {
            let bytes: Cow<'_, str> = source(include_str!("../shader_cache.rs")).into();
            eprintln!(
                "key {} {}",
                vint_shader::emit::loop_report(),
                blake3::hash(bytes.as_bytes())
            );
            return;
        }
        let mut keys = std::collections::BTreeSet::new();
        for fences in ["", " all "] {
            for loads in ["1", "0"] {
                for report in ["0", "1"] {
                    let child = std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", CASE, "--nocapture"])
                        .env(CHILD, "1")
                        .env("VINT_BARRIER_FENCE", fences)
                        .env("VINT_UNIFORM_LOADS", loads)
                        .env("VINT_LOOP_REPORT", report)
                        .output()
                        .unwrap();
                    let stderr = String::from_utf8(child.stderr).unwrap();
                    assert!(child.status.success(), "{stderr}");
                    let (enabled, key) = stderr
                        .lines()
                        .find_map(|line| line.strip_prefix("key "))
                        .unwrap()
                        .split_once(' ')
                        .unwrap();
                    if (fences, loads, report) == ("", "1", "0") {
                        let frozen = include_bytes!("../../key-sources/shader_cache.rs.txt");
                        assert_eq!(key, blake3::hash(frozen).to_hex().as_str());
                    }
                    assert_eq!(
                        keys.insert(key.to_owned()),
                        report == "0" || enabled == "true",
                        "fences={fences:?}, loads={loads}, report={report}, enabled={enabled}"
                    );
                }
            }
        }
    }

    #[test]
    fn current_translator_with_original_codec_and_field_bytes() {
        let mut hash = blake3::Hasher::new();
        let original = codec(include_str!("../shader_cache.rs"));
        for text in vint_shader::sources().chain([original.into()]) {
            hash.update(&(text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        }
        for name in vint_shader::SWITCHES {
            assert!(name.starts_with("VINT_"));
            hash.update(field(name).as_bytes());
            hash.update(b"=\0");
        }
        assert_eq!(
            hash.finalize().to_hex().as_str(),
            "7d60a0a97bdce4e382b39e1130e4d3240ab90a8caec528e9555dd070fefb25a1"
        );
        assert_eq!(codec("some future codec"), "some future codec");
    }
}
