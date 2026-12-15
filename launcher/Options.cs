using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;

namespace Vint.Launcher
{
    internal enum Section { Overview, Display, Picture, World, Controls, System, Profiles, Tools, Search }

    // Stable wire values are shared with vint.ps1, F10 and older five-slot exports.
    internal sealed class Option
    {
        internal readonly Section Page;
        internal readonly string Group, Key, Label, Help;
        internal readonly string[] Values;
        internal bool IsToggle => Values.Length == 2 && Values.Contains("Off") && Values.Contains("On");
        internal bool IsSlider => Key == "D_upscaler_sharpening" || Key == "D_exposure";
        internal bool Portable => Key != "Theme" && Key != "CrashReports";

        private Option(Section page, string group, string key, string label, string help, string choices)
        {
            Page = page;
            Group = group;
            Key = key;
            Label = label;
            Help = help;
            Values = choices.Split('|');
        }

        internal string Read(string value)
        {
            var raw = (value ?? "").Trim().TrimStart('★').TrimStart();
            if (Key == "UpscaleQuality" && (raw.Equals("Ultra Quality", StringComparison.OrdinalIgnoreCase)
                || raw.Equals("Native AA", StringComparison.OrdinalIgnoreCase))) return "Native";
            if (Key == "StreamBudget" && Regex.IsMatch(raw, @"^[0-9]{1,6}(?:\s*MB)?$", RegexOptions.IgnoreCase))
                return Regex.Match(raw, @"^[0-9]+").Value + " MB";
            return Values.FirstOrDefault(x => string.Equals(raw, x, StringComparison.OrdinalIgnoreCase));
        }

        internal string Caption(string value)
        {
            if (value == "Profile") return "Auto";
            if (Key == "FrameRate" && int.TryParse(value, out _)) return value + " FPS";
            if (Key == "FrameRate" && value == "30 game, 60 shown") return "30 FPS + generation";
            if (Key == "UpscaleQuality" && value == "Native") return "Native AA";
            if (Key == "FrameGen" && value == "FSR 2x") return "FSR 2x (Auto)";
            if (Key == "Resolution")
            {
                if (value == "Game") return "Game default";
                if (value == "Monitor") return "Match monitor";
                if (GameLink.For(Key).Map.TryGetValue(value, out var size) && value != "Game")
                    return size.Replace("x", " × ");
            }
            if (Key == "Theme" && value == "Purple") return "VINT · Mocha";
            if (Key == "RayScope" && value == "Auto") return "Opaque and glass";
            if (Key == "RayScope" && value == "All") return "All including water";
            if (Key == "RayScope" && value == "Water") return "Water (experimental)";
            if (Key == "FsrVersion" && value == "4.1 (FSR 4)") return "FSR 4.1";
            if (Key == "FsrVersion" && value == "3.1 (FSR 3)") return "FSR 3.1";
            if (Key == "D_upscaler_sharpening" && value == "off") return "Off";
            if (Key.StartsWith("D_") && !string.IsNullOrEmpty(value)) return char.ToUpperInvariant(value[0]) + value.Substring(1);
            return value;
        }

        internal bool Matches(string query)
        {
            var haystack = string.Join(" ", Page, Group, Label, Key.Replace('_', ' '), Help, string.Join(" ", Values));
            if (Key == "RayRegeneration" || Key == "RayScope") haystack += " FSR RR denoiser";
            if (Key == "D_motion_blur") haystack += " MB";
            if (Key == "DepthOfField") haystack += " DOF";
            return query.Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries)
                .All(q => haystack.IndexOf(q, StringComparison.CurrentCultureIgnoreCase) >= 0);
        }

        internal static readonly Option[] All = Create().ToArray();
        internal static readonly Dictionary<string, Option> ByKey =
            All.ToDictionary(opt => opt.Key, StringComparer.OrdinalIgnoreCase);

        static List<Option> Create()
        {
            const string toggle = "Off|On", quality = "Profile|low|medium|high";
            var all = new List<Option>();
            var page = Section.Display;
            var group = "Screen";
            void Add(string key, string title, string hint, string options = toggle) =>
                all.Add(new Option(page, group, key, title, hint, options));

            Add("Resolution", "Resolution", "Output size before any ultrawide override.", "Profile|Monitor|Game|4K|1440p|1080p|936p|720p");
            Add("Window", "Window mode", "Choose how the game fills your display.", "Borderless|Fullscreen|Windowed|Borderless (No Signal fix)");
            Add("Ultrawide", "Ultrawide", "Uses the optional ultrawide add-on.", "Off|Auto (this monitor)|2560x1080 (21:9)|3440x1440 (21:9)|3840x1600 (21:9)|5120x2160 (21:9)|3840x1080 (32:9)|5120x1440 (32:9)");
            Add("Hdr", "HDR", "Auto follows Windows HDR.", "Auto|Off|On");

            group = "Reconstruction";
            Add("Upscaler", "Upscaler", "Game uses the title’s renderer. With frame generation on, Game and Off use FSR.", "Profile|Game|FSR|XeSS|Off");
            Add("FsrVersion", "FSR upscaling", "Auto requests FSR 4.1. Frame generation has its own version.", "Auto|4.1 (FSR 4)|3.1 (FSR 3)");
            Add("UpscaleQuality", "FSR preset", "Auto picks Native AA at 1080p, Quality at 1440p and Performance at 4K. Also used by XeSS.", "Profile|Native|Quality|Balanced|Performance|Ultra Performance");

            group = "Frame pacing";
            Add("FrameRate", "Frame rate limit", "The 30 FPS + generation preset requests twice as many displayed frames.", "Profile|30|40|45|60|70|75|90|120|240|Uncapped|30 game, 60 shown");
            Add("FrameGen", "Frame generation", "FSR Auto selects FSR 4 on supported RX 9000 cards and FSR 3.1 on older cards. Check F10 for the active version.", "Off|FSR 2x|FSR 4 2x|FSR 3.1 2x|XeSS 2x|XeSS 3x|XeSS 4x|XeSS 3x (OptiScaler)|XeSS 4x (OptiScaler)|ANR 2x (OptiScaler)|ANR 3x (OptiScaler)|ANR 4x (OptiScaler)");
            Add("AntiLag", "AMD Anti-Lag 2", "Available with frame generation off or set to FSR 2×.");

            page = Section.Picture;
            group = "Ray tracing";
            Add("RayRegeneration", "FSR Ray Regeneration", "Request AMD denoising for reflections at launch. Toggle live in F10 → Picture.");
            Add("RayScope", "Reflection surfaces", "Also applies to F10. Water is experimental and may look softer.", "Auto|All|Opaque|Water|Glass");

            group = "Camera";
            Add("D_motion_blur", "Motion blur", "Blur moving objects and camera motion.", "Profile|off|on");
            Add("Vignette", "Vignette", "Darken the edges of the frame.");
            Add("DepthOfField", "Depth of field", "Blur areas outside the focal plane.");
            group = "Image adjustments";
            Add("D_upscaler_sharpening", "Sharpening", "Adjust detail after upscaling.", "Profile|off|0.1|0.2|0.3|0.4|0.5|0.6|0.7|0.8|0.9|1.0");
            Add("D_exposure", "Exposure", "Adjust brightness around the game’s neutral value.", "Profile|-1.0|-0.75|-0.5|-0.25|0.0|+0.25|+0.5|+0.75|+1.0");

            page = Section.World;
            group = "Geometry and textures";
            Add("D_texture_detail", "Textures", "Set the highest available texture resolution.", "Profile|full|1 level down|2 levels down");
            Add("D_texture_streaming_quality", "Texture streaming", "Control the quality of streamed textures.", quality);
            Add("D_lod_scale", "World detail", "Adjust the distance at which geometry simplifies.", "Profile|0.5|0.75|1|1.5");
            Add("D_grass_lod", "Grass detail", "Adjust grass detail over distance.", "Profile|0.25|0.5|1|1.5");
            Add("D_small_cull_threshold", "Small objects", "Lower values keep more small objects in view.", "Profile|0|1|2|4");
            group = "Lighting and shadows";
            Add("D_directional_shadow_quality", "Shadows", "Directional shadow quality.", quality);
            Add("D_reflection_quality", "Reflections", "Quality of reflected scenes.", quality);
            Add("D_global_illumination_quality", "Global illumination", "Quality of indirect light.", quality);
            Add("D_rt_directional_shadows", "Ray-traced sun shadows", "Quality of shadows cast by sunlight.", quality);
            Add("D_rt_dynamic_shadows", "Ray-traced moving shadows", "Enable shadows on moving objects.", "Profile|off|on");
            group = "Atmosphere and effects";
            Add("D_volumetrics_quality", "Volumetrics", "Quality of fog and clouds.", quality);
            Add("D_particle_quality", "Particles", "Quality of particle effects.", quality);
            Add("D_hair_gpu_memory_budget", "Hair", "Graphics memory budget for hair.", quality);

            page = Section.Controls;
            group = "Input";
            Add("Controls", "Input device", "Auto switches between controller and keyboard.", "Auto|Mouse and keyboard|Controller only");
            Add("Prompts", "Button icons", "Choose which input prompts appear in the game.", "Auto|Keyboard|PlayStation|Xbox");
            Add("FirstPerson", "First-person view", "Enable the first-person camera.");
            group = "In game";
            Add("Overlay", "Performance overlay", "Show performance on launch. Toggle with F9.");
            Add("Theme", "Overlay colour", "Select the colour palette for in-game notices.", "Purple|Slate|Midnight|Santos|Gold|Red|Synth");
            Add("Intro", "Intro videos", "Choose whether to show the opening videos.", "Skip|Play");

            page = Section.System;
            group = "Hardware";
            Add("Console", "Console profile", "Choose the console mode reported to the game.", "Profile|Series X|Series S");
            Add("StreamBudget", "Streaming memory", "Auto adapts to available graphics memory on smaller GPUs.",
                "Auto|" + string.Join("|", Enumerable.Range(16,45).Select(i => (i * 100) + " MB")) + "|Game's own (6236 MB)");
            Add("CrashFix", "AMD compatibility fix", "Auto applies this workaround to RDNA 2.", "Auto|On (all AMD cards)|Off");
            group = "Shaders";
            Add("Compile", "Pipeline compilation", "Both modes learn pipelines for startup. Smooth can defer some draws. Complete waits for missing pipelines and can hitch.", "Complete|Smooth");
            Add("CompileThreads", "Compilation threads", "Control how many workers build shaders at startup.", "Auto|Max|Fewer|Few");
            Add("WaveWidth", "Shader wave width", "Auto lets VINT select the host wave size.", "Auto|32|64");
            group = "Content and add-ons";
            Add("Mods", "Mods folder", "Load mods from the local mods directory.");
            Add("Ultimate", "Ultimate edition", "Use the configured edition settings.");
            Add("ModMenu", "VISE menu", "F4 or Insert opens VISE. Loads ASI plugins, Luau scripts and No Filter offline on Play.");
            Add("Kerosene", "Kerosene menu", "F12 opens the menu. Requires mods and Classic tools.");
            Add("Multiplayer", "Multiplayer", "F7 opens sixm. Requires mods and Classic tools.");
            Add("FixOwnOpti", "Repair OptiScaler", "Allow Classic tools to repair your XeSS integration.", "On|Off");
            group = "Diagnostics";
            Add("CrashData", "GPU crash details", "Collect D3D12 device removal data locally.");
            Add("DebugMode", "Debug logging", "Collect extra timing and stack data. This can slow down play.");
            return all;
        }
    }
}
