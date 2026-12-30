use super::*;

#[test]
fn instance_descriptor_packs_the_plan_fields() {
    let mut plan = instance();
    plan.instance_id = 0x12_3456;
    plan.instance_mask = 0xAB;
    plan.contribution_to_hit_group_index = 0xAB_CDEF;
    plan.flags = InstanceFlags {
        triangle_cull_disable: true,
        force_opaque: true,
    };
    plan.blas_gpu_va = 0x1234_5678_9ABC_DEF0;
    let bytes = encode_instance(&plan);
    assert_eq!(bytes.len(), 64);
    assert_eq!(f32::from_le_bytes(bytes[0..4].try_into().unwrap()), 1.0);
    assert_eq!(&bytes[48..52], &0xAB12_3456u32.to_le_bytes());
    assert_eq!(&bytes[52..56], &0x05AB_CDEFu32.to_le_bytes());
    assert_eq!(&bytes[56..64], &0x1234_5678_9ABC_DEF0u64.to_le_bytes());
}

#[test]
fn geometry_and_instance_flags_map_to_d3d12_bits() {
    assert_eq!(
        GeometryFlags {
            opaque: true,
            no_duplicate_any_hit: true,
        }
        .dxr()
        .0,
        3
    );
    assert_eq!(GeometryFlags::default().dxr().0, 0);
    assert_eq!(
        InstanceFlags {
            triangle_cull_disable: true,
            force_opaque: false,
        }
        .bits(),
        D3D12_RAYTRACING_INSTANCE_FLAG_TRIANGLE_CULL_DISABLE.0 as u32
    );
    assert_eq!(
        InstanceFlags {
            triangle_cull_disable: false,
            force_opaque: true,
        }
        .bits(),
        D3D12_RAYTRACING_INSTANCE_FLAG_FORCE_OPAQUE.0 as u32
    );
}
