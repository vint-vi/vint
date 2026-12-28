//! Execute the real product simplifier in isolation against raw vectors.
//! These test shaders never touch title resources or enter a pipeline cache.

use crate::{
    host::{Host, host, root_signature_from_params, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use vint_shader::emit::{self, validator::Validator};
use windows::Win32::Graphics::Direct3D12::*;

#[test]
#[ignore = "requires Windows SDK and D3D12 SM 6.6, no title files"]
fn synthetic_products() -> Result<()> {
    let mut input = Vec::new();
    // Every exponent, both signs, neighboring normal/subnormal encodings
    // and signaling/quiet NaNs. Cross with zero, minimum, rounded and
    // maximum integers in the reciprocal and scale paths.
    for sign in [0, 0x8000_0000] {
        for exponent in 0..256 {
            for mantissa in [0, 1, 0x40_0000, 0x7f_ffff] {
                let x = sign | (exponent << 23) | mantissa;
                for (u, y, flag) in [
                    (0, 0xbf80_0000, 0),
                    (1, 0x7f80_0000, 1),
                    (0x0100_0001, 0x8000_0000, 1),
                    (u32::MAX, 0xffc0_1234, 0),
                ] {
                    input.push([u, x, y, flag]);
                }
            }
        }
    }
    // Cross exceptional values at all four positions. Each chain is
    // y * ((word * last) * x), with the legacy rule at every step.
    let inputs: [u32; 16] = [
        0,
        0x8000_0000,
        1,
        0x8000_0001,
        0x007f_ffff,
        0x0080_0000,
        0x8080_0000,
        0x3f80_0000,
        0xbf80_0000,
        0x3f80_0001,
        0x7f7f_ffff,
        0x7f80_0000,
        0xff80_0000,
        0x7fc0_0042,
        0xffc0_0080,
        0x7f80_0001,
    ];
    for a in inputs {
        for x in inputs {
            for y in inputs {
                input.extend(inputs.map(|z| [a, x, y, z]));
            }
        }
    }
    let mut kernels = emit::products_probe();
    let mut sdk =
        Validator::load(Validator::default_path().as_deref()).map_err(anyhow::Error::msg)?;
    for kernel in &mut kernels {
        sdk.validate(kernel).map_err(anyhow::Error::msg)?;
    }
    let [control, trial, pairs, both, chains, all] = kernels;
    ensure!(
        control != trial && chains != pairs && all != both,
        "identical product probes"
    );
    let h = host().context("D3D12 adapter")?;
    let root = probe_root(h)?;
    let expected = dispatch(h, &root, &control, &input)?;
    let actual = dispatch(h, &root, &trial, &input)?;
    for (name, code) in [
        ("magnitude", pairs),
        ("products and magnitude", both),
        ("chained magnitude", chains),
        ("products and chained magnitude", all),
    ] {
        let result = dispatch(h, &root, &code, &input)?;
        for (lane, (a, b)) in expected.iter().zip(&result).enumerate() {
            ensure!(
                a == b,
                "{name} lane {lane} input {:08x?} {a:08x?} != {b:08x?}",
                input[lane]
            );
        }
    }
    let mut signed = 0;
    let mut invalid = 0;
    let mut chain_witnesses = [false; 4];
    let mut underflow = [[0u32; 2]; 2];
    for ((&[u, x, y, flag], reference), candidate) in input.iter().zip(&expected).zip(&actual) {
        ensure!(
            reference == candidate,
            "products u={u:x} x={x:08x} y={y:08x} flag={flag} {reference:08x?} != {candidate:08x?}"
        );
        // A bitcast round trip verifies raw data, including subnormals.
        ensure!(candidate[7] == x && candidate[14] == u && candidate[15] == flag);
        let sign_product = if flag != 0 { -1.5f32 } else { 1.5f32 };
        ensure!(candidate[10] == sign_product.to_bits());
        if u == 0 {
            ensure!(candidate[0] == 0 && candidate[9] == f32::INFINITY.to_bits());
        }
        if x & 0x7fff_ffff == 0 {
            for j in [1, 2, 4, 5, 11] {
                ensure!(candidate[j] == 0, "expected +0 for word {j} on {x:08x}");
            }
            // The raw product must expose both types of defect that
            // would result from incorrectly dropping the remaining tests.
            signed += usize::from(candidate[6] == 0x8000_0000);
            invalid += usize::from(f32::from_bits(candidate[6]).is_nan());
        }
        // The last row includes an intentionally different unguarded
        // evaluation order. All four exact controls must return +0.
        const ONE: u32 = 0x3f80_0000;
        const MIN: u32 = 0x0080_0000;
        const INF: u32 = 0x7f80_0000;
        let wrong = f32::from_bits(candidate[13]);
        match [u, x, y, flag] {
            [0x8000_0000, ONE, ONE, ONE] => {
                chain_witnesses[0] = candidate[12] == 0 && candidate[13] == 0x8000_0000;
            }
            [0, ONE, ONE, INF] => chain_witnesses[1] = candidate[12] == 0 && wrong.is_nan(),
            [MIN, INF, ONE, MIN] => {
                underflow[0] = [candidate[12], candidate[13]];
                chain_witnesses[2] = candidate[12] == 0 && wrong.is_infinite();
            }
            [MIN, 0x7f7f_ffff, ONE, MIN] => {
                underflow[1] = [candidate[12], candidate[13]];
                chain_witnesses[3] = candidate[12] == 0 && wrong.is_normal();
            }
            _ => {}
        }
    }
    ensure!(
        chain_witnesses == [true; 4],
        "chain witnesses {chain_witnesses:?}, underflow outputs {underflow:08x?}"
    );
    ensure!(
        signed > 0 && invalid > 0,
        "negative controls did not discriminate"
    );
    println!(
        "{} product vectors matched all 16 words for five variants with four chain witnesses, {signed} signed zeros and {invalid} invalid raw products witnessed",
        input.len()
    );
    Ok(())
}

fn probe_root(h: &Host) -> windows::core::Result<ID3D12RootSignature> {
    let descriptor = |kind, slot| D3D12_ROOT_PARAMETER {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR {
                ShaderRegister: slot,
                RegisterSpace: emit::ROOT_CBV_SPACE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    root_signature_from_params(
        &h.device,
        &[
            descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
        ],
    )
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn synthetic_ray_classes() -> Result<()> {
    let control = include_bytes!(concat!(env!("OUT_DIR"), "/ray_class_control.dxil"));
    let fast = include_bytes!(concat!(env!("OUT_DIR"), "/ray_class_trial.dxil"));
    let wrong = include_bytes!(concat!(env!("OUT_DIR"), "/ray_class_negative.dxil"));
    ensure!(
        control.as_slice() != fast.as_slice(),
        "identical class kernels"
    );
    let mut rows = Vec::new();
    for sign in [0u32, 0x8000_0000] {
        for exponent in 0..256 {
            let base = sign | (exponent << 23);
            for i in 0u32..144 {
                // Both ends of the mantissa range, signaling and quiet NaNs,
                // and varied payloads. No CPU float conversion of input bits.
                let bits = i.wrapping_mul(0x9e37_79b9) & 0x003f_ffff;
                rows.push([
                    base,
                    base | bits | 1,
                    base | 0x0040_0000 | bits,
                    base | 0x007f_ffff,
                ]);
            }
        }
    }
    let h = host().context("D3D12 adapter")?;
    let root = probe_root(h)?;
    let reference = dispatch(h, &root, control, &rows)?;
    let trial = dispatch(h, &root, fast, &rows)?;
    let negative = dispatch(h, &root, wrong, &rows)?;
    let mut witnesses = [false; 4];
    for (lane, (before, after)) in reference.iter().zip(&trial).enumerate() {
        ensure!(
            before == after,
            "class lane {lane} {before:08x?} != {after:08x?}"
        );
        for ((words, bad), &raw) in after
            .chunks_exact(4)
            .zip(negative[lane].chunks_exact(4))
            .zip(&rows[lane])
        {
            let special = ((raw >> 23) & 255) == 255;
            let fraction = raw & 0x007f_ffff;
            let nan = u32::from(special && fraction != 0);
            let inf = u32::from(special && fraction == 0);
            ensure!(
                words == [raw, nan, inf, nan + inf * 2],
                "ray class {raw:08x} -> {words:08x?}"
            );
            witnesses[0] |= raw == 0xff80_0000 && bad[2] != inf;
            witnesses[1] |= raw == 0x7f80_0001 && bad[1] != nan;
            witnesses[2] |= raw == 0x8000_0000 && bad[1] != nan;
            witnesses[3] |= raw == 0x8000_0001 && bad[1] != nan;
        }
    }
    ensure!(witnesses == [true; 4], "class witnesses {witnesses:?}");
    println!("{} ray class masks and raw words matched", rows.len() * 4);
    Ok(())
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    code: &[u8],
    input: &[[u32; 4]],
) -> Result<Vec<[u32; 16]>> {
    ensure!(input.len() == 8192 + 16usize.pow(4));
    let pso = super::companion(&h.device, root, code, "products probe").context("probe PSO")?;
    let src = std::mem::size_of_val(input) as u64;
    let size = input.len() as u64 * 64;
    let (upload, mapped) = h.upload_buffer(Pool::Upload, src).context("upload")?;
    let output = h.uav_buffer(Pool::Bind, size).context("output UAV")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, size)
        .context("readback")?;
    let list = h.new_list()?;
    let cmd = &list.list;
    // SAFETY: Each thread reads a private 16-byte row and writes
    // a private 64-byte row. Keep all resources alive through
    // synchronous execution and copy only the allocated readback extent.
    unsafe {
        mapped
            .cast::<[u32; 4]>()
            .copy_from_nonoverlapping(input.as_ptr(), input.len());
        upload.Unmap(0, None);
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        cmd.ResourceBarrier(&[transition(&output, D3D12_RESOURCE_STATE_COMMON, write)]);
        cmd.SetComputeRootSignature(root);
        cmd.SetPipelineState(&pso);
        cmd.SetComputeRootShaderResourceView(0, upload.GetGPUVirtualAddress());
        cmd.SetComputeRootUnorderedAccessView(1, output.GetGPUVirtualAddress());
        cmd.Dispatch(input.len() as u32 / 64, 1, 1);
        cmd.ResourceBarrier(&[transition(&output, write, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        cmd.CopyBufferRegion(&back, 0, &output, 0, size);
        list.close();
        h.execute(&[&list]);
        h.device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let result = std::slice::from_raw_parts(ptr.cast::<[u32; 16]>(), input.len()).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}
