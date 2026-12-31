// VINT, 2026-12-30. Install the title camera for FSR generation.
//! Seam adapters: one module per seam.

// Text to the console goes through the privacy filter.
#[allow(unused_imports)]
#[macro_use(print, println, eprint, eprintln)]
extern crate enginehook_contract;

pub mod audit;
pub mod buffer;
#[cfg(windows)]
pub mod pipeline_deferred;
pub mod pipeline_jobs;
pub mod pipeline_order;
pub mod root_srv;
pub mod texture;
#[cfg(windows)]
pub mod title_settings;
pub mod profile_override;

#[cfg(windows)]
pub mod boot;
#[cfg(windows)]
pub mod bvh_memory;
#[cfg(windows)]
pub mod content_source;
#[cfg(windows)]
pub mod cpu_heaps;
#[cfg(windows)]
pub mod depth_copy;
#[cfg(windows)]
pub mod descriptors;
#[cfg(windows)]
pub mod dstorage;
#[cfg(windows)]
pub mod device;
#[cfg(windows)]
mod first_copy;
#[cfg(windows)]
pub mod frame_begin;
#[cfg(windows)]
pub mod frame_marks;
#[cfg(windows)]
pub mod frame_start;
#[cfg(windows)]
pub mod fsr4;
pub mod loading_screens;
#[cfg(windows)]
pub mod file_handles;
pub mod job_wake;
pub mod job_workers;
pub mod write_back;
pub mod batch_list_fill;
pub mod early_submit;
pub mod occlusion_raster;
pub mod recorder_priority;
pub mod first_list;
pub mod group_ahead;
pub mod wide_clear;
#[cfg(windows)]
pub mod no_pool;
#[cfg(all(windows, feature = "telemetry"))]
pub mod cull_count;
#[cfg(windows)]
pub mod rt_gather;
#[cfg(all(windows, feature = "telemetry"))]
pub mod effect_placement;
#[cfg(all(windows, feature = "telemetry"))]
pub mod shadow_lights;
#[cfg(all(windows, feature = "telemetry"))]
pub mod record_phases;
pub mod title_counts;
#[cfg(all(windows, feature = "telemetry"))]
pub mod thread_roles;
#[cfg(windows)]
pub mod geometry_reads;
#[cfg(windows)]
pub mod draw_list;
#[cfg(windows)]
pub mod indirect_mesh;
#[cfg(windows)]
pub mod interface_requests;
#[cfg(windows)]
pub mod map_instances;
#[cfg(all(windows, any(feature = "telemetry", feature = "diagnostics")))]
pub mod mesh_bounds;
#[cfg(windows)]
pub mod output_size;
#[cfg(windows)]
pub mod upscaler;
#[cfg(windows)]
pub mod pacing;
#[cfg(windows)]
pub mod sound_commands;
#[cfg(windows)]
pub mod sound_flags;
#[cfg(windows)]
pub mod streamed_chunks;
#[cfg(windows)]
pub mod xdxr;
#[cfg(windows)]
pub mod packed_bvh;
#[cfg(windows)]
pub mod cpu_alloc_sites;
#[cfg(windows)]
pub mod prompt_icons;
#[cfg(windows)]
pub mod texture_detail;
#[cfg(windows)]
pub mod title_capacity;
#[cfg(windows)]
pub mod title_controls;
#[cfg(windows)]
pub mod title_graphics_tab;
#[cfg(windows)]
pub mod antilag;
#[cfg(windows)]
pub mod benchmark;
#[cfg(windows)]
pub mod first_person;
#[cfg(windows)]
pub mod pad_effects;
#[cfg(windows)]
mod pad_haptics;
#[cfg(windows)]
pub mod photo_delete;
#[cfg(windows)]
pub mod screen_effects;
#[cfg(windows)]
pub mod title_fixes;
#[cfg(windows)]
pub mod mod_files;
#[cfg(windows)]
pub mod script_fixes;
#[cfg(windows)]
pub mod water_queue;

#[cfg(windows)]
mod viewport;
