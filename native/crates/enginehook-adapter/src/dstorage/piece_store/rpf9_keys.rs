//! The RPF9 cipher's key material, read from the title image file through
//! the fact table `sites/rpf9-keys.toml`:
//! every window is checked against its BLAKE3 and the table against the
//! image's, so no title byte is a literal here.

use enginehook_contract::refusal::Refusal;
use enginehook_formats::rpf9::cipher::KeyMaterial;
use serde::Deserialize;

const FACTS: &str = include_str!("../../../sites/rpf9-keys.toml");

/// The fact table does not parse or lacks a window.
pub const TABLE: Refusal = Refusal::new("rpf9-keys-table");
/// The image is not the one the table names.
pub const IMAGE: Refusal = Refusal::new("rpf9-keys-image");
/// A window is outside the image's sections or its digest differs.
pub const BYTES: Refusal = Refusal::new("rpf9-keys-bytes");
/// A key-store entry points outside the key blobs window.
pub const STORE_ENTRY: Refusal = Refusal::new("rpf9-keys-store-entry");

#[derive(Deserialize)]
struct Table {
    image: Image,
    scalars: Scalars,
    window: Vec<Window>,
}

#[derive(Deserialize)]
struct Image {
    blake3: String,
}

#[derive(Deserialize)]
struct Scalars {
    blob_magic: u32,
    stage1_selector: u8,
    stage1_key_id: u32,
    stage1_algorithm_index: u16,
}

#[derive(Deserialize)]
struct Window {
    name: String,
    rva: u64,
    len: usize,
    blake3: String,
}

/// The image's preferred base and the file bytes of `rva .. rva + len` (PE
/// section table; pure).
fn section_bytes(file: &[u8], rva: u64, len: usize) -> Option<&[u8]> {
    let u16_at = |at: usize| file.get(at..at + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    let u32_at = |at: usize| file.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let nt = u32_at(0x3C)?;
    let sections = u16_at(nt + 6)?;
    let table = nt + 24 + u16_at(nt + 20)?;
    let rva = usize::try_from(rva).ok()?;
    (0..sections).find_map(|i| {
        let at = table + 40 * i;
        let (size, va, raw_size, raw) = (u32_at(at + 8)?, u32_at(at + 12)?, u32_at(at + 16)?, u32_at(at + 20)?);
        (rva >= va && rva + len <= va + size.min(raw_size)).then(|| file.get(raw + rva - va..raw + rva - va + len)).flatten()
    })
}

/// The PE32+ preferred image base.
fn image_base(file: &[u8]) -> Option<u64> {
    let nt = file.get(0x3C..0x40).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)?;
    file.get(nt + 48..nt + 56).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()))
}

/// The key material of the image `file` whose BLAKE3 is `image_blake3`.
pub fn material(file: &[u8], image_blake3: &str) -> Result<KeyMaterial, Refusal> {
    material_from(FACTS, file, image_blake3)
}

pub(crate) fn material_from(facts: &str, file: &[u8], image_blake3: &str) -> Result<KeyMaterial, Refusal> {
    let table: Table = toml::from_str(facts).map_err(|_| TABLE)?;
    if !table.image.blake3.eq_ignore_ascii_case(image_blake3) {
        return Err(IMAGE);
    }
    let window = |name: &str| -> Result<(u64, &[u8]), Refusal> {
        let w = table.window.iter().find(|w| w.name == name).ok_or(TABLE)?;
        let bytes = section_bytes(file, w.rva, w.len).ok_or(BYTES)?;
        if !blake3::hash(bytes).to_hex().as_str().eq_ignore_ascii_case(&w.blake3) {
            return Err(BYTES);
        }
        Ok((w.rva, bytes))
    };
    let (_, iv) = window("stage1_iv")?;
    let (_, input) = window("input_tables")?;
    let (_, rounds) = window("round_tables")?;
    let (_, algorithms) = window("algorithms")?;
    let (_, store) = window("key_store")?;
    let (blobs_rva, blobs) = window("key_blobs")?;
    let base = image_base(file).ok_or(BYTES)?;
    let dwords = |b: &[u8]| b.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect::<Vec<u32>>();
    let mut keys = Vec::with_capacity(store.len() / 24);
    for e in store.chunks_exact(24) {
        let q = |i: usize| u64::from_le_bytes(e[8 * i..8 * i + 8].try_into().unwrap_or_default());
        let (lookup, va, len) = (q(0), q(1), q(2) as usize);
        let rel = va.checked_sub(base + blobs_rva).ok_or(STORE_ENTRY)? as usize;
        let blob = blobs.get(rel..rel + len).ok_or(STORE_ENTRY)?;
        keys.push((lookup, blob.to_vec()));
    }
    let material = KeyMaterial {
        input: input.to_vec(),
        rounds: dwords(rounds),
        algorithms: dwords(algorithms),
        keys,
        blob_magic: table.scalars.blob_magic,
        stage1_selector: table.scalars.stage1_selector,
        stage1_key_id: table.scalars.stage1_key_id,
        stage1_algorithm_index: table.scalars.stage1_algorithm_index,
        stage1_iv: iv.try_into().map_err(|_| BYTES)?,
    };
    material.check().map_err(|_| TABLE)?;
    Ok(material)
}
