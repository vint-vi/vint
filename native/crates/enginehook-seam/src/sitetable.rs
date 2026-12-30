//! The data-driven enginehook site table: one per-build TOML document that
//! carries every measured site's address, window, digest and injection form.
//!
//! The table used to be a Rust `const` in the app. This module owns the file
//! format instead: each adapter seam embeds its own build-measured rows and
//! parses them once. There is no runtime override: the patch data is the data
//! the binary was built with, never a file or environment variable chosen at
//! launch.
//!
//! The rule is the same as the one the `const` table followed: **an entry is
//! measured or it is absent**. Nothing here patches on faith.
//!
//! - [`SiteTable::parse`] reads the format and refuses a structurally invalid
//!   document.
//! - [`SiteEntry::verify`] checks one entry as a site: a non-empty window of
//!   5 to 64 whole-instruction bytes and a BLAKE3 digest that matches those
//!   bytes.
//! - [`SiteTable::verify_image`] checks the document against the title image:
//!   the BLAKE3 fingerprint is the build key and the SHA-256 is kept for the
//!   release manifest; a size is compared when both sides know it.
//!
//! A table whose image does not match keeps every site original; the caller
//! names each one (`site=<name> reason=image-mismatch`). A site whose digest
//! does not match, or that the document does not carry, also stays original
//! and is named. The module never writes memory: it is policy and
//! bookkeeping, and it has no dependency on the HLE or the GPU layer.

use std::collections::BTreeMap;

use serde::Deserialize;

/// The format version this module reads and writes.
pub const FORMAT: u32 = 1;

/// The shortest window the installer accepts (one rel32 branch, one store).
pub const MIN_WINDOW: usize = 5;
/// The longest window the installer accepts.
pub const MAX_WINDOW: usize = 64;

/// A document the loader could not read.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("the site table format is {found}, this build reads {FORMAT}")]
    Format { found: u32 },
    #[error("the site table does not parse: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("site '{site}': {error}")]
    Site { site: String, error: EntryError },
}

/// Why one site is not installable.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum EntryError {
    #[error("the site has no name")]
    NoName,
    #[error("the RVA is a placeholder")]
    NoRva,
    #[error("the window is empty")]
    NoWindow,
    #[error("the window is {0} bytes, not {MIN_WINDOW} to {MAX_WINDOW}")]
    Length(usize),
    #[error("the window is not lowercase hex: {0}")]
    Hex(String),
    #[error("the declared BLAKE3 is empty")]
    NoDigest,
    #[error("the declared BLAKE3 is not 64 hex digits")]
    DigestShape,
    #[error("the declared BLAKE3 does not match the window")]
    Digest,
}

/// The plan kind (mirrors victory's `patch::SiteKind`, by name).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Patch,
    Pointer,
    InlineHook,
    TlsLoad,
    Vtable,
}

impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Kind::Patch => "patch",
            Kind::Pointer => "pointer",
            Kind::InlineHook => "inline-hook",
            Kind::TlsLoad => "tls-load",
            Kind::Vtable => "vtable",
        }
    }
}

/// How the site is pointed, as the emitted stub form. `Window` is a
/// jump-entered stub that replays a whole window; `Entry` is a function-entry
/// detour; `CallStub`/`CallThrough`/`CallOrSkip` are the call-entered forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Point {
    /// A function entry replaced by a jump to the handler.
    Entry,
    /// A whole `call` replaced by a call-entered stub that returns to the
    /// site's continuation.
    CallStub,
    /// A window replaced by a jump to a jump-entered stub.
    JumpStub,
    /// A window replaced by a jump to a stub that replays the window.
    Window,
    /// A call-entered stub that runs the original routine whole and returns
    /// its answer.
    CallThrough,
    /// A jump-entered stub that either skips the call or replays it.
    CallOrSkip,
    /// A call-entered observe-only probe.
    Probe,
    /// A register-capturing observe-only probe.
    RegisterProbe,
    /// Replacement bytes written over the window.
    Patch,
    /// A stub whose bytes carry absolute slots and are placed at install.
    Raw,
}

impl Point {
    pub const fn name(self) -> &'static str {
        match self {
            Point::Entry => "entry",
            Point::CallStub => "call-stub",
            Point::JumpStub => "jump-stub",
            Point::Window => "window",
            Point::CallThrough => "call-through",
            Point::CallOrSkip => "call-or-skip",
            Point::Probe => "probe",
            Point::RegisterProbe => "register-probe",
            Point::Patch => "patch",
            Point::Raw => "raw",
        }
    }
}

/// The portable injection form a site carries (mirrors `site::Injection`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InjectionForm {
    Bytes,
    CallStub,
    JumpStub,
    Entry,
    Undecided,
}

/// The plan flags, by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Flag {
    WholeInstructions,
    Recomposed,
    WritesCode,
    TestOnly,
    Reviewed,
}

/// The title image a table is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageIdentity {
    /// BLAKE3 of the image, hex. This is the loader's build key.
    pub blake3: String,
    /// SHA-256 of the same image, hex. Kept for the release manifest and an
    /// external check; empty when the table does not carry it.
    pub sha256: String,
    /// Exact size in bytes, when known.
    pub size: Option<u64>,
}

impl ImageIdentity {
    /// The empty identity: a table that has not been read.
    pub fn unknown() -> Self {
        ImageIdentity {
            blake3: String::new(),
            sha256: String::new(),
            size: None,
        }
    }

    /// Whether this identity names a measured build.
    pub fn is_known(&self) -> bool {
        is_hex64(&self.blake3)
    }

    /// Checks an observed image against this one. `observed` must carry the
    /// BLAKE3 the loader computed; the other fields are compared only when
    /// both sides know them.
    pub fn admit(&self, observed: &ImageIdentity) -> Result<(), ImageMismatch> {
        if !is_hex64(&self.blake3) {
            return Err(ImageMismatch::NoFingerprint);
        }
        if !is_hex64(&observed.blake3) {
            return Err(ImageMismatch::NoObservedFingerprint);
        }
        if !self.blake3.eq_ignore_ascii_case(&observed.blake3) {
            return Err(ImageMismatch::Blake3 {
                want: self.blake3.clone(),
                got: observed.blake3.clone(),
            });
        }
        if !observed.sha256.is_empty()
            && !self.sha256.is_empty()
            && !self.sha256.eq_ignore_ascii_case(&observed.sha256)
        {
            return Err(ImageMismatch::Sha256 {
                want: self.sha256.clone(),
                got: observed.sha256.clone(),
            });
        }
        if let (Some(want), Some(got)) = (self.size, observed.size) {
            if got != 0 && want != got {
                return Err(ImageMismatch::Size { want, got });
            }
        }
        Ok(())
    }
}

/// Why an image was refused.
#[derive(Debug, thiserror::Error)]
pub enum ImageMismatch {
    #[error("the table carries no BLAKE3 fingerprint")]
    NoFingerprint,
    #[error("the loader carries no BLAKE3 fingerprint for the image")]
    NoObservedFingerprint,
    #[error("the table is for image blake3 {want}, this image is {got}")]
    Blake3 { want: String, got: String },
    #[error("the table is for image sha256 {want}, this image is {got}")]
    Sha256 { want: String, got: String },
    #[error("the table is for an image of {want} bytes, this image is {got}")]
    Size { want: u64, got: u64 },
}

/// One site as the file carries it, after parsing.
#[derive(Debug, Clone, PartialEq)]
pub struct SiteEntry {
    pub seam: String,
    pub name: String,
    pub rva: Option<u64>,
    pub bytes: Vec<u8>,
    pub blake3: String,
    pub kind: Kind,
    pub point: Point,
    pub injection: InjectionForm,
    pub flags: Vec<Flag>,
    pub hook: Option<String>,
    pub fields: BTreeMap<String, Field>,
}

/// A handler-specific value that is not the site itself: a continuation, a
/// worker, a helper address, or a symbolic constant.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Field {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
}

impl Field {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Field::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Field::Str(value) => Some(value),
            _ => None,
        }
    }
}

impl SiteEntry {
    /// Checks the entry as a site: a name, an RVA, a whole window and its
    /// digest. Pure: it reads no code.
    pub fn verify(&self) -> Result<(), EntryError> {
        // The installers answer with their own refusal name only: the row and
        // the reason are said here, once, so the log alone explains the stop.
        self.checked().inspect_err(|error| {
            tracing::error!(seam = %self.seam, site = %self.name, %error, "site table: the row is refused");
        })
    }

    fn checked(&self) -> Result<(), EntryError> {
        if self.name.trim().is_empty() {
            return Err(EntryError::NoName);
        }
        if self.rva.is_none() {
            return Err(EntryError::NoRva);
        }
        if self.bytes.is_empty() {
            return Err(EntryError::NoWindow);
        }
        if !(MIN_WINDOW..=MAX_WINDOW).contains(&self.bytes.len()) {
            return Err(EntryError::Length(self.bytes.len()));
        }
        if self.blake3.trim().is_empty() {
            return Err(EntryError::NoDigest);
        }
        if !is_hex64(&self.blake3) {
            return Err(EntryError::DigestShape);
        }
        if !self.blake3.eq_ignore_ascii_case(&blake3_hex(&self.bytes)) {
            return Err(EntryError::Digest);
        }
        Ok(())
    }

    /// The window as the installer sees it, if the entry is whole.
    pub fn window(&self) -> Option<&[u8]> {
        self.verify().ok().map(|()| self.bytes.as_slice())
    }
}

/// One notify-only call site: a measured site whose handler observes and
/// returns to the original, but which is not an enginehook seam. It has no
/// switch, class or fallback; only the address, window, digest and its handler
/// fields. The descriptor fill moved to the `binding/table` seam, so the
/// measured table has no notify row at this build.
#[derive(Debug, Clone, PartialEq)]
pub struct NotifyEntry {
    pub name: String,
    pub rva: Option<u64>,
    pub bytes: Vec<u8>,
    pub blake3: String,
    pub fields: BTreeMap<String, Field>,
}

impl NotifyEntry {
    pub fn verify(&self) -> Result<(), EntryError> {
        if self.name.trim().is_empty() {
            return Err(EntryError::NoName);
        }
        if self.rva.is_none() {
            return Err(EntryError::NoRva);
        }
        if self.bytes.is_empty() {
            return Err(EntryError::NoWindow);
        }
        if !(MIN_WINDOW..=MAX_WINDOW).contains(&self.bytes.len()) {
            return Err(EntryError::Length(self.bytes.len()));
        }
        if self.blake3.trim().is_empty() {
            return Err(EntryError::NoDigest);
        }
        if !is_hex64(&self.blake3) {
            return Err(EntryError::DigestShape);
        }
        if !self.blake3.eq_ignore_ascii_case(&blake3_hex(&self.bytes)) {
            return Err(EntryError::Digest);
        }
        Ok(())
    }

    pub fn field(&self, key: &str) -> Option<usize> {
        self.fields
            .get(key)?
            .as_int()
            .and_then(|value| usize::try_from(value).ok())
    }
}

/// A per-build pipeline role: a role name and the measured shader-hash pair
/// that identifies it. The table's image digest is the build key: a role is
/// only installable when the image matches the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineRoleEntry {
    pub role: String,
    pub hashes: Vec<String>,
}

/// One site table: the seams' sites plus any notify-only call sites that are
/// not seams. `notify` keeps its own rows so a non-seam never looks like an
/// installable enginehook site. No row uses it at this build: the descriptor
/// fill is the `binding/table` seam now.
#[derive(Debug, Clone, PartialEq)]
pub struct SiteTable {
    pub image: ImageIdentity,
    pub sites: Vec<SiteEntry>,
    pub notify: Vec<NotifyEntry>,
    pub pipeline_roles: Vec<PipelineRoleEntry>,
}

impl SiteTable {
    pub fn empty() -> Self {
        SiteTable {
            image: ImageIdentity::unknown(),
            sites: Vec::new(),
            notify: Vec::new(),
            pipeline_roles: Vec::new(),
        }
    }

    /// Parses and structurally validates a document. A per-site problem is
    /// reported by [`SiteEntry::verify`] and by [`Self::verify_sites`]; the
    /// document still parses so the loader can name the bad site instead of
    /// dropping the whole file.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let raw: RawTable = toml::from_str(text)?;
        if raw.format != FORMAT {
            return Err(ConfigError::Format { found: raw.format });
        }
        let mut sites = Vec::with_capacity(raw.site.len());
        for raw_site in raw.site {
            let bytes = decode_hex(&raw_site.bytes).map_err(|error| ConfigError::Site {
                site: raw_site.name.clone(),
                error,
            })?;
            sites.push(SiteEntry {
                seam: raw_site.seam,
                name: raw_site.name,
                rva: raw_site.rva,
                bytes,
                blake3: raw_site.blake3,
                kind: raw_site.kind,
                point: raw_site.point,
                injection: raw_site.injection,
                flags: raw_site.flags,
                hook: raw_site.hook,
                fields: raw_site.fields,
            });
        }
        let mut notify = Vec::with_capacity(raw.notify.len());
        for raw_site in raw.notify {
            let bytes = decode_hex(&raw_site.bytes).map_err(|error| ConfigError::Site {
                site: raw_site.name.clone(),
                error,
            })?;
            notify.push(NotifyEntry {
                name: raw_site.name,
                rva: raw_site.rva,
                bytes,
                blake3: raw_site.blake3,
                fields: raw_site.fields,
            });
        }
        let pipeline_roles = raw
            .pipeline_role
            .into_iter()
            .map(|entry| PipelineRoleEntry {
                role: entry.role,
                hashes: entry.hashes,
            })
            .collect();
        Ok(SiteTable {
            image: ImageIdentity {
                blake3: raw.image.blake3,
                sha256: raw.image.sha256,
                size: raw.image.size,
            },
            sites,
            notify,
            pipeline_roles,
        })
    }

    pub fn entry(&self, name: &str) -> Option<&SiteEntry> {
        self.sites.iter().find(|site| site.name == name)
    }

    /// A notify-only call site (the descriptor fill's table).
    pub fn notify(&self, name: &str) -> Option<&NotifyEntry> {
        self.notify.iter().find(|site| site.name == name)
    }

    pub fn by_seam<'a>(&'a self, seam: &'a str) -> impl Iterator<Item = &'a SiteEntry> + 'a {
        self.sites.iter().filter(move |site| site.seam == seam)
    }

    /// Every entry that is not installable, by name and reason. A caller that
    /// installs must leave each one original and log it.
    pub fn verify_sites(&self) -> Vec<(String, EntryError)> {
        let mut out: Vec<(String, EntryError)> = self
            .sites
            .iter()
            .filter_map(|site| site.verify().err().map(|error| (site.name.clone(), error)))
            .collect();
        out.extend(
            self.notify
                .iter()
                .filter_map(|site| site.verify().err().map(|error| (site.name.clone(), error))),
        );
        out
    }

    /// Checks the document against the observed image.
    pub fn verify_image(&self, observed: &ImageIdentity) -> Result<(), ImageMismatch> {
        self.image.admit(observed).inspect_err(|error| {
            let seam = self.sites.first().map_or("-", |site| site.seam.as_str());
            tracing::error!(seam, %error, "site table: the image is refused");
        })
    }

    /// Writes the table back as the file format. The bytes are lowercase hex,
    /// one window per site; fields come last, so a diff names only what moved.
    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("format = {FORMAT}\n\n[image]\n"));
        out.push_str(&format!("blake3 = \"{}\"\n", escape(&self.image.blake3)));
        if !self.image.sha256.is_empty() {
            out.push_str(&format!("sha256 = \"{}\"\n", escape(&self.image.sha256)));
        }
        if let Some(size) = self.image.size {
            out.push_str(&format!("size = {size}\n"));
        }
        for site in &self.sites {
            out.push_str("\n[[site]]\n");
            out.push_str(&format!("seam = \"{}\"\n", escape(&site.seam)));
            out.push_str(&format!("name = \"{}\"\n", escape(&site.name)));
            if let Some(rva) = site.rva {
                out.push_str(&format!("rva = {rva:#x}\n"));
            }
            out.push_str(&format!("bytes = \"{}\"\n", encode_hex(&site.bytes)));
            out.push_str(&format!("blake3 = \"{}\"\n", escape(&site.blake3)));
            out.push_str(&format!("kind = \"{}\"\n", site.kind.name()));
            out.push_str(&format!("point = \"{}\"\n", site.point.name()));
            out.push_str(&format!(
                "injection = \"{}\"\n",
                injection_name(site.injection)
            ));
            out.push_str("flags = [");
            for (index, flag) in site.flags.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&format!("\"{}\"", flag_name(*flag)));
            }
            out.push_str("]\n");
            if let Some(hook) = &site.hook {
                out.push_str(&format!("hook = \"{}\"\n", escape(hook)));
            }
            if !site.fields.is_empty() {
                out.push_str("\n[site.fields]\n");
                for (key, value) in &site.fields {
                    out.push_str(&format!("{} = {}\n", key, field_value(value)));
                }
                out.push('\n');
            }
        }
        for site in &self.notify {
            out.push_str("\n[[notify]]\n");
            out.push_str(&format!("name = \"{}\"\n", escape(&site.name)));
            if let Some(rva) = site.rva {
                out.push_str(&format!("rva = {rva:#x}\n"));
            }
            out.push_str(&format!("bytes = \"{}\"\n", encode_hex(&site.bytes)));
            out.push_str(&format!("blake3 = \"{}\"\n", escape(&site.blake3)));
            if !site.fields.is_empty() {
                out.push_str("\n[notify.fields]\n");
                for (key, value) in &site.fields {
                    out.push_str(&format!("{} = {}\n", key, field_value(value)));
                }
                out.push('\n');
            }
        }
        for entry in &self.pipeline_roles {
            out.push_str("\n[[pipeline_role]]\n");
            out.push_str(&format!("role = \"{}\"\n", escape(&entry.role)));
            out.push_str("hashes = [");
            for (index, hash) in entry.hashes.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&format!("\"{}\"", escape(hash)));
            }
            out.push_str("]\n");
        }
        out
    }
}

/// Decodes a lowercase (or uppercase) hex window, with optional spaces and
/// underscores.
pub fn decode_hex(text: &str) -> Result<Vec<u8>, EntryError> {
    let digits: String = text
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '_')
        .collect();
    if digits.is_empty() {
        return Ok(Vec::new());
    }
    if digits.len() % 2 != 0 {
        return Err(EntryError::Hex(text.to_owned()));
    }
    let mut bytes = Vec::with_capacity(digits.len() / 2);
    for pair in digits.as_bytes().chunks_exact(2) {
        let hi = hex_nibble(pair[0]).ok_or_else(|| EntryError::Hex(text.to_owned()))?;
        let lo = hex_nibble(pair[1]).ok_or_else(|| EntryError::Hex(text.to_owned()))?;
        bytes.push(hi << 4 | lo);
    }
    Ok(bytes)
}

pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// BLAKE3 of a window, lowercase hex. The installer and the table agree on
/// this one digest.
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn is_hex64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn injection_name(injection: InjectionForm) -> &'static str {
    match injection {
        InjectionForm::Bytes => "bytes",
        InjectionForm::CallStub => "call-stub",
        InjectionForm::JumpStub => "jump-stub",
        InjectionForm::Entry => "entry",
        InjectionForm::Undecided => "undecided",
    }
}

fn flag_name(flag: Flag) -> &'static str {
    match flag {
        Flag::WholeInstructions => "whole-instructions",
        Flag::Recomposed => "recomposed",
        Flag::WritesCode => "writes-code",
        Flag::TestOnly => "test-only",
        Flag::Reviewed => "reviewed",
    }
}

fn field_value(field: &Field) -> String {
    match field {
        Field::Int(value) => {
            if *value < 0 {
                value.to_string()
            } else {
                format!("{value:#x}")
            }
        }
        Field::Float(value) => value.to_string(),
        Field::Bool(value) => value.to_string(),
        Field::Str(value) => format!("\"{}\"", escape(value)),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    format: u32,
    image: RawImage,
    #[serde(default)]
    site: Vec<RawSite>,
    #[serde(default)]
    notify: Vec<RawNotify>,
    #[serde(default)]
    pipeline_role: Vec<RawPipelineRole>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPipelineRole {
    role: String,
    #[serde(default)]
    hashes: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawImage {
    #[serde(default)]
    blake3: String,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSite {
    seam: String,
    name: String,
    #[serde(default)]
    rva: Option<u64>,
    #[serde(default)]
    bytes: String,
    #[serde(default)]
    blake3: String,
    #[serde(default = "default_kind")]
    kind: Kind,
    #[serde(default = "default_point")]
    point: Point,
    #[serde(default = "default_injection")]
    injection: InjectionForm,
    #[serde(default)]
    flags: Vec<Flag>,
    #[serde(default)]
    hook: Option<String>,
    #[serde(default)]
    fields: BTreeMap<String, Field>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNotify {
    name: String,
    #[serde(default)]
    rva: Option<u64>,
    #[serde(default)]
    bytes: String,
    #[serde(default)]
    blake3: String,
    #[serde(default)]
    fields: BTreeMap<String, Field>,
}

fn default_kind() -> Kind {
    Kind::Patch
}

fn default_point() -> Point {
    Point::Patch
}

fn default_injection() -> InjectionForm {
    InjectionForm::Undecided
}

#[cfg(test)]
mod tests;
