//! Cache identity for the name-only migration. Keep the field IDs in
//! serialized keys stable. There are no alternate environment lookups.

pub(super) fn source(current: &'static str) -> &'static str {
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

pub(super) fn field(name: &str) -> String {
    name.replacen("VINT_", "JAXE_", 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_rename_source_codec_and_field_bytes() {
        let mut hash = blake3::Hasher::new();
        let codec = source(include_str!("../shader_cache.rs"));
        for text in vint_shader::sources().chain([codec.into()]) {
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
            "950552f52a3dc16a416217e41e1d01e012d253180153fea63944240b2807cf96"
        );
        assert_eq!(source("some future codec"), "some future codec");
    }
}
