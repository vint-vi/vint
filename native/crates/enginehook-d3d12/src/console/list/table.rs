use super::*;

/// The one table every console list answers with: the newer v6 layout, every
/// slot this file implements filled, every reached-but-unported slot a named
/// refusal, and every other slot the object base's `E_NOTIMPL`.
pub static TABLE: Table<LIST_SLOTS> = Table(console_table());

/// The console table, built at compile time.
pub(super) const fn console_table() -> [*const (); LIST_SLOTS] {
    let mut table = object::missing_table::<{ object::console_slots::LIST }, LIST_SLOTS>();
    table[0] = query_interface as *const ();
    table[at(console_slot::RELEASE)] = object::release_boxed::<ConsoleList> as *const ();
    table[at(console_slot::GET_TYPE)] = get_type as *const ();
    table[at(console_slot::CLOSE)] = close as *const ();
    table[at(console_slot::RESET)] = reset as *const ();
    table[at(console_slot::RESET_X)] = reset_x as *const ();
    table[at(console_slot::CLEAR_STATE)] = clear_state as *const ();
    table[at(console_slot::DISPATCH)] = dispatch as *const ();
    table[at(console_slot::COPY_BUFFER_REGION)] = copy_buffer_region as *const ();
    table[at(console_slot::COPY_TEXTURE_REGION)] = copy_texture_region as *const ();
    table[at(console_slot::COPY_RESOURCE)] = copy_resource as *const ();
    table[at(console_slot::RESOLVE_SUBRESOURCE)] = resolve_subresource as *const ();
    table[at(console_slot::SET_DESCRIPTOR_HEAPS)] = set_descriptor_heaps as *const ();
    table[at(console_slot::COPY_TEXTURE_REGION_X)] = copy_texture_region_x as *const ();
    table[at(console_slot::COPY_RESOURCE_X)] = copy_resource_x as *const ();
    table[at(console_slot::DISPATCH_MESH)] = dispatch_mesh as *const ();
    table[at(console_slot::SLOT_4A0)] = allocate_unported as *const ();
    table[at(console_slot::DRAW_INSTANCED)] = draw_instanced as *const ();
    table[at(console_slot::DRAW_INDEXED_INSTANCED)] = draw_indexed_instanced as *const ();
    table[at(console_slot::IA_SET_PRIMITIVE_TOPOLOGY)] = ia_set_primitive_topology as *const ();
    table[at(console_slot::RS_SET_VIEWPORTS)] = rs_set_viewports as *const ();
    table[at(console_slot::RS_SET_SCISSOR_RECTS)] = rs_set_scissor_rects as *const ();
    table[at(console_slot::OM_SET_BLEND_FACTOR)] = om_set_blend_factor as *const ();
    table[at(console_slot::OM_SET_STENCIL_REF)] = om_set_stencil_ref as *const ();
    table[at(console_slot::SET_PIPELINE_STATE)] = set_pipeline_state as *const ();
    table[at(console_slot::BEGIN_QUERY)] = begin_query as *const ();
    table[at(console_slot::END_QUERY)] = end_query as *const ();
    table[at(console_slot::RESOLVE_QUERY_DATA)] = resolve_query_data as *const ();
    table[at(console_slot::SET_COMPUTE_ROOT_SIGNATURE)] = set_compute_root_signature as *const ();
    table[at(console_slot::SET_GRAPHICS_ROOT_SIGNATURE)] = set_graphics_root_signature as *const ();
    table[at(console_slot::SET_COMPUTE_ROOT_DESCRIPTOR_TABLE)] =
        set_compute_root_descriptor_table as *const ();
    table[at(console_slot::SET_GRAPHICS_ROOT_DESCRIPTOR_TABLE)] =
        set_graphics_root_descriptor_table as *const ();
    table[at(console_slot::SET_COMPUTE_ROOT_32BIT_CONSTANTS)] =
        set_compute_root_32bit_constants as *const ();
    table[at(console_slot::SET_GRAPHICS_ROOT_32BIT_CONSTANTS)] =
        set_graphics_root_32bit_constants as *const ();
    table[at(console_slot::SET_COMPUTE_ROOT_SHADER_RESOURCE_VIEW)] =
        set_compute_root_shader_resource_view as *const ();
    table[at(console_slot::SET_GRAPHICS_ROOT_SHADER_RESOURCE_VIEW)] =
        set_graphics_root_shader_resource_view as *const ();
    table[at(console_slot::SET_COMPUTE_ROOT_UNORDERED_ACCESS_VIEW)] =
        set_compute_root_unordered_access_view as *const ();
    table[at(console_slot::SET_GRAPHICS_ROOT_UNORDERED_ACCESS_VIEW)] =
        set_graphics_root_unordered_access_view as *const ();
    table[at(console_slot::IA_SET_INDEX_BUFFER)] = ia_set_index_buffer as *const ();
    table[at(console_slot::IA_SET_VERTEX_BUFFERS)] = ia_set_vertex_buffers as *const ();
    table[at(console_slot::OM_SET_RENDER_TARGETS)] = om_set_render_targets as *const ();
    table[at(console_slot::CLEAR_DEPTH_STENCIL_VIEW)] = clear_depth_stencil_view as *const ();
    table[at(console_slot::CLEAR_RENDER_TARGET_VIEW)] = clear_render_target_view as *const ();
    table[at(console_slot::EXECUTE_INDIRECT)] = execute_indirect as *const ();
    table[at(console_slot::COPY_MEMORY_TO_MEMORY_X)] = copy_memory_to_memory_x as *const ();
    table[at(console_slot::OM_SET_DEPTH_BOUNDS_X)] = om_set_depth_bounds_x as *const ();
    table[at(console_slot::WRITE_32BIT_VALUE_BOTTOM_OF_PIPE_X)] =
        write_32bit_value_bottom_of_pipe_x as *const ();
    table[at(console_slot::WAIT_VALUE_32)] = wait_value_32 as *const ();
    table[at(console_slot::WAIT_VALUE_64)] = wait_value_64 as *const ();
    table[at(console_slot::WRITE_64BIT_VALUE_BOTTOM_OF_PIPE_X)] =
        write_64bit_value_bottom_of_pipe_x as *const ();
    table[at(console_slot::SET_PIXEL_SHADER_DEPTH_FORCE_Z_ORDER_X)] =
        set_pixel_shader_depth_force_z_order_x as *const ();
    table[at(console_slot::DRIVER_HINT_X)] = driver_hint_x as *const ();
    table[at(console_slot::RS_SET_SHADING_RATE)] = rs_set_shading_rate as *const ();
    table[at(console_slot::RS_SET_SHADING_RATE_IMAGE)] = rs_set_shading_rate_image as *const ();
    table[at(console_slot::UNNAMED_400)] = unnamed_400 as *const ();
    table[at(console_slot::SYNC_TOP_OF_PIPE_X)] = sync_top_of_pipe_x as *const ();
    table[at(console_slot::SYNC_BOTTOM_OF_PIPE_X)] = sync_bottom_of_pipe_x as *const ();
    table[at(console_slot::SAMPLE_MASK)] = sample_mask as *const ();
    table[at(console_slot::RESOURCE_BARRIER)] = resource_barrier as *const ();
    table[at(console_slot::BARRIER_GROUPS)] = barrier_groups as *const ();
    table
}

// The list's own entries must fit the base table, and the table is the base's.
const _: () = assert!(console_slots_fit());
pub(super) const fn console_slots_fit() -> bool {
    at(console_slot::BARRIER_GROUPS) < LIST_SLOTS
        && at(console_slot::SAMPLE_MASK) < LIST_SLOTS
        && LIST_SLOTS >= object::console_slots::LIST
}
