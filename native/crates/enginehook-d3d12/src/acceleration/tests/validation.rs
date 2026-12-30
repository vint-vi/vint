use super::*;

#[test]
fn valid_triangle_aabb_and_top_level_plans_pass() {
    assert_eq!(
        AccelerationPlan::BottomLevel(BottomLevelPlan::new(vec![GeometryPlan::Triangles(
            triangles()
        )]))
        .check()
        .map_err(|e| e.name()),
        Ok(())
    );
    let aabb = AabbsPlan {
        buffer: 0x2000,
        stride: 24,
        count: 1,
        flags: GeometryFlags::default(),
    };
    assert!(
        BottomLevelPlan::new(vec![GeometryPlan::Aabbs(aabb)])
            .check()
            .is_ok()
    );
    // R16G16B16A16_FLOAT reads its position as 6 bytes; D3D12 ignores A16.
    let mut packed = triangles();
    packed.vertex_format = DXGI_FORMAT_R16G16B16A16_FLOAT;
    packed.vertex_stride = 6;
    packed.vertex_buffer = 0x1002;
    assert!(
        BottomLevelPlan::new(vec![GeometryPlan::Triangles(packed)])
            .check()
            .is_ok()
    );
    assert!(TopLevelPlan::new(vec![instance()]).check().is_ok());
}

#[test]
fn a_16f_vertex_stride_of_six_is_accepted() {
    let mut plan = triangles();
    plan.vertex_format = DXGI_FORMAT_R16G16B16A16_FLOAT;
    plan.vertex_stride = 6;
    plan.vertex_buffer = 0x1002;
    assert!(
        BottomLevelPlan::new(vec![GeometryPlan::Triangles(plan)])
            .check()
            .is_ok()
    );
}

/// An empty plan is refused at both levels: a BLAS with no geometry is
/// nothing to build, and a TLAS with no instances is the shape nothing can
/// fill (`acceleration-instances-empty`).
#[test]
fn empty_geometry_is_refused_at_both_levels() {
    assert_eq!(
        unsupported(BottomLevelPlan::new(Vec::new()).check()),
        "geometry-empty"
    );
    assert_eq!(
        unsupported(TopLevelPlan::new(Vec::new()).check()),
        "acceleration-instances-empty"
    );
    // Indices naming no vertex.
    let mut no_vertices = triangles();
    no_vertices.vertex_count = 0;
    no_vertices.index = Some(IndexBufferPlan {
        buffer: 0x3000,
        format: DXGI_FORMAT_R32_UINT,
        count: 3,
    });
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(no_vertices)]).check()),
        "geometry-empty"
    );
    let mut too_few = triangles();
    too_few.vertex_count = 2;
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(too_few)]).check()),
        "geometry-empty"
    );
    let mut no_index_count = triangles();
    no_index_count.index = Some(IndexBufferPlan {
        buffer: 0x3000,
        format: DXGI_FORMAT_R32_UINT,
        count: 2,
    });
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(no_index_count)]).check()),
        "geometry-empty"
    );
}

/// A geometry with no primitive is a legal empty DXR geometry (the spec
/// sets no minimum count): zero indices, zero vertices without an index
/// buffer, zero boxes.
#[test]
fn zero_primitive_geometries_are_accepted() {
    let mut no_vertices = triangles();
    no_vertices.vertex_count = 0;
    no_vertices.index = None;
    let mut no_indices = triangles();
    no_indices.vertex_count = 0;
    no_indices.index = Some(IndexBufferPlan {
        buffer: 0x3000,
        format: DXGI_FORMAT_R32_UINT,
        count: 0,
    });
    let no_boxes = AabbsPlan {
        buffer: 0x8000,
        stride: 24,
        count: 0,
        flags: GeometryFlags::default(),
    };
    assert!(
        BottomLevelPlan::new(vec![
            GeometryPlan::Triangles(no_vertices),
            GeometryPlan::Triangles(no_indices),
            GeometryPlan::Aabbs(no_boxes),
        ])
        .check()
        .is_ok()
    );
}

#[test]
fn null_buffers_are_refused_by_name() {
    let mut null_vertex = triangles();
    null_vertex.vertex_buffer = 0;
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(null_vertex)]).check()),
        "geometry-buffer-null"
    );
    let mut null_index = triangles();
    null_index.index = Some(IndexBufferPlan {
        buffer: 0,
        format: DXGI_FORMAT_R32_UINT,
        count: 3,
    });
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(null_index)]).check()),
        "geometry-buffer-null"
    );
    let null_aabb = AabbsPlan {
        buffer: 0,
        stride: 24,
        count: 1,
        flags: GeometryFlags::default(),
    };
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Aabbs(null_aabb)]).check()),
        "geometry-buffer-null"
    );
    let mut null_blas = instance();
    null_blas.blas_gpu_va = 0;
    assert_eq!(
        unsupported(TopLevelPlan::new(vec![null_blas]).check()),
        "geometry-buffer-null"
    );
}

#[test]
fn bad_formats_strides_and_alignment_are_refused_by_name() {
    let mut bad_format = triangles();
    bad_format.vertex_format = DXGI_FORMAT_UNKNOWN;
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(bad_format)]).check()),
        "geometry-format"
    );
    let mut bad_index_format = triangles();
    bad_index_format.index = Some(IndexBufferPlan {
        buffer: 0x3000,
        format: DXGI_FORMAT_R32G32B32_FLOAT,
        count: 3,
    });
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(bad_index_format)]).check()),
        "geometry-format"
    );
    let mut bad_stride = triangles();
    bad_stride.vertex_stride = 6;
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(bad_stride)]).check()),
        "geometry-stride"
    );
    let mut misaligned = triangles();
    misaligned.vertex_buffer = 0x1002;
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(misaligned)]).check()),
        "geometry-buffer-align"
    );
    let mut misaligned_index = triangles();
    misaligned_index.index = Some(IndexBufferPlan {
        buffer: 0x3002,
        format: DXGI_FORMAT_R32_UINT,
        count: 3,
    });
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Triangles(misaligned_index)]).check()),
        "geometry-buffer-align"
    );
    let short_aabb = AabbsPlan {
        buffer: 0x2000,
        stride: 12,
        count: 1,
        flags: GeometryFlags::default(),
    };
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Aabbs(short_aabb)]).check()),
        "geometry-stride"
    );
    let unaligned_stride_aabb = AabbsPlan {
        buffer: 0x2000,
        stride: 28,
        count: 1,
        flags: GeometryFlags::default(),
    };
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Aabbs(unaligned_stride_aabb)]).check()),
        "geometry-stride"
    );
    let misaligned_aabb = AabbsPlan {
        buffer: 0x2004,
        stride: 24,
        count: 1,
        flags: GeometryFlags::default(),
    };
    assert_eq!(
        unsupported(BottomLevelPlan::new(vec![GeometryPlan::Aabbs(misaligned_aabb)]).check()),
        "geometry-buffer-align"
    );
}

#[test]
fn instance_ranges_update_and_conflicting_flags_are_refused_by_name() {
    let mut bad_id = instance();
    bad_id.instance_id = 0x0100_0000;
    assert_eq!(
        unsupported(TopLevelPlan::new(vec![bad_id]).check()),
        "instance-id-range"
    );
    let mut bad_contribution = instance();
    bad_contribution.contribution_to_hit_group_index = 0x0100_0000;
    assert_eq!(
        unsupported(TopLevelPlan::new(vec![bad_contribution]).check()),
        "instance-contribution-range"
    );
    let mut compact = BottomLevelPlan::new(vec![GeometryPlan::Triangles(triangles())]);
    compact.build_flags = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION;
    assert!(compact.check().is_ok());
    let mut compact_top = TopLevelPlan::new(vec![instance()]);
    compact_top.build_flags = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION;
    assert!(compact_top.check().is_ok());
    let mut update = BottomLevelPlan::new(vec![GeometryPlan::Triangles(triangles())]);
    update.build_flags = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE;
    assert_eq!(unsupported(update.check()), "acceleration-update-unported");
    let mut conflicting = BottomLevelPlan::new(vec![GeometryPlan::Triangles(triangles())]);
    conflicting.build_flags = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0
            | D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD.0,
    );
    assert_eq!(unsupported(conflicting.check()), "acceleration-build-flags");
    let mut unknown = BottomLevelPlan::new(vec![GeometryPlan::Triangles(triangles())]);
    unknown.build_flags = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(0x40);
    assert_eq!(unsupported(unknown.check()), "acceleration-build-flags");
}

#[test]
fn unported_operations_carry_their_named_refusals() {
    for (operation, name) in [
        (
            AccelerationRefusal::Serialization,
            "acceleration-serialization-unported",
        ),
        (
            AccelerationRefusal::PostbuildInfo,
            "acceleration-postbuild-info-unported",
        ),
    ] {
        assert_eq!(operation.name(), name);
        assert_eq!(unsupported(operation.refuse::<()>()), name);
    }
}
