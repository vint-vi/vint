//! Cache identity for translation settings whose raw switch text alone
//! cannot identify the generated DXIL.

use std::borrow::Cow;

/// This length-prefixed part of the build key normally stays borrowed.
/// Some other settings depend on the build or host, and the forced
/// barrier mode is absent from the original list of switch names.
pub(super) fn source(current: &'static str) -> impl Into<Cow<'static, str>> {
    let mut key = Cow::Borrowed(current);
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
                        let plain = include_bytes!("../shader_cache.rs");
                        assert_eq!(key, blake3::hash(plain).to_hex().as_str());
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
    fn current_translator_and_field_bytes() {
        let mut hash = blake3::Hasher::new();
        for text in vint_shader::sources().chain([include_str!("../shader_cache.rs").into()]) {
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
            "bb6c3f58e29f908ca9186fe9bab629826d3e4691f02fa44fed7a436df6f27e83"
        );
    }
}
