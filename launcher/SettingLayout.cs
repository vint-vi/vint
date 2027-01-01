using System;
using System.Collections.Generic;
using System.Linq;

namespace Vint.Launcher
{
    // One owner and one display order, including rows backed by the native INI.
    // The old combined fog key remains readable solely for saved setups.
    internal static class SettingLayout
    {
        internal static readonly string[] Quick = { "Console", "Upscaler", "UpscaleQuality", "FrameRate", "FrameGen" };
        static readonly Dictionary<string, (Section page, string group, int order, bool more)> Rows = Build();
        internal static (Section page, string group, int order, bool more) For(string key) => Rows[key];

        static Dictionary<string, (Section, string, int, bool)> Build()
        {
            var rows = new Dictionary<string, (Section, string, int, bool)>(StringComparer.OrdinalIgnoreCase);
            void Add(Section page, string group, string primary, string more = "")
            {
                foreach (string key in primary.Split(' ')) rows.Add(key, (page, group, rows.Count, false));
                if (more.Length > 0)
                    foreach (string key in more.Split(' ')) rows.Add(key, (page, group, rows.Count, true));
            }

            Add(Section.Display, "Screen", "Resolution Window Ultrawide", "present");
            Add(Section.Display, "Upscaling", "Upscaler UpscaleQuality D_upscaler_sharpening", "fsr4_model FsrMasks");
            Add(Section.Display, "Frame rate", "FrameRate FrameGen FgScheduler AntiLag");
            Add(Section.Display, "HDR", "Hdr HdrMapper HdrPeak", "HdrGame HdrUi");

            Add(Section.Graphics, "Starting point", "Console FullQuality");
            Add(Section.Graphics, "Light and shadows",
                "D_directional_shadow_quality title.local_light_maps D_global_illumination_quality title.lighting D_rt_directional_shadows",
                "D_rt_dynamic_shadows title.ambient_lighting title.rt_structure title.grass_sun_occlusion title.screen_space_sun " +
                "title.height_map_sun title.tinted_alpha_occlusion title.particle_occlusion title.alpha_transmission");
            Add(Section.Graphics, "Reflections", "D_reflection_quality title.planar_reflections",
                "RayRegeneration RayScope RayRaw RayResolution RayRough");
            Add(Section.Graphics, "World", "D_lod_scale title.terrain title.trees title.tessellation",
                "D_small_cull_threshold title.imposters title.decals title.tree_tessellation");
            Add(Section.Graphics, "Textures", "D_texture_streaming_quality TextureFilter TextureBias",
                "texture_detail title.texture_distance title.texture_upgrades");
            Add(Section.Graphics, "Water, fog and effects",
                "title.volumetrics_lighting title.volumetrics_raymarch title.water_lighting title.water_simulation D_particle_quality",
                "title.particle_lighting");
            Add(Section.Graphics, "Hair", "title.hair", "title.hair_simulation D_hair_gpu_memory_budget");
            Add(Section.Graphics, "Legacy", "D_volumetrics_quality");

            Add(Section.Picture, "Image", "D_exposure title.taa");
            Add(Section.Picture, "Camera", "D_motion_blur DepthOfField Vignette",
                "effect_aim_vignette effect_dark_edges effect_heat_haze");
            Add(Section.Picture, "Weather", "Weather WeatherVariance RainFix");

            Add(Section.Controls, "Input", "Controls Prompts");
            Add(Section.Controls, "First person", "FirstPerson first_person_fov");
            Add(Section.Controls, "DualSense", "DsStrength DsHaptics");
            Add(Section.Controls, "Panels in the game", "Overlay OverlayOpacity OverlayBlur Theme",
                "overlay_corner counter_size overlay_scale frame_log_key");
            Add(Section.Controls, "Language", "Language game_language subtitles");
            Add(Section.Controls, "Starting the game", "MenuGuide Intro");
            Add(Section.Mods, "Mods", "ModMenu FullRendererCustomMods DirectDataMods");
            Add(Section.System, "Content", "Ultimate VintageViceCity");
            return rows;
        }

        internal static Section Restore(string name) => name switch {
            "FullRenderer" => Section.System,
            "Experiments" or "World" => Section.Graphics,
            _ when Enum.TryParse(name, out Section page) && Enum.IsDefined(typeof(Section), page) &&
                page != Section.Search => page,
            _ => Section.Overview
        };
    }

    internal partial class Shell
    {
        static IEnumerable<Option> VisibleOptions => Option.All.Where(o => !o.Legacy)
            .Concat(NativeGraphics.Options).Append(AllQuality).OrderBy(o => o.Order);
    }
}
