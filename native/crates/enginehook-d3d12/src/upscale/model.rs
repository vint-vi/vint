//! FSR 4 model choice on the official signed upscaler DLL.
//!
//! The FidelityFX SDK 2.4.0 effect DLL registers four FSR 4 providers under one
//! version id (`0xF5A5CA1E01001002`, name `4.1.2`), in this order in its provider
//! table: FP8, INT8, INT8 (RDNA 2), INT8 Lite. With no version override the DLL takes
//! the **first** provider whose type check (vtable `+0x08`) and device check (vtable
//! `+0x10`, `bool(this, ID3D12Device*)`) accept (`ffxCreateContext` -> table walk at
//! RVA 0x6F00, six entries, filled by the DLL's static initializer at RVA 0x1000). The
//! public API has no model selector (`ffx_upscale.h`, `ffxQueryDescGetVersions` lists
//! one 4.1.2 id). The DLL is MIT-licensed (SDK `license.md`).
//!
//! A forced model replaces the device-check slot of each FSR 4 provider ahead
//! of the chosen one with "decline" and the chosen one's with "accept", after
//! the DLL's own checks proved the GPU runs that model's INT8 path; every other
//! slot holds the DLL's own check, so the model can change between contexts. Only on a
//! DLL whose file BLAKE3 is a known row and whose live table and vtables hold
//! the row's values; anything else is a named refusal, never a patch.

use std::ffi::c_void;
use std::path::Path;

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
use windows::core::Interface;

use super::ffx::Sdk;

/// The user's FSR 4 model choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// AMD's own choice (the DLL is not touched).
    Auto,
    /// The INT8 model (RDNA 3 / RDNA 4).
    Int8,
    /// The INT8 Lite model (12 passes; AMD picks it only on some APUs).
    Int8Lite,
}

/// A forced model on a DLL build that is not a known row.
pub const MODEL_DLL_UNKNOWN: Refusal = Refusal::new("fsr4-model-dll-unknown");
/// The live provider table or a vtable does not hold the row's values.
pub const MODEL_LAYOUT: Refusal = Refusal::new("fsr4-model-layout");
/// The DLL's own checks say this GPU cannot run the chosen model.
pub const MODEL_UNSUPPORTED: Refusal = Refusal::new("fsr4-model-unsupported");
/// The vtable slot could not be written.
pub const MODEL_PATCH: Refusal = Refusal::new("fsr4-model-patch");
/// A forced model while the user's own upscaler answers: it chooses by itself.
pub const MODEL_OWN_UPSCALER: Refusal = Refusal::new("fsr4-model-own-upscaler");
/// The log name for `Auto` while the user's own upscaler answers.
pub const AUTO_OWN_UPSCALER: &str = "chosen by the user's own upscaler";
/// The log name for `Auto` on a module that is not a known build.
pub const AUTO_UNKNOWN_BUILD: &str = "unknown build: AMD's choice, model not identified";
/// The log name for `Auto` on a module whose live provider table is not the
/// known row's (another tool in the process changed it, e.g. OptiScaler).
pub const AUTO_FOREIGN_LAYOUT: &str = "changed provider table: AMD's choice, model not identified";

/// One FSR 4 provider of a known DLL build.
#[derive(Clone, Copy, Debug)]
pub struct ProviderRow {
    pub name: &'static str,
    /// Its vtable (RVA, `.rdata`).
    pub vtable: usize,
    /// The original device check at vtable `+0x10` (RVA).
    pub check: usize,
}

/// A known effect DLL build.
#[derive(Clone, Copy, Debug)]
pub struct Build {
    pub blake3: &'static str,
    pub version: &'static str,
    /// The provider table (RVA, `.data`, filled at load).
    pub table: usize,
    /// The FSR 4 providers, in the table's first four entries.
    pub providers: [ProviderRow; 4],
}

/// Index of the INT8, INT8 (RDNA 2) and Lite rows in [`Build::providers`].
const INT8: usize = 1;
const INT8_NAVI2: usize = 2;
const LITE: usize = 3;
/// The device-check slot: vtable `+0x10`.
const CHECK_SLOT: usize = 2;

/// SDK 2.4.0 `signedbin/amd_fidelityfx_upscaler_dx12.dll`, file version
/// 4.1.2.4555, 57 664 272 bytes.
pub const BUILDS: [Build; 1] = [Build {
    blake3: "e4e6c7b867b8f8767ebf710fd97187d21432542458ca55e816b7b2803fe97834",
    version: "4.1.2.4555",
    table: 0x36E_0678,
    providers: [
        ProviderRow { name: "FSR4 FP8", vtable: 0x363_53A0, check: 0xADA0 },
        ProviderRow { name: "FSR4 INT8", vtable: 0x363_5260, check: 0x9960 },
        ProviderRow { name: "FSR4 INT8 (RDNA 2)", vtable: 0x363_52F0, check: 0xA3C0 },
        ProviderRow { name: "FSR4 INT8 Lite", vtable: 0x363_51C8, check: 0x7CD0 },
    ],
}];

/// The known build whose file BLAKE3 is `hash`.
pub fn build_of(hash: &str) -> Option<&'static Build> {
    BUILDS.iter().find(|build| build.blake3.eq_ignore_ascii_case(hash))
}

/// The BLAKE3 of the file at `path` (hex).
pub fn file_blake3(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|bytes| blake3_hex(&bytes))
}

/// The BLAKE3 of `bytes` (hex).
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Which providers to decline and which to accept for `model`: the
/// providers ahead of the chosen one decline, the chosen one accepts.
/// `None` for [`Model::Auto`].
pub fn plan(model: Model) -> Option<(usize, std::ops::Range<usize>)> {
    match model {
        Model::Auto => None,
        Model::Int8 => Some((INT8, 0..INT8)),
        Model::Int8Lite => Some((LITE, 0..LITE)),
    }
}

/// What a provider's device check answers under a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// The DLL's own check.
    Own,
    Decline,
    Accept,
}

/// The device check of provider `index` under `model` ([`plan`]).
fn answer(model: Model, index: usize) -> Answer {
    match plan(model) {
        Some((chosen, _)) if index == chosen => Answer::Accept,
        Some((_, declined)) if declined.contains(&index) => Answer::Decline,
        _ => Answer::Own,
    }
}

/// Whether the GPU runs `model`, by the DLL's own device checks
/// (`supported[i]` = provider `i`'s original check): INT8 needs the INT8
/// check; Lite needs any INT8 path (INT8, INT8 RDNA 2 or Lite itself).
pub fn runs(model: Model, supported: [bool; 4]) -> bool {
    match model {
        Model::Auto => true,
        Model::Int8 => supported[INT8],
        Model::Int8Lite => supported[INT8] || supported[INT8_NAVI2] || supported[LITE],
    }
}

/// What the first start finds behind the FidelityFX calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// The shipped DLLs; INT8 Lite runs on the card, or not.
    Shipped { lite: bool },
    /// The user's own upscaler ([`super::origin::Origin::is_own`]).
    Own,
}

/// Whether the FSR 4 DLL in `dir` runs INT8 Lite on `device`, by its own
/// device checks: what the first start asks before it chooses an upscaler. The
/// DLL's answers are read only, nothing is forced; the user's own upscaler is
/// not asked. `Err`: a DLL is missing, or its checks cannot be asked.
pub fn offer(dir: &Path, device: &ID3D12Device) -> Result<Offer, Refusal> {
    let sdk = Sdk::load(dir)?;
    if sdk.origin.is_own() {
        return Ok(Offer::Own);
    }
    let build = build_of(&sdk.upscaler_blake3).ok_or(MODEL_DLL_UNKNOWN)?;
    // SAFETY: the effect module `Sdk::load` loaded from the hashed file.
    let supported = unsafe { original_checks(sdk.upscaler_base, build, device) }?;
    Ok(Offer::Shipped { lite: runs(Model::Int8Lite, supported) })
}

/// What the loaded effect DLL (`sdk`) will run under `model` on `device`: the
/// provider row name for the log, or a refusal before any write.
/// [`Model::Auto`] leaves a module it cannot identify untouched: an unknown
/// build, or a provider table another tool in the process changed (a DLL
/// proxy such as OptiScaler). A forced model cannot prove its write there and
/// is refused by name. On a known row `force` writes the slots (`Auto` puts
/// the DLL's own back after an earlier forced choice). With the user's own
/// upscaler in place the model is its choice: nothing is read or written.
pub fn apply(sdk: &Sdk, model: Model, device: &ID3D12Device) -> Result<&'static str, Refusal> {
    if sdk.origin.is_own() {
        return unidentified(model, AUTO_OWN_UPSCALER, MODEL_OWN_UPSCALER);
    }
    let Some(build) = build_of(&sdk.upscaler_blake3) else {
        return unidentified(model, AUTO_UNKNOWN_BUILD, MODEL_DLL_UNKNOWN);
    };
    // SAFETY: the effect module `Sdk::load` loaded from the hashed file.
    let providers = match unsafe { Providers::bind(sdk.upscaler_base, build) } {
        Ok(providers) => providers,
        Err(refusal) => return unidentified(model, AUTO_FOREIGN_LAYOUT, refusal),
    };
    Ok(match providers.force(model, device)? {
        Some(index) => providers.name(index),
        None => "none: no FSR 4 provider accepts this GPU",
    })
}

/// The name, or refusal, for `model` when the effect module cannot be
/// identified: `Auto` touches nothing so it continues with the model
/// unidentified; a forced model is refused by name.
pub fn unidentified(model: Model, name: &'static str, refusal: Refusal) -> Result<&'static str, Refusal> {
    if model == Model::Auto { Ok(name) } else { Err(refusal) }
}

/// The provider AMD's walk takes: the first FSR 4 row whose check accepts.
pub fn first(supported: [bool; 4]) -> Option<usize> {
    supported.iter().position(|&ok| ok)
}

type Check = unsafe extern "system" fn(*const c_void, *mut c_void) -> bool;

extern "system" fn decline(_this: *const c_void, _device: *mut c_void) -> bool {
    false
}

extern "system" fn accept(_this: *const c_void, device: *mut c_void) -> bool {
    !device.is_null()
}

/// The FSR 4 providers of the loaded DLL, verified against a known row.
pub struct Providers {
    base: usize,
    build: &'static Build,
    /// The provider objects (the table's first four entries).
    objects: [usize; 4],
}

/// The provider objects of the row in the module at `base`: table entries
/// whose first word is the row's vtable.
///
/// # Safety
/// `base` is the loaded module of `build`'s file.
unsafe fn objects(base: usize, build: &'static Build) -> Result<[usize; 4], Refusal> {
    let mut out = [0usize; 4];
    for (index, row) in build.providers.iter().enumerate() {
        // SAFETY: the table and the objects are the module's own data.
        let object = unsafe { ((base + build.table + 8 * index) as *const usize).read() };
        if object == 0 || object == usize::MAX || unsafe { (object as *const usize).read() } != base + row.vtable {
            return Err(MODEL_LAYOUT);
        }
        out[index] = object;
    }
    Ok(out)
}

/// Runs the row's pinned original device checks (`bool(this, ID3D12Device*)`)
/// on `device`.
///
/// # Safety
/// `base` is the loaded module of `build`'s file and `objects` its providers.
unsafe fn checks(base: usize, build: &'static Build, objects: &[usize; 4], device: &ID3D12Device) -> [bool; 4] {
    let mut out = [false; 4];
    for (index, row) in build.providers.iter().enumerate() {
        // SAFETY: the row's verified function, `bool(this, ID3D12Device*)`.
        let check = unsafe { std::mem::transmute::<usize, Check>(base + row.check) };
        // SAFETY: the provider object and a live device.
        out[index] = unsafe { check(objects[index] as *const c_void, device.as_raw()) };
    }
    out
}

/// The DLL's own device checks on `device`: the provider objects and their
/// vtables must be the row's, the live check slots are not read (another
/// tool's answers there are not the DLL's).
///
/// # Safety
/// `base` is the loaded module of `build`'s file.
unsafe fn original_checks(base: usize, build: &'static Build, device: &ID3D12Device) -> Result<[bool; 4], Refusal> {
    let objects = unsafe { objects(base, build) }?;
    Ok(unsafe { checks(base, build, &objects, device) })
}

impl Providers {
    /// Binds the DLL loaded at `base` whose file is `build`: the table's
    /// entries must be objects whose vtable is the row's, and each vtable's
    /// check slot the row's original or one of this module's answers.
    ///
    /// # Safety
    /// `base` is the loaded module of `build`'s file.
    pub unsafe fn bind(base: usize, build: &'static Build) -> Result<Providers, Refusal> {
        let objects = unsafe { objects(base, build) }?;
        for row in build.providers.iter() {
            let slot = unsafe { ((base + row.vtable + 8 * CHECK_SLOT) as *const usize).read() };
            if slot != base + row.check && slot != decline as *const () as usize && slot != accept as *const () as usize {
                return Err(MODEL_LAYOUT);
            }
        }
        Ok(Providers { base, build, objects })
    }

    /// The original device checks on `device`.
    pub fn supported(&self, device: &ID3D12Device) -> [bool; 4] {
        // SAFETY: the bound module and its verified provider objects.
        unsafe { checks(self.base, self.build, &self.objects, device) }
    }

    /// Makes the DLL take `model` on `device` ([`Model::Auto`]: its own
    /// checks), whatever model an earlier call chose. Answers the provider
    /// index the DLL will take. A refused model writes nothing.
    pub fn force(&self, model: Model, device: &ID3D12Device) -> Result<Option<usize>, Refusal> {
        let supported = self.supported(device);
        if !runs(model, supported) {
            return Err(MODEL_UNSUPPORTED);
        }
        for (index, row) in self.build.providers.iter().enumerate() {
            self.write(
                index,
                match answer(model, index) {
                    Answer::Own => self.base + row.check,
                    Answer::Decline => decline as *const () as usize,
                    Answer::Accept => accept as *const () as usize,
                },
            )?;
        }
        Ok(plan(model).map_or_else(|| first(supported), |(chosen, _)| Some(chosen)))
    }

    /// The row name of provider `index`.
    pub fn name(&self, index: usize) -> &'static str {
        self.build.providers.get(index).map_or("?", |row| row.name)
    }

    fn write(&self, index: usize, function: usize) -> Result<(), Refusal> {
        let at = (self.base + self.build.providers[index].vtable + 8 * CHECK_SLOT) as *mut usize;
        let mut before = PAGE_PROTECTION_FLAGS(0);
        // SAFETY: one verified 8-byte vtable slot of the loaded DLL; the
        // page's protection is given back. Written before the create that
        // reads it, under the lock every create of a context holds.
        unsafe {
            VirtualProtect(at.cast(), 8, PAGE_READWRITE, &mut before).map_err(|_| MODEL_PATCH)?;
            at.write(function);
            let mut ignored = PAGE_PROTECTION_FLAGS(0);
            let _ = VirtualProtect(at.cast(), 8, before, &mut ignored);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
