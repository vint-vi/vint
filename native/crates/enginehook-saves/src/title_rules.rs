//! The title's own rules for a save, as its reader applies them: what a container must hold before the title
//! lists or loads it.
//!
//! Used before a save of another program is written into our store: a save the
//! title would refuse is refused here, by name, and nothing is written. Bytes
//! are only read: a save is never changed to make it pass.

/// The two blobs of a save container, in the order every store sorts them.
pub const DATA_BLOB: &str = "Save Game Data";
pub const HEADER_BLOB: &str = "Save Game Header";

/// The header blob's length and its first field.
pub const HEADER_LEN: usize = 0x128;
const HEADER_KIND: u32 = 6;
/// The data blob's own header, and its first four bytes.
pub const FILE_HEADER: usize = 0x170;
const MAGIC: &[u8; 4] = b"ASAV";
/// The seed of the data header's own hash (at 0x160).
const OWN_SEED: u32 = 0x4bf6_72ed;
/// The version the title asks of each save type, types 1 to 9 (its table).
const TYPE_VERSIONS: [u32; 9] = [3, 1, 1, 1, 1, 1, 1, 2, 1];

/// The save types this program names.
pub const TYPE_STORY: u32 = 1;
pub const TYPE_SETTINGS: u32 = 2;
pub const TYPE_PHOTO: u32 = 5;

/// Why the title would not take a save. The name is for logs and tests, the
/// words are for the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    HeaderLength,
    HeaderKind,
    HeaderHash,
    DataLength,
    DataHash,
    DataShort,
    Magic,
    Type,
    TypeVersion,
    OwnHash,
    Name,
}

impl Refused {
    pub fn name(self) -> &'static str {
        match self {
            Refused::HeaderLength => "save-header-length",
            Refused::HeaderKind => "save-header-kind",
            Refused::HeaderHash => "save-header-hash",
            Refused::DataLength => "save-data-length",
            Refused::DataHash => "save-data-hash",
            Refused::DataShort => "save-data-short",
            Refused::Magic => "save-data-magic",
            Refused::Type => "save-type",
            Refused::TypeVersion => "save-type-version",
            Refused::OwnHash => "save-own-hash",
            Refused::Name => "save-name",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Refused::HeaderLength | Refused::HeaderKind => "This is not a save of this game: its description has another form.",
            Refused::HeaderHash => "The description of this save is damaged (its check value is wrong).",
            Refused::DataLength => "This save is not whole: its length is not the one its description gives. It may have been copied while the game was writing it.",
            Refused::DataHash => "This save is damaged: its content is not the one its description was made for.",
            Refused::DataShort | Refused::Magic => "This is not a save of this game.",
            Refused::Type => "This save is of a kind this version of the game does not know.",
            Refused::TypeVersion => "This save was made by another version of the game and this one cannot read it.",
            Refused::OwnHash => "This save is damaged (the check value inside it is wrong).",
            Refused::Name => "This save names another slot than the folder it is in.",
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What a save says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    /// 1 story, 2 settings, 3 player, 5 photo.
    pub kind: u32,
    /// The name the game shows (the mission of a story save).
    pub title: String,
    /// The container's name as the data repeats it (`SARC0003`).
    pub slot: String,
    /// When it was saved, Unix seconds.
    pub saved_at: u64,
    pub bytes: u64,
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

/// The title's hash: Jenkins one-at-a-time over the bytes taken as signed,
/// from `seed`, with its three last steps.
pub fn hash(bytes: &[u8], seed: u32) -> u32 {
    let mut h = seed;
    for &b in bytes {
        h = h.wrapping_add(b as i8 as i32 as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// The header blob's own hash (its bytes 12..16): its fields in the title's
/// order, each from the hash of the one before.
pub fn header_hash(header: &[u8]) -> u32 {
    [(0x10, 8), (0x24, 0x100), (0x18, 4), (0x1c, 4), (0x20, 4), (8, 4)]
        .iter()
        .fold(0, |seed, &(at, len)| hash(&header[at..at + len], seed))
}

/// The data header's own hash (stored at 0x160, taken with that field zero).
pub fn own_hash(data: &[u8]) -> u32 {
    let mut head = data[..FILE_HEADER].to_vec();
    head[0x160..0x164].fill(0);
    hash(&head, OWN_SEED)
}

fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
    String::from_utf16_lossy(&units)
}

/// The title's checks on a container named `container`, in the title's order.
pub fn inspect(container: &str, header: &[u8], data: &[u8]) -> Result<Told, Refused> {
    if header.len() != HEADER_LEN {
        return Err(Refused::HeaderLength);
    }
    if header_hash(header) != word(header, 12) {
        return Err(Refused::HeaderHash);
    }
    if word(header, 0) != HEADER_KIND {
        return Err(Refused::HeaderKind);
    }
    if word(header, 4) as usize != data.len() {
        return Err(Refused::DataLength);
    }
    if hash(data, 0) != word(header, 8) {
        return Err(Refused::DataHash);
    }
    if data.len() <= FILE_HEADER {
        return Err(Refused::DataShort);
    }
    if &data[..4] != MAGIC {
        return Err(Refused::Magic);
    }
    let kind = word(data, 8);
    let Some(&version) = TYPE_VERSIONS.get(kind.wrapping_sub(1) as usize) else {
        return Err(Refused::Type);
    };
    if word(data, 12) != version {
        return Err(Refused::TypeVersion);
    }
    if own_hash(data) != word(data, 0x160) {
        return Err(Refused::OwnHash);
    }
    let name = &data[0x128..0x154];
    let slot = String::from_utf8_lossy(&name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())]).into_owned();
    if slot != container {
        return Err(Refused::Name);
    }
    Ok(Told {
        kind,
        title: utf16(&data[0x28..0x128]),
        slot,
        saved_at: u64::from_le_bytes(data[0x20..0x28].try_into().expect("eight bytes")),
        bytes: data.len() as u64,
    })
}

/// A save as the title writes one, for tests: `body` after the data header.
#[cfg(test)]
pub(crate) fn made_up(container: &str, kind: u32, title: &str, saved_at: u64, body: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut data = vec![0u8; FILE_HEADER];
    data[..4].copy_from_slice(MAGIC);
    data[4..8].copy_from_slice(&2u32.to_le_bytes());
    data[8..12].copy_from_slice(&kind.to_le_bytes());
    let version = TYPE_VERSIONS.get(kind.wrapping_sub(1) as usize).copied().unwrap_or(0);
    data[12..16].copy_from_slice(&version.to_le_bytes());
    data[0x14..0x18].copy_from_slice(&(FILE_HEADER as u32).to_le_bytes());
    data[0x20..0x28].copy_from_slice(&saved_at.to_le_bytes());
    for (i, unit) in title.encode_utf16().take(127).enumerate() {
        data[0x28 + 2 * i..0x2a + 2 * i].copy_from_slice(&unit.to_le_bytes());
    }
    data[0x128..0x128 + container.len()].copy_from_slice(container.as_bytes());
    data.extend_from_slice(body);
    let len = data.len() as u32;
    data[0x1c..0x20].copy_from_slice(&len.to_le_bytes());
    data[0x168..0x16c].copy_from_slice(&len.to_le_bytes());
    let own = own_hash(&data);
    data[0x160..0x164].copy_from_slice(&own.to_le_bytes());
    let mut header = vec![0u8; HEADER_LEN];
    header[..4].copy_from_slice(&HEADER_KIND.to_le_bytes());
    header[4..8].copy_from_slice(&len.to_le_bytes());
    header[8..12].copy_from_slice(&hash(&data, 0).to_le_bytes());
    header[0x10..0x18].copy_from_slice(&saved_at.to_le_bytes());
    header[0x20..0x24].copy_from_slice(&len.to_le_bytes());
    header[0x24..0x124].copy_from_slice(&data[0x28..0x128]);
    let own = header_hash(&header);
    header[12..16].copy_from_slice(&own.to_le_bytes());
    (header, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The known values of the one-at-a-time hash pin the function: no byte of
    /// a save is needed here.
    #[test]
    fn the_hash_is_the_titles() {
        assert_eq!(hash(b"", 0), 0);
        assert_eq!(hash(b"a", 0), 0xca2e_9442);
        assert_eq!(hash(b"The quick brown fox jumps over the lazy dog", 0), 0x519e_91f5);
        // Bytes above 0x7f count as negative.
        assert_eq!(hash(&[0xff], 0), {
            let mut h = 0u32.wrapping_add(0xffff_ffff);
            h = h.wrapping_add(h << 10);
            h ^= h >> 6;
            h = h.wrapping_add(h << 3);
            h ^= h >> 11;
            h.wrapping_add(h << 15)
        });
    }

    #[test]
    fn a_made_up_save_passes_and_each_fault_has_its_name() {
        let (header, data) = made_up("SARC0003", TYPE_STORY, "First Steps", 1_798_798_830, &[7; 64]);
        let told = inspect("SARC0003", &header, &data).unwrap();
        assert_eq!((told.kind, told.title.as_str(), told.slot.as_str(), told.saved_at), (1, "First Steps", "SARC0003", 1_798_798_830));

        let fault = |change: &dyn Fn(&mut Vec<u8>, &mut Vec<u8>)| {
            let (mut h, mut d) = (header.clone(), data.clone());
            change(&mut h, &mut d);
            inspect("SARC0003", &h, &d).unwrap_err()
        };
        assert_eq!(fault(&|h, _| h.push(0)), Refused::HeaderLength);
        assert_eq!(fault(&|h, _| h[0x30] ^= 1), Refused::HeaderHash);
        assert_eq!(fault(&|_, d| d.push(0)), Refused::DataLength);
        assert_eq!(fault(&|_, d| d[0x180] ^= 1), Refused::DataHash);
        assert_eq!(inspect("SARC0004", &header, &data).unwrap_err(), Refused::Name);
        // A fault inside the data with the header made again for it.
        let again = |change: &dyn Fn(&mut Vec<u8>)| {
            let (mut h, mut d) = (header.clone(), data.clone());
            change(&mut d);
            h[8..12].copy_from_slice(&hash(&d, 0).to_le_bytes());
            let own = header_hash(&h);
            h[12..16].copy_from_slice(&own.to_le_bytes());
            inspect("SARC0003", &h, &d).unwrap_err()
        };
        assert_eq!(again(&|d| d[0] = b'J'), Refused::Magic);
        assert_eq!(again(&|d| d[8] = 10), Refused::Type);
        assert_eq!(again(&|d| d[8] = 0), Refused::Type);
        assert_eq!(again(&|d| d[12] = 2), Refused::TypeVersion);
        assert_eq!(again(&|d| d[0x30] ^= 1), Refused::OwnHash);
    }

    #[test]
    fn every_refusal_has_a_name_and_words() {
        use Refused::*;
        let all = [HeaderLength, HeaderKind, HeaderHash, DataLength, DataHash, DataShort, Magic, Type, TypeVersion, OwnHash, Name];
        let names: std::collections::HashSet<_> = all.iter().map(|r| r.name()).collect();
        assert_eq!(names.len(), all.len());
        assert!(all.iter().all(|r| !r.words().is_empty() && r.to_string() == r.name()));
    }
}
