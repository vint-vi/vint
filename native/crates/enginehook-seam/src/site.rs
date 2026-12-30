//! One enginehook site: its expected bytes, the injection form, and the
//! patch that can be restored exactly.
//!
//! The table is shaped on Victory's `victory/patch/plan.h` (GPL-3.0-or-later,
//! ported the measurement): the same `SiteKind` values and the same `SiteFlags`
//! bits, so a seam that is measured in Victory terms needs no translation.
//! Execution differs in one place: `plan.h`'s `InlineHook` is an *entry*
//! hook, while the enginehook convention makes a mid-function window the
//! normal case. That is the extra [`Injection`] form: `Entry` is exactly
//! `plan.h`'s `InlineHook`, and `Bytes`/`CallStub`/`JumpStub` are the
//! mid-function patches a `Patch` site carries here. An entry detour is
//! opt-in by naming [`Injection::Entry`]; it is never what an undecided or
//! patch site falls back to.
//!
//! This module is policy and bookkeeping only. The window is decoded by
//! [`crate::arch`] and every byte is written by [`crate::patch`]; there is
//! no second decoder and no second writer, and no trampoline emitter. An
//! entry detour copies the displaced instructions with `patch::detour`, so
//! the site itself never relocates a prologue: if the window holds a
//! relative branch, `arch::displaced` refuses it and this module declines
//! the site (a `jcc` relocation is a future extension of `arch`, to be added
//! only when a measured seam needs it).
//!
//! A stub supplied for `CallStub`/`JumpStub` is the seam's own machine code;
//! under CFG it must not hold an indirect branch unless that target is
//! registered, and the `REVIEWED` flag records that someone read
//! it. Direct `e8`/`e9` rel32 (what this module writes to reach the stub) are
//! not CFG targets. The stub also owns the stack: it is entered with the
//! title's alignment (RSP % 16 == 8 after the call, as at a function entry)
//! and must keep RSP 16-byte aligned at any `call` it makes, and leave every
//! register the displaced instructions would have left.
//!
//! The safety contract, taken from Victory and stated for the adapter:
//!
//! - [`install_site`] and [`InstalledSite::restore`] write image code and are
//!   valid only while **no thread runs the site**: at load before the entry
//!   point, and at process exit after the title's threads have ended. The
//!   adapter installs before `spawn_main` and never at runtime, and the
//!   writer's own [`crate::phase`] check refuses the install once the title has
//!   started.
//! - The hook entry itself takes no lock and allocates nothing on its call
//!   path; this module is not called from the seam.
//! - A detour function is `extern "system"` and must not unwind: a panic at
//!   that boundary aborts, it does not travel into the engine. The process
//!   panic hook ([`crate::panic`]) records the payload and a backtrace before
//!   that abort.
//! - Our pages are written while writable and made executable (`W^X`) before
//!   the entry branch is written; the site is writable only for the write
//!   itself and gets its previous protection back. `FlushInstructionCache`
//!   follows every write. With ACG on [`install_site`] refuses every site.
//! - Install/uninstall happens with no thread inside the bytes, so there is
//!   no lock and no atomicity machinery here.
//! - CFG: the site's branch to its stub, and a detour's branch to its relay
//!   and back, are direct `e8`/`e9` rel32, which CFG does not check. The
//!   relay's jump to the handler, and a stub's own jump or call to it, are
//!   indirect when the handler is beyond a 32-bit displacement of the relay
//!   or stub — the product's normal case: the title is relocated ~140 TB
//!   from `enginehook.exe`. Such a branch is refused only when the process's CFG
//!   policy reads as provably on, and before anything is written; a policy
//!   read as off, or one that cannot be read, admits it.
//! - CET: nothing here writes the stack. A direct `jmp` pushes nothing, and a
//!   `call`/`ret` pair leaves the shadow stack as the hardware recorded it.

use core::fmt;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::arch;
use crate::mitigation::Mitigations;
use crate::sitetable::MIN_WINDOW;
use crate::patch::{self, DetourError};

/// One enginehook site's plan kind (Victory `patch::SiteKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteKind {
    /// Bytes written over bytes: the mid-function window.
    Patch = 1,
    /// A pointer or table entry aimed elsewhere.
    Pointer = 2,
    /// A function entry replaced by a jump, its prologue relocated.
    InlineHook = 3,
    /// A TLS callback entry.
    TlsLoad = 4,
    /// A vtable slot.
    Vtable = 5,
}

impl SiteKind {
    /// The plan's numeric value, so a table can be compared with one.
    pub const fn code(self) -> u16 {
        self as u16
    }

    pub const fn name(self) -> &'static str {
        match self {
            SiteKind::Patch => "patch",
            SiteKind::Pointer => "pointer",
            SiteKind::InlineHook => "inline-hook",
            SiteKind::TlsLoad => "tls-load",
            SiteKind::Vtable => "vtable",
        }
    }
}

/// The plan's site flags (Victory `SiteFlags`). Same bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiteFlags(u16);

impl SiteFlags {
    pub const NONE: SiteFlags = SiteFlags(0);
    /// The expected window and the replacement are whole instructions.
    pub const WHOLE_INSTRUCTIONS: SiteFlags = SiteFlags(1 << 0);
    /// The replacement was recomposed (not byte-identical to a build).
    pub const RECOMPOSED: SiteFlags = SiteFlags(1 << 1);
    /// The site writes code.
    pub const WRITES_CODE: SiteFlags = SiteFlags(1 << 2);
    /// Test-only site; the adapter leaves it original unless asked.
    pub const TEST_ONLY: SiteFlags = SiteFlags(1 << 3);
    /// This site was read and checked by a person.
    pub const REVIEWED: SiteFlags = SiteFlags(1 << 4);

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn union(self, other: SiteFlags) -> SiteFlags {
        SiteFlags(self.0 | other.0)
    }

    pub const fn contains(self, other: SiteFlags) -> bool {
        self.0 & other.0 == other.0
    }
}

/// The bytes that must be at the site before anything is written.
///
/// A site that is not measured yet carries [`Expected::UNKNOWN`]: empty
/// bytes and an empty digest. It is refused as `Unverified`, with the note
/// in the table saying what closes it, never installed on a guess.
#[derive(Debug, Clone, Copy)]
pub struct Expected {
    pub bytes: &'static [u8],
    /// BLAKE3 of `bytes`, hex. Empty only when `bytes` is empty.
    ///
    /// A measured site carries it. Compute it as `blake3::hash(bytes).to_hex()`
    /// (lowercase hex).
    pub blake3: &'static str,
}

impl Expected {
    /// A site whose bytes and RVA are still to be measured.
    pub const UNKNOWN: Expected = Expected {
        bytes: &[],
        blake3: "",
    };

    pub fn is_known(&self) -> bool {
        !self.bytes.is_empty()
    }

    /// Checks the window as a window: length 5 to 64, whole instructions,
    /// and the declared digest matching the bytes. Pure: it reads no code.
    ///
    /// A window with bytes but no digest is still unmeasured.
    pub fn check(&self) -> Result<[u8; 32], ExpectedError> {
        if !self.is_known() || self.blake3.is_empty() {
            return Err(ExpectedError::Unverified);
        }
        if !(MIN_WINDOW..=arch::MAX_WINDOW).contains(&self.bytes.len()) {
            return Err(ExpectedError::Length(self.bytes.len()));
        }
        let digest = blake3::hash(self.bytes);
        if !self.blake3.eq_ignore_ascii_case(digest.to_hex().as_str()) {
            return Err(ExpectedError::Digest);
        }
        arch::boundaries(self.bytes).map_err(|at| ExpectedError::Instructions { at })?;
        Ok(*digest.as_bytes())
    }

    /// Offset of the first byte of `memory` that differs, if any.
    pub fn mismatch(&self, memory: &[u8]) -> Option<usize> {
        self.bytes.iter().zip(memory).position(|(want, got)| want != got)
    }
}

/// Why a site's expected window is not usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedError {
    /// No bytes and no digest: the RVA is a placeholder.
    Unverified,
    /// Outside 5 to 64 bytes.
    Length(usize),
    /// The declared BLAKE3 does not match the bytes.
    Digest,
    /// The bytes are not a whole number of instructions: the last one
    /// starts at this offset and runs past the window.
    Instructions { at: usize },
}

impl fmt::Display for ExpectedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExpectedError::Unverified => f.write_str("the site is a placeholder"),
            ExpectedError::Length(len) => write!(
                f,
                "the expected window must be {MIN_WINDOW} to {} bytes, not {len}",
                arch::MAX_WINDOW
            ),
            ExpectedError::Digest => f.write_str("the expected bytes do not match their digest"),
            ExpectedError::Instructions { at } => {
                write!(f, "the expected window cuts the instruction at +{at:#x}")
            }
        }
    }
}

/// How the site is injected. `Entry` is `plan.h`'s `InlineHook`; the rest
/// are the mid-function forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Injection {
    /// Write [`SiteSpec::write`] over the window (same length, whole
    /// instructions).
    Bytes,
    /// Replace the window with a call to [`SiteSpec::stub`], NOPs after; the
    /// stub returns and the displaced instructions are not replayed.
    CallStub,
    /// Replace the window with a jump to [`SiteSpec::stub`].
    JumpStub,
    /// The function entry jumps to [`SiteSpec::hook`]; the displaced
    /// instructions are relocated into a page of ours by
    /// [`crate::patch::detour`], and the hook calls that copy for the
    /// original.
    Entry,
    /// The seam is not measured yet: no injection form is chosen.
    Undecided,
}

impl Injection {
    pub const fn name(self) -> &'static str {
        match self {
            Injection::Bytes => "bytes",
            Injection::CallStub => "call-stub",
            Injection::JumpStub => "jump-stub",
            Injection::Entry => "entry",
            Injection::Undecided => "undecided",
        }
    }

    /// The `plan.h` kind this form belongs to.
    pub const fn kind(self) -> SiteKind {
        match self {
            Injection::Bytes | Injection::CallStub | Injection::JumpStub => SiteKind::Patch,
            Injection::Entry => SiteKind::InlineHook,
            Injection::Undecided => SiteKind::Patch,
        }
    }
}

/// One place to hook: where, what must be there, and how it is replaced.
///
/// `Copy` on purpose: the table is a `const` array and the adapter reads it
/// without allocation.
#[derive(Debug, Clone, Copy)]
pub struct SiteSpec {
    /// Stable name for the report and every refusal.
    pub name: &'static str,
    /// Offset from the image base. `None` while the table entry is a
    /// placeholder.
    pub rva: Option<usize>,
    /// The bytes the site must hold before anything is written.
    pub expected: Expected,
    /// `plan.h`'s kind.
    pub kind: SiteKind,
    /// `plan.h`'s flags.
    pub flags: SiteFlags,
    /// The injection form this site uses.
    pub injection: Injection,
    /// The replacement bytes, for [`Injection::Bytes`].
    pub write: &'static [u8],
    /// Position-independent code ending in `ret` (call) or a jump to the
    /// continuation (jump), for the stub forms. Placed within rel32 of the
    /// site by [`install_site`].
    pub stub: &'static [u8],
    /// The detour's address, for [`Injection::Entry`]. Zero until the seam
    /// has an implementation. It names an `extern "system"` function: the
    /// title's code enters it directly, so a panic there must abort at that
    /// boundary (`panic_cannot_unwind`) rather than unwind into the engine.
    pub hook: usize,
}

/// A refusal from installing one site.
#[derive(Debug, thiserror::Error)]
pub enum SiteError {
    #[error("the site has no name")]
    NoName,
    #[error("site '{name}': the RVA is a placeholder")]
    UnverifiedRva { name: &'static str },
    #[error("site '{name}': {error}")]
    Expected {
        name: &'static str,
        error: ExpectedError,
    },
    #[error("site '{name}' at image+{at:#x}: expected {want:#04x} at +{offset:#x}, found {found:#04x}")]
    OtherCode {
        name: &'static str,
        at: usize,
        offset: usize,
        want: u8,
        found: u8,
    },
    #[error("site '{name}' at image+{at:#x}: the expected window is not whole instructions: the instruction at +{cut:#x} runs past it")]
    NotInstructions {
        name: &'static str,
        at: usize,
        cut: usize,
    },
    #[error("site '{name}': the injection form is not chosen")]
    Undecided { name: &'static str },
    #[error("site '{name}': a {injection} form is a {form_kind} site, not a {kind} site")]
    KindMismatch {
        name: &'static str,
        injection: &'static str,
        form_kind: &'static str,
        kind: &'static str,
    },
    #[error("site '{name}': this form needs a handler and none is set")]
    NoHandler { name: &'static str },
    #[error("site '{name}': the {len}-byte replacement does not cover the {window}-byte window")]
    WriteLength {
        name: &'static str,
        len: usize,
        window: usize,
    },
    #[error("site '{name}': the {len}-byte short window cannot hold a jump/call stub branch; it needs a 5-byte or wider measured window")]
    ShortStubWindow {
        name: &'static str,
        len: usize,
    },
    #[error("site '{name}': the stub page is not within rel32 of the site")]
    StubOutOfReach { name: &'static str },
    #[error("site '{name}': the process prohibits dynamic code (ACG); no site can be patched")]
    DynamicCodeProhibited { name: &'static str },
    #[error("site '{name}': the {form} form holds an indirect branch, or a byte that is not proven code, at +{at:#x}, and CFG reads as on; nothing indirect is admitted")]
    IndirectUnderCfg {
        name: &'static str,
        form: &'static str,
        at: usize,
    },
    #[error("site '{name}' at image+{at:#x}: the window holds a relative branch, or a branch enters it; a jcc/jmp relocation is not implemented (extend `arch`) and the site declines")]
    NotDisplaceable { name: &'static str, at: usize },
    #[error("site '{name}': the site at image+{at:#x} is outside the image")]
    OutsideImage { name: &'static str, at: usize },
    #[error("site '{name}': no executable memory within rel32 of the site")]
    NoRoom { name: &'static str },
    #[error("site '{name}': {error}")]
    Detour {
        name: &'static str,
        #[source]
        error: DetourError,
    },
    #[error("site '{name}': the site changed after install at +{offset:#x}; refusing to restore")]
    Changed {
        name: &'static str,
        offset: usize,
        want: u8,
        found: u8,
    },
    #[error("site '{name}': the site is not installed")]
    NotInstalled { name: &'static str },
}

/// One installed site: what it replaced and what it wrote, so a restore is
/// exact.
#[derive(Debug)]
pub struct InstalledSite {
    name: &'static str,
    target: usize,
    kind: SiteKind,
    injection: Injection,
    original: Vec<u8>,
    written: Vec<u8>,
    trampoline: Option<usize>,
    stub: Option<usize>,
    copied: usize,
    installed: bool,
}

impl InstalledSite {
    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn target(&self) -> usize {
        self.target
    }

    pub fn kind(&self) -> SiteKind {
        self.kind
    }

    pub fn injection(&self) -> Injection {
        self.injection
    }

    /// Bytes of the original prologue the detour relocated (entry form).
    pub fn copied(&self) -> usize {
        self.copied
    }

    /// Bytes written at the site.
    pub fn written(&self) -> usize {
        self.written.len()
    }

    /// The relocated displaced instructions, for the hook to call for the
    /// original (entry form). The adapter stores it in the seam's own
    /// `AtomicUsize` after install; nothing on the call path reads this
    /// record.
    pub fn trampoline(&self) -> Option<usize> {
        self.trampoline
    }

    /// The stub's page, for the report (stub forms).
    pub fn stub(&self) -> Option<usize> {
        self.stub
    }

    pub fn is_installed(&self) -> bool {
        self.installed
    }

    /// Whether the site still holds the bytes this install wrote.
    ///
    /// # Safety
    /// The site is mapped code that the caller still owns.
    pub unsafe fn verify(&self) -> Result<(), SiteError> {
        // SAFETY: the caller keeps the site mapped (this function's contract), and `written` is
        // the length that was installed at `target`.
        let memory = unsafe { std::slice::from_raw_parts(self.target as *const u8, self.written.len()) };
        if let Some(offset) = self
            .written
            .iter()
            .zip(memory)
            .position(|(want, got)| want != got)
        {
            return Err(SiteError::Changed {
                name: self.name,
                offset,
                want: self.written[offset],
                found: memory[offset],
            });
        }
        Ok(())
    }

    /// Restores the exact bytes the install displaced.
    ///
    /// Refuses, and leaves the site alone, if the site no longer holds the
    /// bytes the install wrote (someone else patched it): the same refusal
    /// Victory's `InlineHook::Uninstall` makes.
    ///
    /// # Safety
    /// No thread is running the site (load or exit), and the image is still
    /// mapped at the same address.
    pub unsafe fn restore(&mut self) -> Result<(), SiteError> {
        if !self.installed {
            return Err(SiteError::NotInstalled { name: self.name });
        }
        // SAFETY: `restore` has the same contract as `verify`, and more: the caller keeps the site
        // mapped.
        unsafe { self.verify()? };
        let written = self.written.clone();
        let original = self.original.clone();
        // SAFETY: as this function's contract; `patch` compares `written`
        // before it writes and leaves the bytes as they were on refusal.
        unsafe { patch::patch(self.target, &written, &original) }.map_err(|error| SiteError::Detour {
            name: self.name,
            error,
        })?;
        self.installed = false;
        Ok(())
    }
}

/// Installs one site, after checking every byte it is about to replace.
///
/// On an error the image is untouched: the expected bytes are compared in
/// full before the write, and the write itself is a single checked
/// `patch::patch`, `patch::detour` or `patch::place_code`. A detour whose
/// hook no reachable page of ours can jump to is refused by `patch` before
/// anything is written.
///
/// # Safety
/// `base` is the mapped image of `image_size` bytes; no thread is executing
/// the site; the site's handler and stub live as long as the process. Install
/// before the title's entry point, never at runtime.
pub unsafe fn install_site(
    base: usize,
    image_size: usize,
    site: SiteSpec,
) -> Result<InstalledSite, SiteError> {
    // SAFETY: as this function's contract.
    unsafe { install_with(base, image_size, site, *Mitigations::current()) }
}

/// [`install_site`] with the process mitigations given, so the CFG admission
/// rule can be exercised without changing the host's policy.
///
/// # Safety
/// As [`install_site`].
unsafe fn install_with(
    base: usize,
    image_size: usize,
    site: SiteSpec,
    mitigations: Mitigations,
) -> Result<InstalledSite, SiteError> {
    let name = site.name;
    if name.is_empty() {
        return Err(SiteError::NoName);
    }
    let Some(rva) = site.rva else {
        return Err(SiteError::UnverifiedRva { name });
    };
    if rva.checked_add(site.expected.bytes.len()).is_none_or(|end| end > image_size) {
        return Err(SiteError::OutsideImage { name, at: rva });
    }
    if site.injection == Injection::Undecided {
        return Err(SiteError::Undecided { name });
    }
    if site.injection.kind() != site.kind {
        return Err(SiteError::KindMismatch {
            name,
            injection: site.injection.name(),
            form_kind: site.injection.kind().name(),
            kind: site.kind.name(),
        });
    }
    site.expected
        .check()
        .map_err(|error| SiteError::Expected { name, error })?;

    let target = base + rva;
    // SAFETY: the window is inside the image, by the check above.
    let memory = unsafe { std::slice::from_raw_parts(target as *const u8, site.expected.bytes.len()) };
    if let Some(offset) = site.expected.mismatch(memory) {
        return Err(SiteError::OtherCode {
            name,
            at: rva,
            offset,
            want: site.expected.bytes[offset],
            found: memory[offset],
        });
    }
    // The whole window, not only the prologue, must be whole instructions.
    arch::boundaries(site.expected.bytes)
        .map_err(|cut| SiteError::NotInstructions { name, at: rva, cut })?;

    if !mitigations.allows_dynamic_code() {
        return Err(SiteError::DynamicCodeProhibited { name });
    }

    match site.injection {
        Injection::Bytes => {
            if site.write.len() != site.expected.bytes.len() {
                return Err(SiteError::WriteLength {
                    name,
                    len: site.write.len(),
                    window: site.expected.bytes.len(),
                });
            }
            arch::boundaries(site.write)
                .map_err(|cut| SiteError::NotInstructions { name, at: rva, cut })?;
            // SAFETY: as this function's contract; `patch` compares first.
            unsafe { patch::patch(target, site.expected.bytes, site.write) }.map_err(|error| {
                SiteError::Detour {
                    name,
                    error,
                }
            })?;
            Ok(InstalledSite {
                name,
                target,
                kind: site.kind,
                injection: site.injection,
                original: site.expected.bytes.to_vec(),
                written: site.write.to_vec(),
                trampoline: None,
                stub: None,
                copied: 0,
                installed: true,
            })
        }
        Injection::CallStub | Injection::JumpStub => {
            if site.expected.bytes.len() < 5 {
                return Err(SiteError::ShortStubWindow {
                    name,
                    len: site.expected.bytes.len(),
                });
            }
            if site.stub.is_empty() {
                return Err(SiteError::NoHandler { name });
            }
            // The branch this module writes to the stub (site → stub) is
            // direct; the stub's own bytes may hold a branch CFG checks (the
            // product's stub → handler leg is always indirect, the title is
            // ~140 TB from our handlers). Only a policy that reads as
            // provably on refuses that, and the refusal is before the stub
            // page is written.
            let indirect = arch::indirect(site.stub);
            if mitigations.prohibits_indirect_targets()
                && let Some(at) = indirect
            {
                return Err(SiteError::IndirectUnderCfg {
                    name,
                    form: site.injection.name(),
                    at,
                });
            }
            let stub_page = patch::place_code(target, site.stub)
            .map_err(|error| SiteError::Detour {
                name,
                error,
            })?;
            let mut written = vec![0x90u8; site.expected.bytes.len()];
            written[0] = if site.injection == Injection::CallStub {
                0xE8
            } else {
                0xE9
            };
            let delta = rel32(target + 5, stub_page).ok_or(SiteError::StubOutOfReach { name })?;
            written[1..5].copy_from_slice(&delta.to_le_bytes());
            // SAFETY: as this function's contract; `patch` compares first.
            unsafe { patch::patch(target, site.expected.bytes, &written) }.map_err(|error| {
                SiteError::Detour {
                    name,
                    error,
                }
            })?;
            Ok(InstalledSite {
                name,
                target,
                kind: site.kind,
                injection: site.injection,
                original: site.expected.bytes.to_vec(),
                written,
                trampoline: None,
                stub: Some(stub_page),
                copied: 0,
                installed: true,
            })
        }
        Injection::Entry => {
            if site.hook == 0 {
                return Err(SiteError::NoHandler { name });
            }
            // The function's jump to the relay and the copy's return are
            // direct `jmp rel32`; the relay's jump to the hook is direct when
            // a page between the two fits, else the absolute `jmp [rip+0]`
            // (the product's case: the title is ~140 TB from our handlers).
            // `detour` refuses, before writing, when that is all it can do
            // and CFG reads as on.
            //
            // The declared window is the extent the installer can see: a
            // branch from beyond it into it is what the table's
            // `REVIEWED` covers.
            let end = target + site.expected.bytes.len();
            // SAFETY: the window is inside the image, by the check above, and
            // starts at a whole instruction.
            let (original, relative) = unsafe { arch::displaced(target, end) }
                .ok_or(SiteError::NotDisplaceable { name, at: rva })?;
            // The hook reads this address to call the function as it was.
            // Leaked: the detour's page outlives every restore.
            let cell: &'static AtomicUsize = Box::leak(Box::new(AtomicUsize::new(0)));
            // SAFETY: as this function's contract; the displaced window was
            // compared with `expected` above and `detour` compares it again.
            unsafe { patch::detour_with(target, &original, &relative, site.hook, cell, mitigations) }
                .map_err(|error| match error {
                    DetourError::IndirectUnderCfg(at) => SiteError::IndirectUnderCfg {
                        name,
                        form: site.injection.name(),
                        at,
                    },
                    error => SiteError::Detour { name, error },
                })?;
            let copied = original.len();
            // SAFETY: the bytes just written at the site, by the call above.
            let written = unsafe {
                std::slice::from_raw_parts(target as *const u8, copied).to_vec()
            };
            Ok(InstalledSite {
                name,
                target,
                kind: site.kind,
                injection: site.injection,
                original,
                written,
                trampoline: Some(cell.load(Ordering::Acquire)),
                stub: None,
                copied,
                installed: true,
            })
        }
        Injection::Undecided => unreachable!("refused above"),
    }
}

/// The rel32 displacement from the end of a five-byte branch at `from` to
/// `to`.
fn rel32(from: usize, to: usize) -> Option<i32> {
    i32::try_from(to as i64 - from as i64).ok()
}

/// A set of sites installed together: if one is refused, the ones already
/// installed are restored again and the image is left as it was found
/// (Victory's `HookSet`).
#[derive(Debug, Default)]
pub struct HookSet {
    installed: Vec<InstalledSite>,
}

/// Why a set did not install, or did not restore, completely.
#[derive(Debug, thiserror::Error)]
pub enum SetError {
    #[error("hook set: no sites")]
    Empty,
    #[error("hook set: duplicate site name '{0}'")]
    Duplicate(&'static str),
    #[error("hook set: site '{site}' refused: {error}; rolled back {rolled_back}, {unrestored} left installed")]
    Refused {
        site: &'static str,
        #[source]
        error: SiteError,
        rolled_back: usize,
        unrestored: usize,
    },
    #[error("hook set: restoring refused: {error}; {remaining} sites remain installed")]
    Restore {
        #[source]
        error: SiteError,
        remaining: usize,
    },
}

impl HookSet {
    /// Installs every site, or none: a refusal rolls back the ones already
    /// installed, newest first.
    ///
    /// # Safety
    /// As [`install_site`], for every site.
    pub unsafe fn install(
        base: usize,
        image_size: usize,
        sites: &[SiteSpec],
    ) -> Result<HookSet, SetError> {
        if sites.is_empty() {
            return Err(SetError::Empty);
        }
        for (index, site) in sites.iter().enumerate() {
            if sites[..index].iter().any(|earlier| earlier.name == site.name) {
                return Err(SetError::Duplicate(site.name));
            }
        }
        let mut installed = Vec::with_capacity(sites.len());
        for site in sites {
            // SAFETY: as this function's contract.
            match unsafe { install_site(base, image_size, *site) } {
                Ok(site) => installed.push(site),
                Err(error) => {
                    let rolled_back = installed.len();
                    let mut unrestored = 0usize;
                    for done in installed.iter_mut().rev() {
                        // SAFETY: the set installs at load, as its contract.
                        if unsafe { done.restore() }.is_err() {
                            unrestored += 1;
                        }
                    }
                    return Err(SetError::Refused {
                        site: site.name,
                        error,
                        rolled_back,
                        unrestored,
                    });
                }
            }
        }
        Ok(HookSet { installed })
    }

    /// Restores every site, newest first. Sites whose bytes changed are kept
    /// and the first refusal is returned.
    ///
    /// # Safety
    /// As [`InstalledSite::restore`].
    pub unsafe fn restore(&mut self) -> Result<(), SetError> {
        let mut first = None;
        for site in self.installed.iter_mut().rev() {
            // SAFETY: as this function's contract.
            if let Err(error) = unsafe { site.restore() } {
                if first.is_none() {
                    first = Some(error);
                }
            }
        }
        self.installed.retain(|site| site.is_installed());
        match first {
            Some(error) => Err(SetError::Restore {
                error,
                remaining: self.installed.len(),
            }),
            None => Ok(()),
        }
    }

    pub fn len(&self) -> usize {
        self.installed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.installed.is_empty()
    }

    pub fn find(&self, name: &str) -> Option<&InstalledSite> {
        self.installed.iter().find(|site| site.name == name)
    }
}

#[cfg(test)]
mod tests;
