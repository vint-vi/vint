//! Offline site audit against the real title image: every module's site table
//! goes through the installer's own checks over a read-only mapped copy of the
//! PE image. Nothing is patched or executed. Runs only when the game exe exists.
#![cfg(windows)]

use std::path::Path;

use enginehook_adapter::audit::{audit_all, overlaps};
use enginehook_seam::sitetable::{ImageIdentity, SiteTable};

const EXE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../game/title/game_scarlett_master.exe");

fn u16_at(file: &[u8], at: usize) -> usize {
    u16::from_le_bytes(file[at..at + 2].try_into().unwrap()) as usize
}

fn u32_at(file: &[u8], at: usize) -> usize {
    u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize
}

/// The image as the loader lays it out: headers, then each section at its RVA.
fn map_image(file: &[u8]) -> Vec<u8> {
    assert_eq!(&file[..2], b"MZ");
    let nt = u32_at(file, 0x3C);
    assert_eq!(&file[nt..nt + 4], b"PE\0\0");
    let sections = u16_at(file, nt + 6);
    let optional = u16_at(file, nt + 20);
    let opt = nt + 24;
    let size_of_image = u32_at(file, opt + 56);
    let size_of_headers = u32_at(file, opt + 60);
    let mut image = vec![0u8; size_of_image];
    image[..size_of_headers].copy_from_slice(&file[..size_of_headers]);
    for index in 0..sections {
        let at = opt + optional + index * 40;
        let virtual_size = u32_at(file, at + 8);
        let rva = u32_at(file, at + 12);
        let raw_size = u32_at(file, at + 16);
        let raw = u32_at(file, at + 20);
        // The loader maps the file's bytes up to the section's size in memory;
        // a section without one takes its file size.
        let len = if virtual_size == 0 { raw_size } else { raw_size.min(virtual_size) };
        image[rva..rva + len].copy_from_slice(&file[raw..raw + len]);
    }
    image
}

#[test]
#[ignore = "needs the game exe"]
fn every_site_table_matches_the_title_image() {
    if !Path::new(EXE).exists() {
        eprintln!("site audit skipped: {EXE} not found");
        return;
    }
    let file = std::fs::read(EXE).unwrap();
    let observed = ImageIdentity {
        blake3: blake3::hash(&file).to_hex().to_string(),
        sha256: String::new(),
        size: Some(file.len() as u64),
    };
    let image = map_image(&file);
    let audits = audit_all(&image, &observed);
    let mut bad = 0;
    for audit in &audits {
        let rows_ok = audit.rows.iter().filter(|row| row.verdict.is_ok()).count();
        println!(
            "[{}] rows {}/{} ok, table: {:?}",
            audit.module,
            rows_ok,
            audit.rows.len(),
            audit.whole.map_err(|r| r.name())
        );
        for row in &audit.rows {
            let verdict = row
                .verdict
                .map_or_else(|r| format!("REFUSED {}", r.name()), |()| "ok".into());
            println!(
                "  {:<14} {:<40} rva=0x{:x} len={:<2} patches={:<5} {}",
                row.seam, row.name, row.rva, row.len, row.patches, verdict
            );
        }
        if !audit.accepted() {
            bad += 1;
        }
    }
    let overlap = overlaps(&audits);
    for (a, b) in &overlap {
        println!("OVERLAP {a} <-> {b}");
    }
    assert_eq!(bad, 0, "{bad} module table(s) refused");
    assert!(overlap.is_empty(), "patched byte ranges overlap");
}

/// The loader has every `mov reg, gs:[58h]` of the image read our TLS block
/// before the seams go in: a row on one is refused at the start, though the
/// file has its bytes. A function that begins with one is named by a call.
#[test]
fn no_site_stands_on_a_read_the_loader_rewrites() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("sites");
    let mut rows = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|ending| ending != "toml") {
            continue;
        }
        let Ok(table) = SiteTable::parse(&std::fs::read_to_string(&path).unwrap()) else { continue };
        for row in &table.sites {
            rows += 1;
            let rewritten = row.bytes.windows(9).any(|code| {
                code[0] == 0x65
                    && matches!(code[1], 0x48 | 0x4C)
                    && code[2] == 0x8B
                    && code[3] & 0xC7 == 0x04
                    && code[4..] == [0x25, 0x58, 0, 0, 0]
            });
            assert!(!rewritten, "{}: {}", path.display(), row.name);
        }
    }
    assert!(rows > 500, "{rows} rows read");
}
