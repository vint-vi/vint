//! Offscreen differential DXR experiment for the two far inside tests.
//! No title input, driver cache entry or replacement folder is modified.
#[path = "../../dxc.rs"]
mod dxc;
mod id_probe;
mod ids;
mod scene;
mod source;

use crate::{
    host::{Host, host, root_signature_from_params, transition},
    hostmem::Pool,
    native_pass::companion,
};
use anyhow::{Context, Result, ensure};
use scene::{Scene, upload};
use source::Variant;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use windows::Win32::Graphics::Direct3D12::*;

type Input = [u32; 16];
type Row = [u32; 48];

fn compile(dir: &Path, name: &str, text: &str) -> Result<Vec<u8>> {
    let file = dir.join(format!("{name}.hlsl"));
    let path = dir.join(format!("{name}.dxil"));
    fs::write(&file, text)?;
    let result = Command::new(dxc::dxc())
        .current_dir(dir)
        .args([
            "-nologo",
            "-T",
            "cs_6_6",
            "-E",
            "main",
            "-HV",
            "2021",
            "-O3",
            "-Qstrip_reflect",
        ])
        .arg(&file)
        .arg("-Fo")
        .arg(&path)
        .arg("-Fc")
        .arg(dir.join(format!("{name}.txt")))
        .output()?;
    ensure!(
        result.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(fs::read(path)?)
}

fn directory() -> Result<PathBuf> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_RAY_ROUTES_DIR").context("fresh private VINT_RAY_ROUTES_DIR")?,
    );
    ensure!(dir.is_absolute());
    vint_core::ensure_outside_repo(&dir)?;
    fs::create_dir(&dir)?;
    Ok(dir)
}

#[test]
#[ignore = "requires Windows SDK and fresh private VINT_RAY_ROUTES_DIR"]
fn offline_ray_routes() -> Result<()> {
    let dir = directory()?;
    let original = source::control();
    let joined = source::merge(&original)?;
    let a = compile(&dir, "control", &original)?;
    let b = compile(&dir, "joined", &joined)?;
    ensure!(
        blake3::hash(&a).to_hex().as_str()
            == "0394d251aa003995f12341a365116eb005250d22e4504a878080e9a09e58f088",
        "unexpected source/compiler control"
    );
    let ca = super::Container::parse(&a).context("control DXIL")?;
    let cb = super::Container::parse(&b).context("joined DXIL")?;
    ensure!(a != b);
    for tag in [
        super::FourCC::PSV0,
        super::FourCC::SFI0,
        super::FourCC::ISG1,
        super::FourCC::OSG1,
    ] {
        ensure!(
            ca.part(tag).context("control part")?.data == cb.part(tag).context("joined part")?.data
        );
    }
    println!(
        "{} control {} B, joined {} B hash {}",
        source::ID,
        a.len(),
        b.len(),
        blake3::hash(&b)
    );
    Ok(())
}

fn rows() -> Vec<Input> {
    let mut input = Vec::with_capacity(32768);
    for wave in 0..1024u32 {
        let mask = wave & 255;
        let phase = wave >> 8;
        for lane in 0..32u32 {
            let mut flags = (lane + (wave >> 4)) & 15;
            if phase == 3 && (lane + wave).is_multiple_of(7) {
                flags |= 16;
            }
            let cap = [0, 1, 2, 3, 4, 6, 7, 65535][((wave / 3 + lane / 16 + phase) & 7) as usize];
            let column = match phase {
                0 => (wave + lane / 16) % 3,
                1 => (lane / 8 + wave) & 3,
                2 => (wave + 2) % 3,
                _ => (wave + lane * 3) & 3,
            };
            let reverse = (lane ^ wave ^ phase) & 1 != 0;
            let mut row = [0; 16];
            row[0] = flags;
            row[1] = cap;
            row[2] = (1.0 + ((lane + wave) % 6) as f32).to_bits();
            row[3] = (lane + phase) & 3;
            row[4] = ((mask * 8 + column * 2) as f32).to_bits();
            row[5] = (lane & 1) << 31;
            row[6] = if reverse { 7f32.to_bits() } else { 0 };
            row[7] = mask;
            row[8] = ((lane >> 1) & 1) << 31;
            row[10] = if reverse {
                (-1f32).to_bits()
            } else {
                1f32.to_bits()
            };
            row[11] = column;
            row[12..].copy_from_slice(&[0x8a00 + lane, 0x7300 + lane, 0, wave & 1]);
            if phase == 2 {
                let axis = [4, 5, 6, 8, 9, 10][((wave + lane) % 6) as usize];
                row[axis] = if (wave / 6 + lane) & 1 == 0 {
                    0x7f80_0001
                } else {
                    0xffc0_0123
                };
            }
            input.push(row);
        }
    }
    input
}

fn root(host: &Host) -> windows::core::Result<ID3D12RootSignature> {
    let param = |kind, slot| D3D12_ROOT_PARAMETER {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR {
                ShaderRegister: slot,
                RegisterSpace: 1,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    root_signature_from_params(
        &host.device,
        &[
            param(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            param(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
            param(D3D12_ROOT_PARAMETER_TYPE_SRV, 250),
            param(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        ],
    )
}

fn dispatch(
    host: &Host,
    scene: &Scene,
    root: &ID3D12RootSignature,
    code: &[u8],
    data: &[Input],
) -> Result<Vec<Row>> {
    ensure!(data.len() == 32768);
    let pso = companion(&host.device, root, code, "ray route replay").context("probe PSO")?;
    let lanes = upload(host, data)?;
    let mut words = [0u32; 256];
    words[76 / 4] = 37;
    words[460 / 4] = 0.25f32.to_bits();
    words[492 / 4] = 1.5f32.to_bits();
    for i in 0..4 {
        words[(512 + i * 116) / 4] = if i % 2 == 0 { 11 } else { u32::MAX };
    }
    let params = upload(host, &[words])?;
    let size = (data.len() * std::mem::size_of::<Row>()) as u64;
    let output = host.uav_buffer(Pool::Bind, size).context("route UAV")?;
    let back = host
        .read_back_buffer(Pool::ReadBack, size)
        .context("route readback")?;
    let list = host.new_list()?;
    let cmd = &list.list;
    // SAFETY: every lane owns 16 input dwords and 48 output dwords.
    // Material indices are 0..3 and fit the 256-word parameter buffer.
    // All references, including the BLAS, live through synchronous completion.
    unsafe {
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        cmd.ResourceBarrier(&[transition(&output, D3D12_RESOURCE_STATE_COMMON, write)]);
        cmd.SetComputeRootSignature(root);
        cmd.SetPipelineState(&pso);
        cmd.SetComputeRootShaderResourceView(0, lanes.GetGPUVirtualAddress());
        cmd.SetComputeRootShaderResourceView(1, params.GetGPUVirtualAddress());
        cmd.SetComputeRootShaderResourceView(2, scene.top.GetGPUVirtualAddress());
        cmd.SetComputeRootUnorderedAccessView(3, output.GetGPUVirtualAddress());
        cmd.Dispatch((data.len() / 32) as u32, 1, 1);
        cmd.ResourceBarrier(&[transition(&output, write, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        cmd.CopyBufferRegion(&back, 0, &output, 0, size);
        list.close();
        host.execute(&[&list]);
        host.device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let rows = std::slice::from_raw_parts(ptr.cast::<Row>(), data.len()).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(rows)
    }
}

fn check(data: &[Input], outputs: &[Row]) -> Result<()> {
    let mut witnesses = [[false; 6]; 2];
    let mut masks = [false; 256];
    let mut mixed = 0;
    let mut sites = 0;
    let mut total = 0u32;
    for (i, (input, row)) in data.iter().zip(outputs).enumerate() {
        let f = input[0];
        let enabled = f & 16 == 0;
        let site = match (enabled, f & 3 != 0, f & 4 == 0, f & 8 == 0) {
            (true, true, true, _) => 4u32,
            (true, false, true, true) => 5,
            _ => 0,
        };
        let nan = [4, 5, 6, 8, 9, 10]
            .into_iter()
            .any(|k| f32::from_bits(input[k]).is_nan());
        let issued = site != 0 && !nan;
        let n = row[2] as usize;
        ensure!(
            row[0] == u32::from(site != 0)
                && row[1] == u32::from(issued)
                && row[3] == u32::from(enabled),
            "route row {i}: {row:x?}"
        );
        let visible = issued && input[7] != 0 && input[11] != 3;
        ensure!(n <= 6 && (n > 0) == visible, "visibility row {i}: {row:x?}");
        if site != 0 {
            ensure!(row[4] & 255 == site, "wrong branch at {i}");
            let mut nearest = 10000f32;
            let mut committed = None;
            let mut capped = false;
            let mut seen = [false; 6];
            for (k, event) in row[16..].chunks_exact(4).take(n).enumerate() {
                ensure!(event[0] == 0x1000 + input[7] && event[1] / 6 == input[11]);
                let primitive = (event[1] % 6) as usize;
                ensure!(!seen[primitive], "duplicate candidate {event:?}");
                seen[primitive] = true;
                capped = input[1] <= k as u32 + 1;
                if capped {
                    ensure!(k + 1 == n);
                    break;
                }
                let t = f32::from_bits(event[2]);
                ensure!(t > 0.0 && t < 7.0);
                if event[3] != 0 {
                    nearest = nearest.min(t);
                } else {
                    committed = Some(event[2]);
                }
            }
            ensure!(
                row[4] >> 8 == u32::from(committed.is_some())
                    && row[5] == u32::from(capped)
                    && row[6] == committed.unwrap_or(0)
                    && row[7] == nearest.to_bits(),
                "candidate state at {i}: {row:x?}"
            );
            let branch = (site - 4) as usize;
            let w = &mut witnesses[branch];
            w[0] |= nan;
            w[1] |= issued && n == 0;
            w[2] |= committed.is_some();
            w[3] |= capped;
            w[4] |= n == 6 && !capped && committed.is_none();
            w[5] |= committed.is_some() && nearest < 10000.0;
            if issued {
                masks[input[7] as usize] = true;
                sites |= 1 << branch;
                total += 1;
            }
        }
        if i % 32 == 31 {
            mixed += usize::from(sites == 3);
            sites = 0;
        }
    }
    ensure!(
        witnesses == [[true; 6]; 2],
        "insufficient ray coverage {witnesses:?}"
    );
    ensure!(masks.iter().all(|&v| v) && mixed != 0);
    println!(
        "{} rows, {total} rays on 256 masks, {mixed} waves with both sites",
        data.len()
    );
    Ok(())
}

#[test]
#[ignore = "requires Windows SDK, DXR 1.1 and fresh private VINT_RAY_ROUTES_DIR"]
fn synthetic_ray_routes() -> Result<()> {
    let dir = directory()?;
    let host = host().context("D3D12 host")?;
    let scene = Scene::new(host)?;
    let root = root(host)?;
    let data = rows();
    let run = |v| {
        let code = compile(&dir, &format!("probe_{v:?}"), &source::probe(v)?)?;
        dispatch(host, &scene, &root, &code, &data)
    };
    let reference = run(Variant::Original)?;
    check(&data, &reference)?;
    let result = run(Variant::Joined)?;
    for (i, (a, b)) in reference.iter().zip(&result).enumerate() {
        ensure!(a == b, "ray route row {i}: {a:08x?} != {b:08x?}");
    }
    for v in [Variant::MissingSite, Variant::LateCap] {
        let wrong = run(v)?;
        let differences = reference.iter().zip(&wrong).filter(|(a, b)| a != b).count();
        ensure!(differences > 0, "{v:?} did not discriminate");
        println!("{v:?}: {differences} differing rows");
    }
    Ok(())
}
