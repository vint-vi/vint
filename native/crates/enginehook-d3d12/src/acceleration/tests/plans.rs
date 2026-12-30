use super::*;

/// The portable plan's own host facts are checked before a host plan is
/// built: a block books bytes, and update scratch only comes with the
/// update bit.
#[test]
fn an_incoherent_portable_plan_is_refused_before_the_host() {
    use enginehook_contract::accel::{
        AccelBuildFacts, AccelDecode, AccelGeometry, AccelGeometryFlags, AccelPayload, AccelTriangles,
    };
    use enginehook_contract::plan::{AccelKind, AccelPlan};

    let payload = AccelPayload::BottomLevel(vec![AccelGeometry::Triangles(AccelTriangles {
        vertex_buffer: 0x_1_0000,
        vertex_stride: 12,
        vertex_count: 3,
        vertex_format: DXGI_FORMAT_R32G32B32_FLOAT.0 as u32,
        index: None,
        transform: None,
        flags: AccelGeometryFlags::default(),
        decode: AccelDecode::default(),
    })]);
    let run = |size: u64, compacted: u64, allow_update: bool, update_scratch: u64| {
        plan_for(
            AccelPlan { kind: AccelKind::BottomLevel, size },
            AccelBuildFacts {
                compacted,
                allow_update,
                flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE.0 as u32,
                update_scratch,
            },
            &payload,
        )
    };
    assert_eq!(unsupported(run(0, 0, false, 0)), "acceleration-plan-facts");
    assert_eq!(unsupported(run(0x1000, 0, false, 0x100)), "acceleration-plan-facts");
    // A compacted size past the bytes the block booked describes a block that
    // cannot exist.
    assert_eq!(unsupported(run(0x1000, 0x2000, false, 0)), "acceleration-plan-facts");
    // The coherent pair passes.
    assert!(run(0x1000, 0, true, 0x100).is_ok());
    assert!(run(0x1000, 0, false, 0).is_ok());
    assert!(run(0x1000, 0x800, false, 0).is_ok(), "compacted inside the booked bytes");
}

/// The portable plan and payload become the host plan: level, build flags,
/// numeric formats, flags and instance words are carried across, and a
/// payload of the other level is refused by name.
#[test]
fn the_portable_plan_and_payload_become_the_host_plan() {
    use enginehook_contract::accel::{
        AccelAabbs, AccelBuildFacts, AccelGeometry, AccelGeometryFlags, AccelIndex, AccelInstance,
        AccelPayload, AccelTriangles, AccelDecode,
    };
    use enginehook_contract::plan::{AccelKind, AccelPlan};

    let facts = AccelBuildFacts {
        compacted: 0,
        allow_update: false,
        flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0 as u32,
        update_scratch: 0,
    };
    let blas_plan = AccelPlan { kind: AccelKind::BottomLevel, size: 0x4000 };
    let flags = AccelGeometryFlags {
        opaque: true,
        no_duplicate_any_hit: true,
    };
    let payload = AccelPayload::BottomLevel(vec![
        AccelGeometry::Triangles(AccelTriangles {
            vertex_buffer: 0x_1_0000,
            vertex_stride: 12,
            vertex_count: 3,
            vertex_format: DXGI_FORMAT_R32G32B32_FLOAT.0 as u32,
            index: Some(AccelIndex {
                buffer: 0x_3_0000,
                format: DXGI_FORMAT_R32_UINT.0 as u32,
                count: 3,
            }),
            transform: None,
            flags,
            decode: AccelDecode::default(),
        }),
        AccelGeometry::Aabbs(AccelAabbs {
            buffer: 0x_4_0000,
            stride: 24,
            count: 2,
            flags,
        }),
    ]);
    let host = plan_for(blas_plan, facts, &payload).expect("the host plan");
    let AccelerationPlan::BottomLevel(host) = host else {
        panic!("expected a bottom-level plan");
    };
    assert_eq!(
        host.build_flags,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE
    );
    assert_eq!(host.geometries.len(), 2);
    match &host.geometries[0] {
        GeometryPlan::Triangles(triangles) => {
            assert_eq!(triangles.vertex_buffer, 0x_1_0000);
            assert_eq!(triangles.vertex_stride, 12);
            assert_eq!(triangles.vertex_count, 3);
            assert_eq!(triangles.vertex_format, DXGI_FORMAT_R32G32B32_FLOAT);
            assert_eq!(
                triangles.index,
                Some(IndexBufferPlan {
                    buffer: 0x_3_0000,
                    format: DXGI_FORMAT_R32_UINT,
                    count: 3,
                })
            );
            assert_eq!(
                triangles.flags,
                GeometryFlags {
                    opaque: flags.opaque,
                    no_duplicate_any_hit: flags.no_duplicate_any_hit,
                }
            );
        }
        other => panic!("expected triangles, got {other:?}"),
    }
    assert!(matches!(
        &host.geometries[1],
        GeometryPlan::Aabbs(aabbs) if aabbs.buffer == 0x_4_0000 && aabbs.stride == 24
    ));
    // The same plan passes the host's own checks: nothing to refuse.
    assert!(host.check().is_ok());

    let tlas_plan = AccelPlan { kind: AccelKind::TopLevel, ..blas_plan };
    let tlas = AccelPayload::TopLevel(vec![AccelInstance {
        transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        instance_id: 7,
        instance_mask: 0xFF,
        contribution_to_hit_group_index: 3,
        triangle_cull_disable: true,
        force_opaque: false,
        blas_gpu_va: 0x_2_0000,
    }]);
    let host = plan_for(tlas_plan, facts, &tlas).expect("the host TLAS plan");
    let AccelerationPlan::TopLevel(host) = host else {
        panic!("expected a top-level plan");
    };
    assert_eq!(host.instances.len(), 1);
    assert_eq!(host.instances[0].instance_id, 7);
    assert_eq!(host.instances[0].blas_gpu_va, 0x_2_0000);
    assert_eq!(host.instances[0].contribution_to_hit_group_index, 3);
    assert!(host.instances[0].flags.triangle_cull_disable);
    assert!(host.check().is_ok());

    // A TLAS payload on a BLAS plan is the named refusal.
    assert_eq!(
        unsupported(plan_for(blas_plan, facts, &tlas)),
        "acceleration-plan-kind"
    );
    // A host format outside the accepted pair is the plan's own refusal.
    let bad = AccelPayload::BottomLevel(vec![AccelGeometry::Triangles(AccelTriangles {
        vertex_buffer: 0x_5_0000,
        vertex_stride: 4,
        vertex_count: 3,
        vertex_format: DXGI_FORMAT_UNKNOWN.0 as u32,
        index: None,
        transform: None,
        flags,
        decode: AccelDecode::default(),
    })]);
    let bad_host = plan_for(blas_plan, facts, &bad).expect("the plan is well formed");
    assert_eq!(unsupported(bad_host.check()), "geometry-format");
}
