// VINT, 2026-12-30. Stage verified generation and denoising providers.
//! The Microsoft and AMD libraries EngineHook is built with: the one list of
//! their versions and hashes, and the download of what `vendor/` lacks.
//!
//! Only this crate's build script downloads. It hands the list of files that
//! belong beside `enginehook.exe` to the app's build script, which cargo runs
//! after it. `vendor/` is outside `target/`, so `cargo clean` leaves it.
//!
//! No crate is needed for this: `curl` downloads, and the system's own tools
//! unpack and hash (Windows: `tar`, `certutil`; Linux: `unzip`, `sha256sum`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One download: a zip archive and the files taken from it.
pub struct Library {
    pub name: &'static str,
    pub licence: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    /// The cargo feature that needs it; `None`: every build.
    pub feature: Option<&'static str>,
    /// Its folder in `vendor/`.
    pub folder: &'static str,
    pub files: &'static [File],
}

pub struct File {
    /// The path in the archive. A `*` at the end stands for any ending.
    pub member: &'static str,
    /// The path in the library's folder.
    pub path: &'static str,
    pub sha256: &'static str,
    /// The path beside `enginehook.exe`; `None`: only the build uses it.
    pub beside: Option<&'static str>,
}

const fn file(member: &'static str, path: &'static str, sha256: &'static str, beside: Option<&'static str>) -> File {
    File { member, path, sha256, beside }
}

pub const LIBRARIES: &[Library] = &[
    // The Direct3D 12 runtime (`AGILITY_SDK` in the app's main.rs).
    Library {
        name: "Microsoft.Direct3D.D3D12 1.621.0",
        licence: "Microsoft Software License Terms, https://www.nuget.org/packages/Microsoft.Direct3D.D3D12/1.621.0/License",
        url: "https://www.nuget.org/api/v2/package/Microsoft.Direct3D.D3D12/1.621.0",
        sha256: "560fb6b1904812529fb505a71840674ec1f34bbe48fba47729170370cdaf0141",
        feature: None,
        folder: "agility-sdk",
        files: &[
            file("build/native/bin/x64/D3D12Core.dll", "pkg/build/native/bin/x64/D3D12Core.dll", "156098a8827828f378fc62d1a148b44cd062429e7dec14f109540f7b5b2048df", Some("D3D12/D3D12Core.dll")),
            file("build/native/bin/x64/d3d12SDKLayers.dll", "pkg/build/native/bin/x64/d3d12SDKLayers.dll", "c88965578df1e99c12beb178c77aee0c0359c85f0f50e506cb08afe12ec10cdd", Some("D3D12/d3d12SDKLayers.dll")),
            file("LICENSE.txt", "pkg/LICENSE.txt", "c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af", Some("licenses/D3D12/LICENSE.txt")),
        ],
    },
    // Reads the converted game data, and its GDeflate codec.
    Library {
        name: "Microsoft.Direct3D.DirectStorage 1.4.0",
        licence: "Microsoft Software License Terms, https://www.nuget.org/packages/Microsoft.Direct3D.DirectStorage/1.4.0/License",
        url: "https://www.nuget.org/api/v2/package/Microsoft.Direct3D.DirectStorage/1.4.0",
        sha256: "0838e7f71b14acfbd1ac7ecc5e943f6c95e4f4e679e8a67f8ff6e7c102414321",
        feature: None,
        folder: "directstorage",
        files: &[
            file("native/bin/x64/dstorage.dll", "pkg/native/bin/x64/dstorage.dll", "7f8d110fff4aaba15ba50135daf0584faa098942dc24f5853abfc66bd617e19d", Some("dstorage.dll")),
            file("native/bin/x64/dstoragecore.dll", "pkg/native/bin/x64/dstoragecore.dll", "7a5d3c9b5dee9ac9ac10af6761f5bb46b498f57c45b87bfa50aaf95210490cd8", Some("dstoragecore.dll")),
            file("LICENSE.txt", "pkg/LICENSE.txt", "bb689acff3c600d66216dab91dfcec34016cb0b7dffd7a19bd8b761df7932803", Some("licenses/DirectStorage/LICENSE.txt")),
            file("NOTICES.txt", "pkg/NOTICES.txt", "f4fa68f4ac01bc7ec29c589fb819225f0c360f710ee53d6066c356f2b18cdd90", Some("licenses/DirectStorage/NOTICES.txt")),
        ],
    },
    // The shader compiler. Only the build uses it.
    Library {
        name: "Microsoft.Direct3D.DXC 1.10.2611.19",
        licence: "Microsoft Software License Terms, LLVM and MIT licences, https://www.nuget.org/packages/Microsoft.Direct3D.DXC/1.10.2611.19/License",
        url: "https://www.nuget.org/api/v2/package/Microsoft.Direct3D.DXC/1.10.2611.19",
        sha256: "df55c8830e00dbda9b43331bc9fded0c48f9429f5ca1a5349d8b5aac4bb22a9d",
        feature: None,
        folder: "dxc",
        files: &[
            file("build/native/bin/x64/dxc.exe", "pkg/build/native/bin/x64/dxc.exe", "b72f208e5df4d40c7eb52a241942f49f88dccc377af6701b4b575f80a8b1cc0c", None),
            file("build/native/bin/x64/dxcompiler.dll", "pkg/build/native/bin/x64/dxcompiler.dll", "518cca724267f5d89e1ab5610b70cdcb29311ed65bb9f20ce956f451e7245238", None),
            file("build/native/bin/x64/dxil.dll", "pkg/build/native/bin/x64/dxil.dll", "5f85c590a2580c261c8969d1667b8ffeb9bd4bb4e983e067ec880ae4e7039b85", None),
            file("LICENSE-MS.txt", "pkg/LICENSE-MS.txt", "734f72f239fe7b07b4c7203f294c1a7ce27095687278bab7e56d630d7c672963", None),
            file("LICENSE-LLVM.txt", "pkg/LICENSE-LLVM.txt", "729615317e28dd03907e46f0fc3b5e88f7853cee61d1a1471d2749335516b46f", None),
            file("LICENCE-MIT.txt", "pkg/LICENCE-MIT.txt", "903df5512f7d02609fed0c780a9b704f5a3eeb6e4d84ebe42a29845c81899a3c", None),
        ],
    },
    // The FSR 4 upscaler.
    Library {
        name: "AMD FidelityFX SDK 2.4.0 (250 MB)",
        licence: "AMD FidelityFX SDK licence, https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/v2.4.0/Kits/FidelityFX/docs/license.md",
        url: "https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/archive/refs/tags/v2.4.0.zip",
        sha256: "27120e3bbe0d0b30213825ad40f19077563f04f04572e252109a392d5fb522cb",
        feature: None,
        folder: "fidelityfx-sdk-2.4.0",
        files: &[
            file("FidelityFX-SDK-2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_loader_dx12.dll", "Kits/FidelityFX/signedbin/amd_fidelityfx_loader_dx12.dll", "e2191d3c0828be45eb8affd4e3ec0378f2293adc345b772a7170edcf3b021ecb", Some("amd_fidelityfx_loader_dx12.dll")),
            file("FidelityFX-SDK-2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_upscaler_dx12.dll", "Kits/FidelityFX/signedbin/amd_fidelityfx_upscaler_dx12.dll", "aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace", Some("amd_fidelityfx_upscaler_dx12.dll")),
            file("FidelityFX-SDK-2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_framegeneration_dx12.dll", "Kits/FidelityFX/signedbin/amd_fidelityfx_framegeneration_dx12.dll", "e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6", Some("amd_fidelityfx_framegeneration_dx12.dll")),
            file("FidelityFX-SDK-2.4.0/Kits/FidelityFX/signedbin/amd_fidelityfx_denoiser_dx12.dll", "Kits/FidelityFX/signedbin/amd_fidelityfx_denoiser_dx12.dll", "4ca5182d5c8a855441e0c82673716e4776f9afcfadfdb4225d2fc6113b0f853c", Some("amd_fidelityfx_denoiser_dx12.dll")),
            file("FidelityFX-SDK-2.4.0/Kits/FidelityFX/docs/3rdpartynotice.md", "Kits/FidelityFX/docs/3rdpartynotice.md", "3b69b1a1011622557a81b55a9a211dd797d01b8160924a5ec51b4c3432d33a4f", Some("licenses/FidelityFX/3rdpartynotice.md")),
            file("FidelityFX-SDK-2.4.0/Kits/FidelityFX/docs/license.md", "Kits/FidelityFX/docs/license.md", "32357259b965d6a8001e9e508ba60eda6034027c5923a7d226ffbaff813c2bfb", Some("licenses/FidelityFX/license.md")),
        ],
    },
    // The device of the `amd` flavour is created through it.
    Library {
        name: "AMD GPU Services (AGS) 6.3.1",
        licence: "MIT licence, https://github.com/GPUOpen-LibrariesAndSDKs/AGS_SDK/tree/v6.3.1",
        url: "https://github.com/GPUOpen-LibrariesAndSDKs/AGS_SDK/archive/refs/tags/v6.3.1.zip",
        sha256: "46d5390997144516a919f63925c4584e2160305e81ee6fb3007149b7926daa75",
        feature: Some("amd"),
        folder: "ags-sdk-6.3.1",
        files: &[
            file("AGS_SDK-6.3.1/ags_lib/lib/amd_ags_x64.dll", "amd_ags_x64.dll", "482b241ea855fdd59aaa7687c385ce4165b5340857e6a0e6d15ba27ecb65ee70", Some("amd_ags_x64.dll")),
            file("AGS_SDK-6.3.1/LICENSE*", "LICENSE.txt", "23a6e8fc35de67d8c703134a6539736317438a5d9f90ab9ca9d04236ebf6ac81", Some("licenses/AGS/LICENSE.txt")),
        ],
    },
];

/// Makes `library` whole in `vendor`: nothing to do when every file is there
/// with the right hash, else a download. `Ok(true)`: it was downloaded.
pub fn provide(library: &Library, vendor: &Path) -> Result<bool, String> {
    // Cargo offline mode alone cannot stop an external downloader.
    let offline = std::env::var("CARGO_NET_OFFLINE").as_deref() == Ok("true");
    provide_with_policy(library, vendor, offline)
}

pub(super) fn provide_with_policy(library: &Library, vendor: &Path, offline: bool) -> Result<bool, String> {
    let right = |file: &File| {
        let path = vendor.join(library.folder).join(file.path);
        Ok::<_, String>(path.is_file() && sha256(&path)? == file.sha256)
    };
    if all(library.files, right)? {
        return Ok(false);
    }
    if offline {
        return Err(format!("offline build needs verified {} files in {}", library.name, vendor.join(library.folder).display()));
    }
    // One cargo at a time: checkouts can share a vendor folder.
    let work = vendor.join("download").join(library.folder);
    fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let lock = fs::File::create(vendor.join("download/lock")).map_err(|e| format!("{}: {e}", vendor.display()))?;
    lock.lock().map_err(|e| format!("{}: {e}", vendor.display()))?;
    if all(library.files, right)? {
        return Ok(false); // another cargo did it meanwhile
    }

    println!("cargo::warning=downloading {} into vendor/. Its licence: {}", library.name, library.licence);
    download(library, &work)?;
    unpack(library, &work)?;
    for file in library.files {
        let from = unpacked(&work, file.member)?;
        if sha256(&from)? != file.sha256 {
            return Err(format!("{}: {} is not the file expected in the archive: please report this", library.name, file.member));
        }
        place(&from, &vendor.join(library.folder).join(file.path))?;
    }
    fs::remove_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    Ok(true)
}

fn all(files: &[File], right: impl Fn(&File) -> Result<bool, String>) -> Result<bool, String> {
    for file in files {
        if !right(file)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Fetches the archive to `<work>/archive.zip`. An interrupted download goes
/// on from where it stopped; a wrong hash deletes it.
fn download(library: &Library, work: &Path) -> Result<(), String> {
    let archive = work.join("archive.zip");
    if archive.is_file() && sha256(&archive)? == library.sha256 {
        return Ok(());
    }
    let begun = archive.is_file();
    let curl = || {
        let mut command = tool("curl");
        // Local fixtures must never use an inherited proxy or follow a redirect.
        #[cfg(test)]
        command.args(["--disable", "--noproxy", "*", "--max-redirs", "0"]);
        command
            .current_dir(work)
            .args(["--fail", "--location", "--proto-redir", "=https", "--silent", "--show-error"])
            .args(["--connect-timeout", "30", "--speed-limit", "1000", "--speed-time", "60"])
            .args(["--continue-at", "-", "--output", "archive.zip", library.url])
            .output()
            .map_err(|e| format!("cannot run `curl`, which the build downloads with: {e}. Install it and build again"))
    };
    let mut output = curl()?;
    // The server cannot go on from the middle (22, 33, 36): from the start.
    if begun && matches!(output.status.code(), Some(22 | 33 | 36)) {
        fs::remove_file(&archive).map_err(|e| format!("{}: {e}", archive.display()))?;
        output = curl()?;
    }
    if !output.status.success() {
        return Err(format!(
            "{}: the download stopped. Check the connection and build again: it goes on from there. {}",
            library.name,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    if sha256(&archive)? != library.sha256 {
        let _ = fs::remove_file(&archive);
        return Err(format!(
            "{}: the file from {} does not have the expected SHA-256 {}. It was deleted and nothing of it is used. \
             Build again; if this repeats, please report it",
            library.name, library.url, library.sha256
        ));
    }
    Ok(())
}

fn unpack(library: &Library, work: &Path) -> Result<(), String> {
    let mut unzip = if cfg!(windows) { tool("tar") } else { tool("unzip") };
    unzip.current_dir(work).args(if cfg!(windows) { ["-xf", "archive.zip"] } else { ["-qo", "archive.zip"] });
    run(unzip.args(library.files.iter().map(|file| file.member))).map(drop)
}

/// Where `member` was unpacked to.
fn unpacked(work: &Path, member: &str) -> Result<PathBuf, String> {
    let path = work.join(member);
    let Some((folder, start)) = member.strip_suffix('*').and_then(|start| start.rsplit_once('/')) else { return Ok(path) };
    let mut entries = work.join(folder).read_dir().map_err(|e| format!("{member}: {e}"))?.flatten();
    entries.find(|entry| entry.file_name().to_string_lossy().starts_with(start)).map(|entry| entry.path()).ok_or(format!("{member}: not in the archive"))
}

/// Moves `from` to `to`, whole or not at all. The date is an old one: cargo
/// runs a build script again when a file is newer than its last run.
fn place(from: &Path, to: &Path) -> Result<(), String> {
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    fs::create_dir_all(to.parent().expect("a folder"))
        .and_then(|()| fs::File::options().write(true).open(from)?.set_modified(old))
        .and_then(|()| fs::rename(from, to))
        .map_err(|e| format!("{}: {e}", to.display()))
}

pub fn sha256(path: &Path) -> Result<String, String> {
    let mut hash = if cfg!(windows) { tool("certutil") } else { tool("sha256sum") };
    if cfg!(windows) {
        hash.arg("-hashfile").arg(path).arg("SHA256");
    } else {
        hash.arg(path);
    }
    let said = run(&mut hash)?;
    // The tools' other words depend on the system's language.
    let hash = said.split_whitespace().find(|word| word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit()));
    hash.map(str::to_lowercase).ok_or_else(|| format!("{}: no SHA-256 in: {said}", path.display()))
}

/// A tool of the system. On Windows the one in System32: Git Bash puts
/// another `tar` first, which cannot read a zip archive.
pub fn tool(name: &str) -> Command {
    match std::env::var_os("SystemRoot") {
        Some(root) if cfg!(windows) => Command::new(Path::new(&root).join("System32").join(name).with_extension("exe")),
        _ => Command::new(name),
    }
}

/// Runs `command` and returns what it printed.
fn run(command: &mut Command) -> Result<String, String> {
    let name = Path::new(command.get_program()).display().to_string();
    let output = command.output().map_err(|e| format!("cannot run `{name}`, which the build needs: {e}. Install it and build again"))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if !output.status.success() {
        return Err(format!("`{name}`: {} {}", output.status, text(&output.stderr)));
    }
    Ok(text(&output.stdout))
}
