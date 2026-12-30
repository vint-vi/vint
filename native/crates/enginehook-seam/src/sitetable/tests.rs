use super::*;

const FIXTURE: &str = r#"
format = 1

[image]
blake3 = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93"
sha256 = "e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993"

[[site]]
seam = "test/fake"
name = "rage_test_enginehook_fake"
rva = 0x1234
bytes = "e8 01 02 03 04"
blake3 = "8f5c1c0a9e5a9f0e6b1d9e0d1a5a8f6e1c2b3d4e5f60718293a4b5c6d7e8f901"
kind = "patch"
point = "call-stub"
injection = "call-stub"
flags = ["whole-instructions", "writes-code", "reviewed"]
hook = "test"
[site.fields]
continuation = 0x1239
"#;

fn digest_for(bytes: &[u8]) -> String {
    blake3_hex(bytes)
}

#[test]
fn a_fake_site_parses_and_verifies() {
    let bytes = decode_hex("e8 01 02 03 04").expect("hex");
    let mut text = FIXTURE.to_owned();
    text = text.replace(
        "8f5c1c0a9e5a9f0e6b1d9e0d1a5a8f6e1c2b3d4e5f60718293a4b5c6d7e8f901",
        &digest_for(&bytes),
    );
    let table = SiteTable::parse(&text).expect("the fixture parses");
    assert_eq!(table.sites.len(), 1);
    let site = table.entry("rage_test_enginehook_fake").expect("the site");
    assert_eq!(site.seam, "test/fake");
    assert_eq!(site.rva, Some(0x1234));
    assert_eq!(site.bytes, bytes);
    assert_eq!(site.point, Point::CallStub);
    assert_eq!(site.injection, InjectionForm::CallStub);
    assert_eq!(
        site.flags,
        vec![
            Flag::WholeInstructions,
            Flag::WritesCode,
            Flag::Reviewed
        ]
    );
    assert_eq!(
        site.fields.get("continuation").and_then(Field::as_int),
        Some(0x1239)
    );
    site.verify()
        .expect("the fake site installs from a fixture");
    assert!(table.verify_sites().is_empty());
}

#[test]
fn a_wrong_digest_is_named_and_not_installable() {
    let table = SiteTable::parse(FIXTURE).expect("the fixture parses");
    let site = table.entry("rage_test_enginehook_fake").expect("the site");
    assert_eq!(site.verify(), Err(EntryError::Digest));
    assert_eq!(table.verify_sites().len(), 1);
    assert_eq!(table.verify_sites()[0].0, "rage_test_enginehook_fake");
}

#[test]
fn a_missing_site_is_named() {
    let table = SiteTable::parse(FIXTURE).expect("the fixture parses");
    assert!(table.entry("rage_test_enginehook_missing").is_none());
    assert_eq!(table.by_seam("test/missing").count(), 0);
}

#[test]
fn an_image_mismatch_refuses_the_table() {
    let table = SiteTable::parse(FIXTURE).expect("the fixture parses");
    let observed = ImageIdentity {
        blake3: "00".repeat(32),
        sha256: String::new(),
        size: None,
    };
    assert!(matches!(
        table.verify_image(&observed),
        Err(ImageMismatch::Blake3 { .. })
    ));
}

#[test]
fn the_current_build_image_is_admitted() {
    let table = SiteTable::parse(FIXTURE).expect("the fixture parses");
    let observed = ImageIdentity {
        blake3: table.image.blake3.to_uppercase(),
        sha256: table.image.sha256.to_uppercase(),
        size: None,
    };
    table.verify_image(&observed).expect("the measured build");
}

#[test]
fn an_image_without_a_fingerprint_is_refused() {
    let table = SiteTable::parse(FIXTURE).expect("the fixture parses");
    assert!(matches!(
        table.verify_image(&ImageIdentity::unknown()),
        Err(ImageMismatch::NoObservedFingerprint)
    ));
}

#[test]
fn a_table_round_trips_through_its_file_format() {
    let table = SiteTable::parse(FIXTURE).expect("the fixture parses");
    let written = table.to_toml();
    let again = SiteTable::parse(&written).expect("the written table parses");
    assert_eq!(again, table);
}

#[test]
fn a_bad_format_is_refused() {
    let text = FIXTURE.replace("format = 1", "format = 99");
    assert!(matches!(
        SiteTable::parse(&text),
        Err(ConfigError::Format { found: 99 })
    ));
}

#[test]
fn a_pipeline_role_parses_round_trips_and_a_config_change_is_digest_refused() {
    let text = format!(
        "format = 1\n[image]\nblake3 = \"{}\"\n\n\
         [[pipeline_role]]\nrole = \"ui-composite\"\n\
         hashes = [\"aaaaaaaaaaaaaaaa\", \"bbbbbbbbbbbbbbbb\"]\n",
        "0".repeat(64),
    );
    let table = SiteTable::parse(&text).expect("the role fixture parses");
    assert_eq!(table.pipeline_roles.len(), 1);
    assert_eq!(table.pipeline_roles[0].role, "ui-composite");
    assert_eq!(
        table.pipeline_roles[0].hashes,
        ["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb"]
    );
    let again = SiteTable::parse(&table.to_toml()).expect("the written role table parses");
    assert_eq!(again, table, "the role section round-trips");
    let changed = text.replace("bbbbbbbbbbbbbbbb", "cccccccccccccccc");
    let changed = SiteTable::parse(&changed).expect("the changed role fixture parses");
    assert_eq!(changed.pipeline_roles[0].hashes[1], "cccccccccccccccc");
    let observed = ImageIdentity {
        blake3: "11".repeat(32),
        sha256: String::new(),
        size: None,
    };
    assert!(
        changed.verify_image(&observed).is_err(),
        "a changed per-build role config is refused when the image digest differs"
    );
}

#[test]
fn a_notify_site_parses_and_round_trips() {
    let bytes = decode_hex("90 90 90 90 90").expect("hex");
    let text = format!(
        "format = 1\n[image]\nblake3 = \"{}\"\n\n[[notify]]\n\
         name = \"rage_test_notify\"\nrva = 0x2000\nbytes = \"{}\"\n\
         blake3 = \"{}\"\n\n[notify.fields]\nentry = 0x3000\n",
        "0".repeat(64),
        encode_hex(&bytes),
        blake3_hex(&bytes),
    );
    let table = SiteTable::parse(&text).expect("the notify fixture parses");
    let notify = table.notify("rage_test_notify").expect("the notify row");
    assert_eq!(notify.field("entry"), Some(0x3000));
    notify.verify().expect("the notify site verifies");
    let again = SiteTable::parse(&table.to_toml()).expect("the written table parses");
    assert_eq!(again, table);
}

/// A site parsed from a fixture really installs: the loader's row is a
/// `SiteSpec` the production installer accepts, not just a document.
#[cfg(all(test, windows))]
#[test]
fn a_fake_site_installs_from_a_fixture() {
    use crate::site::{Expected, Injection, SiteFlags, SiteKind, SiteSpec};
    use crate::test_support::{Page, SIZE};

    const RVA: usize = 0x40;
    let window = [0x48u8, 0x89, 0xC8, 0x90, 0x90];
    let page = Page::new().expect("a synthetic executable page");
    page.write(RVA, &window);
    let digest = blake3_hex(&window);
    let text = format!(
        "format = 1\n[image]\nblake3 = \"{}\"\n\n[[site]]\nseam = \"test/fake\"\n\
         name = \"rage_test_enginehook_fake\"\nrva = {RVA:#x}\nbytes = \"{}\"\n\
         blake3 = \"{digest}\"\nkind = \"patch\"\npoint = \"patch\"\n\
         injection = \"bytes\"\nflags = [\"whole-instructions\", \"writes-code\"]\n\
         ",
        "0".repeat(64),
        encode_hex(&window),
    );
    let table = SiteTable::parse(&text).expect("the fixture parses");
    let entry = table.entry("rage_test_enginehook_fake").expect("the site");
    entry.verify().expect("the fake site verifies");
    let name: &'static str = Box::leak(entry.name.clone().into_boxed_str());
    let bytes: &'static [u8] = Box::leak(entry.bytes.clone().into_boxed_slice());
    let digest: &'static str = Box::leak(entry.blake3.clone().into_boxed_str());
    let write: &'static [u8] = Box::leak(vec![0x90u8; window.len()].into_boxed_slice());
    let spec = SiteSpec {
        name,
        rva: Some(RVA),
        expected: Expected {
            bytes,
            blake3: digest,
        },
        kind: SiteKind::Patch,
        flags: SiteFlags::WHOLE_INSTRUCTIONS.union(SiteFlags::WRITES_CODE),
        injection: Injection::Bytes,
        write,
        stub: &[],
        hook: 0,
    };
    // SAFETY: the page is ours, writable and executable, and no other
    // thread runs it.
    let mut installed = unsafe { crate::site::install_site(page.base(), SIZE, spec) }
        .expect("the fake site installs");
    assert_eq!(page.read(RVA, window.len()), vec![0x90; window.len()]);
    // SAFETY: as above; the site is restored before the page is dropped.
    unsafe { installed.restore() }.expect("the fake site restores");
    assert_eq!(page.read(RVA, window.len()), window);
}
