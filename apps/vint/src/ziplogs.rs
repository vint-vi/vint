//! `vint zip-logs`: bundles the latest logs and settings into a single `.zip`
//! with Windows profile names removed from standard user paths.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

/// Windows profiles need not match USERNAME. Match the path component
/// independently of drive, slash direction, language and name length.
fn sanitize_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.as_bytes().windows(7).position(|w| {
        matches!(w[0], b'\\' | b'/')
            && w[1..6].eq_ignore_ascii_case(b"users")
            && matches!(w[6], b'\\' | b'/')
    }) {
        let tail = rest[at + 7..].trim_start_matches(['\\', '/']);
        out.push_str(&rest[..rest.len() - tail.len()]);
        let end = tail
            .find([
                '\\', '/', '\r', '\n', '\t', '"', ':', '<', '>', '|', '?', '*',
            ])
            .unwrap_or(tail.len());
        if end != 0 {
            out.push_str("<user>");
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// The text of a log or settings file whatever its encoding: UTF-16 by its
/// byte order mark (LE or BE), UTF-8 without its mark, and anything else as
/// UTF-8 with the bytes that are not UTF-8 replaced, so no file is left out of
/// the zip for its encoding.
fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        let words: Vec<u16> = rest.chunks_exact(2).map(|c| word([c[0], c[1]])).collect();
        String::from_utf16_lossy(&words)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Adds the file at `path`, decoded ([`decode_text`]) and redacted
/// ([`sanitize_text`]), to `entries` as `zip_name`; a file that cannot be
/// read is left out.
fn add_text_file(entries: &mut Vec<(String, Vec<u8>)>, zip_name: String, path: &Path) {
    if let Ok(bytes) = fs::read(path) {
        let clean = sanitize_text(&decode_text(&bytes));
        entries.push((zip_name, clean.into_bytes()));
    }
}

fn write_zip(dest: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    vint_core::ensure_outside_repo(dest)?;
    let mut f = File::create_new(dest).with_context(|| format!("creating {}", dest.display()))?;
    store_zip(&mut f, entries)
}

/// The local and central headers share exactly the same metadata. Fail
/// instead of wrapping a size or offset beyond the classic ZIP limits.
fn store_zip(mut f: impl Write, entries: &[(String, Vec<u8>)]) -> Result<()> {
    let count = u16::try_from(entries.len()).context("too many entries for ZIP")?;
    let mut central = Vec::new();
    let mut offset = 0u32;

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = u32::try_from(data.len()).context("file too large for ZIP")?;
        let name_len = u16::try_from(name_bytes.len()).context("file name too long for ZIP")?;
        let next = offset
            .checked_add(30 + u32::from(name_len))
            .and_then(|n| n.checked_add(size))
            .context("archive too large for ZIP")?;

        // Local file header
        let mut local = Vec::with_capacity(30);
        local.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes()); // version needed
        local.extend_from_slice(&(1u16 << 11).to_le_bytes()); // UTF-8 names
        local.extend_from_slice(&0u16.to_le_bytes()); // method = Store
        local.extend_from_slice(&0u16.to_le_bytes()); // mod time
        local.extend_from_slice(&0x21u16.to_le_bytes()); // 1980-01-01
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&name_len.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes()); // extra len
        f.write_all(&local)?;
        f.write_all(name_bytes)?;
        f.write_all(data)?;

        // Central directory header
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&local[4..]); // version needed through extra length
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        offset = next;
    }

    let cd_offset = offset;
    let cd_size = u32::try_from(central.len()).context("ZIP directory too large")?;
    f.write_all(&central)?;

    // End of central directory record
    f.write_all(&0x0605_4B50u32.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&cd_size.to_le_bytes())?;
    f.write_all(&cd_offset.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    Ok(())
}

pub fn run() -> Result<()> {
    let exe = std::env::current_exe().context("locating vint.exe")?;
    let bin_dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let root = bin_dir.parent().unwrap_or(bin_dir);

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut add_file = |zip_name: String, path: &Path| add_text_file(&mut entries, zip_name, path);

    // 1. logs\*.log beside vint
    let mut names = std::collections::HashSet::new();
    for dir in [root.join("logs"), bin_dir.join("logs")] {
        if let Ok(rd) = fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("log")) {
                    let name = ent.file_name();
                    let name = name.to_string_lossy();
                    let prefix = if names.insert(name.to_ascii_lowercase()) {
                        "logs"
                    } else {
                        "bin/logs"
                    };
                    add_file(format!("{prefix}/{name}"), &p);
                }
            }
        }
    }

    // 2. options.ini & controls.ini
    for name in ["options.ini", "controls.ini"] {
        let p = root.join(name);
        if p.is_file() {
            add_file(name.to_owned(), &p);
        }
    }

    // 3. data\*\crashes.log & settings.ini
    let data_dir = std::env::var_os("VINT_DATA_DIR")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("data"));
    if let Ok(rd) = fs::read_dir(&data_dir) {
        for ent in rd.flatten() {
            let sub = ent.path();
            if sub.is_dir() {
                let title_id = sub.file_name().unwrap_or_default().to_string_lossy();
                for fname in ["crashes.log", "settings.ini"] {
                    let p = sub.join(fname);
                    if p.is_file() {
                        add_file(format!("data/{title_id}/{fname}"), &p);
                    }
                }
            }
        }
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let out_dir = if root.join("logs").is_dir() {
        root.join("logs")
    } else {
        root.to_path_buf()
    };
    let zip_path = out_dir.join(format!("vint-logs-{stamp}.zip"));
    write_zip(&zip_path, &entries)?;

    for (name, _) in &entries {
        println!("in the zip: {name}");
    }
    if entries.is_empty() {
        println!("No log files found yet.");
    }
    let kb = fs::metadata(&zip_path)
        .map_or(0, |m| m.len())
        .div_ceil(1024);
    println!(
        "Logs zipped ({kb} KB, Windows profile paths redacted): {}",
        zip_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod encoding_tests {
    use super::{add_text_file, crc32, decode_text, sanitize_text, store_zip};

    #[test]
    fn profile_redaction_handles_mixed_case_unicode_and_escaped_paths() {
        let input = r#"D:\USERS\A\vint "C:/Users/é Name/x" C:\\users\\alias\\app"#;
        assert_eq!(
            sanitize_text(input),
            r#"D:\USERS\<user>\vint "C:/Users/<user>/x" C:\\users\\<user>\\app"#
        );
    }

    #[test]
    fn classic_zip_uses_utf8_and_rejects_unrepresentable_names() {
        let mut bytes = Vec::new();
        let name = "logs/été.log";
        let data = b"123456789";
        store_zip(&mut bytes, &[(name.to_owned(), data.to_vec())]).unwrap();
        let central = 30 + name.len() + data.len();
        assert_eq!(crc32(data), 0xcbf4_3926);
        assert_eq!(&bytes[6..8], &0x0800u16.to_le_bytes());
        assert_eq!(&bytes[4..30], &bytes[central + 6..central + 32]);
        assert_eq!(
            &bytes[bytes.len() - 6..bytes.len() - 2],
            &(central as u32).to_le_bytes()
        );
        assert!(store_zip(Vec::new(), &[("x".repeat(65536), vec![])]).is_err());
    }

    /// A play.log written as UTF-16 LE (with its byte order mark) goes into
    /// the zip, decoded, with the profile path in it redacted. It was left
    /// out before: `fs::read_to_string` refused it and nothing said so.
    #[test]
    fn a_utf16_play_log_is_included_and_redacted() {
        let text = r"INFO mods: C:\Users\Example\Vint\bin\vint.exe".to_owned()
            + "\r\nERROR device removed\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let dir = std::env::temp_dir().join(format!("vint-ziplogs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let path = dir.join("play.log");
        std::fs::write(&path, &bytes).expect("the log written");
        let mut entries = Vec::new();
        add_text_file(&mut entries, "logs/play.log".to_owned(), &path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1, "the log is in the zip");
        let got = String::from_utf8(entries[0].1.clone()).expect("UTF-8 in the zip");
        assert_eq!(
            got,
            r"INFO mods: C:\Users\<user>\Vint\bin\vint.exe".to_owned()
                + "\r\nERROR device removed\r\n"
        );
    }

    #[test]
    fn every_encoding_decodes() {
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain("é ok".encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        assert_eq!(decode_text(&be), "é ok", "UTF-16 BE");
        assert_eq!(
            decode_text(b"\xEF\xBB\xBFkey = 1"),
            "key = 1",
            "UTF-8 without its mark"
        );
        assert_eq!(decode_text("plain é".as_bytes()), "plain é");
        // A code-page byte (0xE9, é in Windows-1252) is replaced, the rest kept.
        assert_eq!(
            decode_text(b"caf\xE9 crash at +0x19f4f58"),
            "caf\u{FFFD} crash at +0x19f4f58"
        );
    }
}
