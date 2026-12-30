//! The PC's parts by name, as the panel shows them: the card, the processor,
//! and the kind of disk the game is on. Asked once a run, on the panel's worker.

use std::arch::x86_64::__cpuid;
use std::ffi::c_void;

use windows::Win32::Storage::FileSystem::{
    BusTypeNvme, BusTypeUsb, CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetVolumeNameForVolumeMountPointW, GetVolumePathNameW, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_ADAPTER_DESCRIPTOR,
    STORAGE_PROPERTY_ID, STORAGE_PROPERTY_QUERY, StorageAdapterProperty, StorageDeviceSeekPenaltyProperty,
};
use windows::core::{Owned, PCWSTR};

/// Names; empty where the system does not say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parts {
    pub gpu: String,
    pub cpu: String,
    pub disk: &'static str,
}

/// The parts of this PC, for a game in `folder` (no NUL at its end).
pub fn read(card: Option<String>, folder: &[u16]) -> Parts {
    Parts {
        gpu: card.as_deref().map(short).unwrap_or_default(),
        cpu: short(&processor()),
        disk: disk(folder).unwrap_or_default(),
    }
}

/// The name the processor gives itself.
fn processor() -> String {
    const NAME: u32 = 0x8000_0002;
    if __cpuid(0x8000_0000).eax < NAME + 2 {
        return String::new();
    }
    let bytes: Vec<u8> = (NAME..NAME + 3)
        .flat_map(|leaf| {
            let r = __cpuid(leaf);
            [r.eax, r.ebx, r.ecx, r.edx]
        })
        .flat_map(u32::to_le_bytes)
        .take_while(|&b| b != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A maker's name without its marks, its clock and what every part of its kind is called.
pub fn short(name: &str) -> String {
    let name = name.replace("(R)", " ").replace("(TM)", " ").replace("(tm)", " ");
    let name = name.split('@').next().unwrap_or_default();
    let name = [" with ", " w/ "].into_iter().fold(name, |name, graphics| name.split(graphics).next().unwrap_or_default());
    let common = |word: &str| matches!(word, "CPU" | "Processor") || word.ends_with("-Core");
    name.split_whitespace().filter(|word| !common(word)).collect::<Vec<_>>().join(" ")
}

/// The kind of disk from the bus it is on and whether it has to move a head.
pub fn kind(bus: Option<i32>, seeks: Option<bool>) -> Option<&'static str> {
    match (bus, seeks) {
        (Some(bus), _) if bus == BusTypeNvme.0 => Some("NVMe SSD"),
        (Some(bus), Some(false)) if bus == BusTypeUsb.0 => Some("USB SSD"),
        (Some(bus), Some(true)) if bus == BusTypeUsb.0 => Some("USB HDD"),
        (Some(bus), None) if bus == BusTypeUsb.0 => Some("USB disk"),
        (_, Some(false)) => Some("SSD"),
        (_, Some(true)) => Some("HDD"),
        (_, None) => None,
    }
}

/// The kind of disk `folder` is on. The volume is opened with no access, which
/// needs no rights and touches no file.
fn disk(folder: &[u16]) -> Option<&'static str> {
    let folder: Vec<u16> = folder.iter().copied().chain([0]).collect();
    let mut mount = vec![0u16; folder.len().max(260) + 1];
    let mut volume = [0u16; 64];
    // SAFETY: strings that end with NUL and live out buffers, each with its length.
    unsafe {
        GetVolumePathNameW(PCWSTR(folder.as_ptr()), &mut mount).ok()?;
        GetVolumeNameForVolumeMountPointW(PCWSTR(mount.as_ptr()), &mut volume).ok()?;
    }
    // `\\?\Volume{..}\` is the volume's root folder; without the last stroke, the volume.
    let end = volume.iter().position(|&u| u == 0)?;
    volume[end.checked_sub(1)?] = 0;
    // SAFETY: a string that ends with NUL; the handle is closed by its owner.
    let volume = unsafe {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let open = CreateFileW(PCWSTR(volume.as_ptr()), 0, share, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None);
        Owned::new(open.ok()?)
    };
    // SAFETY: each property answers with the descriptor named beside it, plain numbers all.
    let (adapter, seek) = unsafe {
        (
            ask::<STORAGE_ADAPTER_DESCRIPTOR>(&volume, StorageAdapterProperty),
            ask::<DEVICE_SEEK_PENALTY_DESCRIPTOR>(&volume, StorageDeviceSeekPenaltyProperty),
        )
    };
    kind(adapter.map(|a| i32::from(a.BusType)), seek.map(|s| s.IncursSeekPenalty != 0))
}

/// What the volume's disk answers for `property`, if it answers all of it.
///
/// # Safety
/// `T` is the property's descriptor, valid for any bytes.
unsafe fn ask<T: Default>(volume: &windows::Win32::Foundation::HANDLE, property: STORAGE_PROPERTY_ID) -> Option<T> {
    let query = STORAGE_PROPERTY_QUERY { PropertyId: property, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
    let mut out = T::default();
    let mut wrote = 0u32;
    let size = size_of::<T>() as u32;
    // SAFETY: a live handle, a complete query and a live out value of `size` bytes.
    unsafe {
        DeviceIoControl(
            *volume,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast::<c_void>()),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some((&raw mut out).cast::<c_void>()),
            size,
            Some(&mut wrote),
            None,
        )
    }
    .ok()?;
    (wrote >= size).then_some(out)
}
