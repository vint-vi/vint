//! Pipeline-create diagnostics: which stage a failed create named, and
//! whether the device was already removed before the create ran.
//!
//! A driver internal error removes the device without a page fault, so DRED
//! has nothing to say; the first host call that fails afterwards is usually a
//! pipeline create. [`removed_before`] (diagnostics builds) separates "this
//! create removed the device" from "the device was already gone", and
//! [`stage_ids`] names the console containers so the stage can be found and
//! replayed offline (diagnostics builds also write them to the temp folder).

#[cfg(feature = "diagnostics")]
use super::*;
use crate::pipeline::ShaderBytecode;

pub(super) use crate::measure::gpu_trail::stage_id;

/// [`stage_id`] of a stage every create names (the hang report's trail).
/// The byte walk runs once per distinct container: the container's own
/// 16-byte digest (`DXBC` header, bytes 4..20) and length find it again. The
/// table holds the title's distinct stages, a few thousand entries.
pub(super) fn stage_name(bytes: &[u8]) -> u64 {
    use std::collections::HashMap;
    use std::sync::{Mutex, PoisonError};
    type Names = HashMap<([u8; 16], usize), u64, foldhash::fast::FixedState>;
    static NAMES: Mutex<Names> = Mutex::new(HashMap::with_hasher(foldhash::fast::FixedState::with_seed(0)));
    let digest = bytes.get(4..20).and_then(|digest| <[u8; 16]>::try_from(digest).ok());
    let Some(digest) = digest.filter(|digest| bytes.starts_with(b"DXBC") && *digest != [0; 16]) else {
        return stage_id(bytes);
    };
    let key = (digest, bytes.len());
    let find = || NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(id) = find().get(&key) {
        return *id;
    }
    let id = stage_id(bytes);
    find().insert(key, id);
    id
}

/// A graphics plan's stages for the hang report: the first one before the
/// pixel stage, and the pixel stage.
pub(super) fn programs(stages: &[ShaderBytecode<'_>]) -> crate::measure::gpu_trail::Programs {
    let named = |pixel: bool| {
        stages
            .iter()
            .find(|s| matches!(s.stage, crate::pipeline::ShaderStage::Pixel) == pixel)
            .map_or(0, |s| stage_name(s.bytes))
    };
    crate::measure::gpu_trail::Programs { front: named(false), pixel: named(true) }
}

/// `stage:id:len` for every stage; diagnostics builds write each container to
/// `failed-stages/<id>.bin` in the logs folder.
pub(super) fn stage_ids(stages: &[ShaderBytecode<'_>]) -> String {
    let mut out = String::new();
    for stage in stages {
        let id = stage_id(stage.bytes);
        out.push_str(&format!("{:?}:{id:016x}:{} ", stage.stage, stage.bytes.len()));
        #[cfg(feature = "diagnostics")]
        if let Some(dir) = enginehook_host::data_folder::dump_dir(enginehook_host::layout::FAILED_STAGES) {
            let _ = std::fs::write(dir.join(format!("{id:016x}.bin")), stage.bytes);
        }
    }
    out
}

/// Diagnostics builds: stops by name when the device is already removed
/// before a pipeline create, so the create that follows is not blamed.
#[inline]
pub(super) fn removed_before(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device, slot: u64) {
    #[cfg(feature = "diagnostics")]
    if let Err(error) = unsafe { device.GetDeviceRemovedReason() } {
        stop_with(
            "device-removed-before-pipeline",
            &[("slot", Value::Hex(slot)), ("reason", hresult(error.code().0))],
        );
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = (device, slot);
}
