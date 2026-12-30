//! Unit tests of `d3d12_runtime.rs`.

fn core_bytes(major: u32, minor: u32) -> Vec<u8> {
    let mut b = vec![0u8; 40];
    for w in [0xFEEF_04BD_u32, 0x0001_0000, (major << 16) | minor, 2 << 16] {
        b.extend_from_slice(&w.to_le_bytes());
    }
    b.extend_from_slice(&[0u8; 16]);
    b
}

#[test]
fn agility_versions_are_read_from_the_file() {
    assert_eq!(super::agility_version(&core_bytes(1, 620)), Some(620));
    assert_eq!(super::agility_version(&core_bytes(1, 614)), Some(614));
    assert_eq!(super::agility_version(&core_bytes(10, 0)), None);
    assert_eq!(super::agility_version(&[0u8; 64]), None);
    assert_eq!(super::agility_version(&core_bytes(1, 620)[..48]), None);
}

#[cfg(windows)]
#[test]
fn windows_own_runtime_tells_its_version() {
    let system = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap();
    if let Ok(dll) = std::fs::read(system.join("System32").join("D3D12Core.dll")) {
        let v = super::exported_sdk_version(&dll).expect("System32's D3D12Core.dll exports D3D12SDKVersion");
        assert_eq!(super::os_runtime(), v.min(super::AGILITY_SDK));
    }
    assert_eq!(super::exported_sdk_version(&[0u8; 64]), None);
    assert_eq!(super::exported_sdk_version(b"MZ"), None);
}

#[cfg(windows)]
#[test]
fn a_copy_of_windows_own_direct3d_12_is_set_aside_for_system32s() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleFileNameW(module: *mut std::ffi::c_void, name: *mut u16, size: u32) -> u32;
    }
    let pre = super::DLI_NOTE_PRE_LOAD_LIBRARY;
    assert!(super::loads_system32s(pre, b"D3D12.dll", true) && super::loads_system32s(pre, b"d3d12.dll", true));
    assert!(!super::loads_system32s(pre, b"d3d12.dll", false), "nothing beside it, or not Windows' own");
    assert!(!super::loads_system32s(pre, b"dxgi.dll", true) && !super::loads_system32s(pre, b"D3D12Core.dll", true));
    assert!(!super::loads_system32s(0, b"d3d12.dll", true), "dliStartProcessing is not a load");

    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let own = std::fs::read(system.join("d3d12.dll")).unwrap();
    assert_eq!(super::windows_d3d12_version(&own).map(|v| v[0]), Some(10));
    let fixed = |v: [u32; 4]| -> Vec<u8> {
        let mut b = vec![0u8; 40];
        for w in [0xFEEF_04BD_u32, 0x0001_0000, (v[0] << 16) | v[1], (v[2] << 16) | v[3]] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        b.extend_from_slice(&[0u8; 16]);
        b
    };
    let company: Vec<u8> = "Microsoft Corporation".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let windows_10_2004 = [fixed([10, 0, 19041, 423]), company.clone()].concat();
    assert_eq!(super::windows_d3d12_version(&windows_10_2004), Some([10, 0, 19041, 423]));
    assert_eq!(super::windows_d3d12_version(&fixed([10, 0, 19041, 423])), None);
    assert_eq!(super::windows_d3d12_version(&[fixed([2, 13, 0, 0]), company].concat()), None);
    assert_eq!(super::windows_d3d12_version(b"not a dll"), None);

    let module = super::system32_d3d12();
    assert!(!module.is_null());
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let path = String::from_utf16_lossy(&buf[..len]).to_ascii_lowercase();
    assert_eq!(path, system.join("d3d12.dll").to_string_lossy().to_ascii_lowercase());
}
