using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;

namespace Vint.Launcher
{
    // Sidebar and bumper order. Settings pages stay contiguous, from Display to
    // System. Mods is drawn from the files on disk.
    internal enum Section { Overview, Profiles, Display, Picture, World, Controls, Mods, System, FullRenderer, Tools, Search }

    // Stable wire values are shared with F10 and older five-slot exports.
    internal sealed class Option
    {
        internal readonly Section Page;
        internal readonly string Group, Key, Label, Help;
        internal readonly string[] Values;
        internal bool IsToggle => Values.Length == 2 && Values.Contains("Off") && Values.Contains("On");
        internal bool IsSlider => Key == "FrameRate" || Key == "D_upscaler_sharpening" || Key == "D_exposure";
        internal bool Exportable => Key != "MenuGuide" && Key != "FullRendererCustomMods" && Key != "DirectDataMods";
        internal bool Portable => Exportable && Key != "Theme" && Key != "Language";

        internal Option(Section page, string group, string key, string label, string help, string choices)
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
            if (Key == "Language")
            {
                // Older preferences include captions such as "Deutsch (German)".
                raw = raw.ToLowerInvariant() switch {
                    "default" => "English",
                    "german" => "Deutsch", "french" => "Français", "polish" => "Polski", "turkish" => "Türkçe",
                    "chinese (simplified)" or "simplified chinese" => "简体中文",
                    "chinese (traditional)" or "traditional chinese" => "繁體中文",
                    _ => Regex.Replace(raw, @"\s*\([^)]+\)$", "")
                };
                string tag = raw.Replace('_', '-');
                return GameLink.For(Key).Map.FirstOrDefault(pair =>
                    pair.Key.Equals(raw, StringComparison.OrdinalIgnoreCase) ||
                    pair.Value.Equals(tag, StringComparison.OrdinalIgnoreCase)).Key;
            }
            if (Key == "UpscaleQuality" && raw.Equals("Native AA", StringComparison.OrdinalIgnoreCase)) return "Native";
            // Saved choices that only the removed standard renderer offered.
            if (Key == "UpscaleQuality" && raw.Equals("Ultra Performance", StringComparison.OrdinalIgnoreCase)) return "Performance";
            if (Key == "Resolution" && Regex.IsMatch(raw, "^(936p|720p)$", RegexOptions.IgnoreCase)) return "1080p";
            if (Key == "Window" && Regex.IsMatch(raw, @"^(Fullscreen|Borderless \(No Signal fix\))$", RegexOptions.IgnoreCase)) return "Borderless";
            // Never swap one frame generator for another without being asked.
            if (Key == "FrameGen" && Regex.IsMatch(raw, "^XeSS\\b", RegexOptions.IgnoreCase)) return "Off";
            // Saved choices from builds that still offered these providers.
            if (Key == "Upscaler" && Regex.IsMatch(raw, "^(XeSS|DLSS)$", RegexOptions.IgnoreCase)) return "FSR";
            if (Key == "FrameGen" && Regex.IsMatch(raw, "^(ANR|DLSS)\\b", RegexOptions.IgnoreCase)) return "FSR 2x";
            if (Key == "FrameGen" && Regex.IsMatch(raw, @"^FSR (?:3\.1 |4 )?2[x×]$", RegexOptions.IgnoreCase)) return "FSR 2x";
            if (Key == "HdrMapper" && Regex.IsMatch(raw, "^(RenoDX|RenoDRT)$", RegexOptions.IgnoreCase)) return "PhotopicDRT";
            // Auto always meant Series X. Keep the picture of an existing setup.
            if (Key == "Console" && raw.Equals("Profile", StringComparison.OrdinalIgnoreCase)) return "Series X";
            if (Key == "HdrMapper" && raw.Equals("ACES", StringComparison.OrdinalIgnoreCase)) return "Vanilla+";
            if (Key == "FrameRate")
            {
                if (raw.Equals("Auto", StringComparison.OrdinalIgnoreCase)
                    || raw.Equals("default", StringComparison.OrdinalIgnoreCase)) return "Profile";
                if (raw == "30 game, 60 shown") return "60";
                if (int.TryParse(raw, System.Globalization.NumberStyles.None,
                    System.Globalization.CultureInfo.InvariantCulture, out int rate) && rate <= 1000)
                    return rate == 0 ? "Uncapped" : rate.ToString();
            }

            return Values.FirstOrDefault(x => string.Equals(raw, x, StringComparison.OrdinalIgnoreCase));
        }

        internal string Caption(string value)
        {
            if (Page == Section.FullRenderer)
            {
                if (Key == "texture_detail") return value + "%";
                return value switch {
                    "Profile" => "Use profile", "title" => "Game default", "auto" => "Auto",
                    "int8" => "INT8", "int8-lite" => "INT8 Lite", "tearing" => "VRR / tearing", "vsync" => "V-Sync",
                    _ => string.IsNullOrEmpty(value) ? value : char.ToUpperInvariant(value[0]) + value.Substring(1)
                };
            }
            if (Key == "Prompts" && value == "PlayStation") return "PS5 (PlayStation)";
            if (Key == "FrameRate" && value is "Profile" or "60") return "60 (recommended)";
            if (value == "Profile") return "Auto";
            if (Key == "FrameRate" && int.TryParse(value, out _)) return value + " FPS";
            if (Key == "UpscaleQuality" && value == "Native") return "Native AA";
            if (Key == "FrameGen" && value == "FSR 2x") return "FSR 2×";
            if (Key == "Resolution")
            {
                if (value == "Game") return "Game default";
                if (value == "Monitor") return "Match monitor";
                if (GameLink.For(Key).Map.TryGetValue(value, out var size) && value != "Game")
                    return size.Replace("x", " × ");
            }
            if (Key == "Theme" && value == "Purple") return "VINT · Dusk";
            if (Key == "RayScope" && value == "Auto") return "Opaque and glass";
            if (Key == "RayScope" && value == "All") return "All including water";
            if (Key == "RayScope" && value == "Water") return "Water (experimental)";

            if (Key == "D_upscaler_sharpening" && value == "off") return "Off";
            if (Key.StartsWith("D_") && !string.IsNullOrEmpty(value)) return char.ToUpperInvariant(value[0]) + value.Substring(1);
            return value;
        }

        internal bool Matches(string query)
        {
            var haystack = string.Join(" ", Page, Group, Label, Key.Replace('_', ' '), Help, string.Join(" ", Values));
            if (Key == "FrameRate") haystack += " frame rate limit";
            if (Key == "FgScheduler") haystack += " frame pacer";
            if (Key == "RayRegeneration" || Key == "RayScope") haystack += " FSR RR denoiser";
            if (Key == "D_motion_blur") haystack += " MB";
            if (Key == "DepthOfField") haystack += " DOF";
            return query.Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries)
                .All(q => haystack.IndexOf(q, StringComparison.CurrentCultureIgnoreCase) >= 0);
        }

        internal const string HdrMappers = "Game|PhotopicDRT|Vanilla+|PsychoV|Neutral";
        internal const string HdrPeaks = "Auto|200|250|300|350|400|450|500|550|600|650|700|750|800|850|900|950|1000|1050|1100|1200|1300|1400|1500|1600|1800|2000|2500|3000|4000|6000|10000";
        internal const string HdrWhites = "80|100|120|140|150|160|180|200|203|220|240|250|260|280|300|325|350|375|400|450|500";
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

            Add("Resolution", "Resolution", "Output size before any ultrawide override.", "Profile|Monitor|Game|4K|1440p|1080p");
            Add("Window", "Window mode", "Choose how the game fills your display.", "Borderless|Windowed");
            Add("Ultrawide", "Ultrawide", "Uses built-in wide output. Auto matches a listed monitor size. A width of 5120 requires upscaling.", "Off|Auto (this monitor)|2560x1080 (21:9)|3440x1440 (21:9)|3840x1600 (21:9)|5120x2160 (21:9)|3840x1080 (32:9)|5120x1440 (32:9)");

            group = "Upscaling";
            Add("Upscaler", "Upscaler", "Game uses the title’s renderer. With frame generation on, Game and Off use FSR.", "Profile|Game|FSR|Off");
            Add("UpscaleQuality", "FSR preset", "Auto picks Balanced on PS5 Pro. Other consoles use Native AA at 1080p, Quality at 1440p and Performance at 4K. At 5120 wide, Native AA uses 77% render scale.", "Profile|Native|Ultra Quality|Quality|Balanced|Performance");
            Add("FsrMasks", "FSR temporal masks", "FSR 4 can use extra shading and motion information. VINT fills missing masks only. Uses extra VRAM.", "Off|Reactive|Composition|Both");

            group = "Frame rate and pacing";
            Add("FrameRate", "FPS cap", "Includes generated frames. Choose 20–1000 FPS or 0 for uncapped. We recommend 60. F10 Auto follows the display.", "Profile|60|Uncapped");
            Add("FrameGen", "Frame generation", "FSR 2× prefers FSR 4 and falls back to FSR 3.1. F9 shows the active version and counts extra frames separately.", "Off|FSR 2x");
            Add("FgScheduler", "Frame pacing", "Immediate presents as soon as possible. Smooth evens out delivery. Smooth+ follows game timing and needs a restart. Both can add input delay. EngineHook applies the FPS cap before input with no presentation buffer.", "Immediate|Smooth|Smooth+|EngineHook");
            Add("AntiLag", "AMD Anti-Lag 2", "Available with frame generation off or set to FSR 2×.");

            group = "HDR";
            Add("Hdr", "HDR output", "Auto follows Windows HDR for native HDR scenes. On also puts an SDR game on an HDR display at paper white. Restart for native HDR after an SDR start.", "Auto|Off|On");
            Add("HdrMapper", "HDR tone mapper", "Game keeps the original look. PhotopicDRT, Vanilla+ and PsychoV map the full scene range to this display. Neutral only softens the game's highlights.", HdrMappers);
            Add("HdrPeak", "HDR peak (nits)", "Auto reads the current display. Override only if Windows reports the wrong peak brightness.", HdrPeaks);
            Add("HdrGame", "Scene white (nits)", "Adjust scene brightness independently of the interface. 203 nits is the reference.", HdrWhites);
            Add("HdrUi", "UI white (nits)", "Set the brightness of separate menus, HUD and overlays on HDR displays.", HdrWhites);

            page = Section.Picture;
            group = "Reflections";
            Add("RayRegeneration", "FSR Ray Regeneration", "Requires FSR 4 upscaling. Request experimental denoising on supported reflections at launch.");
            Add("RayScope", "Reflection surfaces", "Also applies to F10. Water is experimental and may look softer.", "Auto|All|Opaque|Water|Glass");

            Add("RayRaw", "Beer raw reflections", "Requires FSR Ray Regeneration on opaque surfaces. Water and glass alone cannot use Beer.");
            Add("RayResolution", "Beer reflection resolution", "Full denoises opaque reflections at render size and uses more VRAM. Ray count stays fixed.", "Half|Full");
            Add("RayRough", "Beer rough surfaces", "Stabilize rough reflections with Beer. Uses extra VRAM.");

            group = "Camera and image";
            Add("D_motion_blur", "Motion blur", "Blur moving objects and camera motion.", "Profile|off|on");
            Add("Vignette", "Vignette", "Darken the edges of the frame.");
            Add("DepthOfField", "Depth of field", "Turn off to remove foreground and background focus blur. Motion blur is controlled separately.");
            Add("D_upscaler_sharpening", "Sharpening", "Adjust detail after upscaling.", "Profile|off|0.1|0.2|0.3|0.4|0.5|0.6|0.7|0.8|0.9|1.0");
            Add("D_exposure", "Exposure", "Adjust scene exposure in stops. Menus and HUD keep their original brightness.", "Profile|-1.0|-0.75|-0.5|-0.25|0.0|+0.25|+0.5|+0.75|+1.0");

            page = Section.World;
            group = "Starting point";
            Add("Console", "Console profile", "Choose a starting profile or reapply it to replace all title graphics choices.", "PS5 Pro|Series X|Series S");
            group = "Geometry and textures";
            Add("D_texture_streaming_quality", "Texture streaming", "Control the quality of streamed textures.", quality);
            Add("TextureFilter", "Texture filtering", "Sharpen roads, floors and walls seen at a shallow angle. Game keeps the original 2x to 8x.", "16x|8x|4x|2x|Game");
            Add("TextureBias", "Texture sharpness", "How sharp textures are when upscaling. Match output aims for the detail of your output resolution. Full is the game's own setting and can make skin and wet surfaces look glossy.", "Off|Match output|Full");
            Add("D_lod_scale", "World detail", "Adjust the distance at which geometry simplifies.", "Profile|0.5|0.75|1|1.5");
            Add("D_small_cull_threshold", "Small objects", "Lower values keep more small objects in view.", "Profile|0|1|2|4");
            group = "Lighting and shadows";
            Add("D_directional_shadow_quality", "Shadows", "Directional shadow quality.", quality);
            Add("D_reflection_quality", "Reflections", "Quality of reflected scenes.", quality);
            Add("D_global_illumination_quality", "Global illumination", "Quality of indirect light.", quality);
            Add("D_rt_directional_shadows", "Ray-traced sun shadows", "Quality of shadows cast by sunlight.", quality);
            Add("D_rt_dynamic_shadows", "Ray-traced moving shadows", "Enable shadows on moving objects.", "Profile|off|on");
            group = "Atmosphere and effects";
            Add("D_volumetrics_quality", "Volumetrics", "Set both fog lighting and raymarch quality. Reset graphics settings in the game to apply. F10 can adjust them separately.", quality);
            Add("D_particle_quality", "Particles", "Quality of particle effects.", quality);
            Add("D_hair_gpu_memory_budget", "Hair", "Graphics memory budget for hair.", quality);

            group = "Weather";
            Add("Weather", "Dynamic weather", "Seasonal applies VINT's cycle fixes. Varied uses Beer weather spells outside missions. Off leaves the story schedule intact.", "Seasonal|Varied|Off");
            Add("WeatherVariance", "Weather variance", "Choose the variation in Beer weather spells. Only applies to Varied.", "Low|Medium|High|Extreme");
            Add("RainFix", "Rain fix", "Restore missing rain during wet weather in free roam.");

            page = Section.Controls;
            group = "Input";
            Add("Controls", "Input device", "Auto switches between controller and keyboard.", "Auto|Mouse and keyboard|Controller only");
            Add("Prompts", "Button icons", "Auto follows keyboard, mouse, Xbox and PlayStation input after a short delay. Select a layout to keep it fixed.", "Auto|Keyboard|PlayStation|Xbox");
            Add("FirstPerson", "First-person view", "Enable the first-person camera.");
            group = "DualSense";
            Add("DsStrength", "DualSense trigger strength", "Scale adaptive trigger resistance and vibration. Off releases the triggers.", "Strong|Medium|Weak|Off");
            Add("DsHaptics", "DualSense haptics", "Auto and Off keep ordinary rumble. On enables experimental audio haptics over USB or Bluetooth. USB needs a four-channel 48 kHz endpoint and takes priority.", "Auto|Off|On");
            group = "In-game panels";
            Add("Language", "Menu language", "Choose the language of VINT’s in-game menus. The game's own language is unchanged.",
                string.Join("|", GameLink.For("Language").Map.Keys));
            Add("Overlay", "Performance overlay", "On shows the compact panel. Expanded opens the full panel. Cycle with F9.", "Off|On|Expanded");
            Add("OverlayOpacity", "Background opacity", "F9, F10 and status panels. Text stays sharp.", "100%|90%|80%|70%|60%|50%|40%|30%|20%|10%|0%");
            Add("OverlayBlur", "Background blur", "Soften the game behind translucent panels. Choose less than 100% opacity to see the effect.");
            Add("Theme", "Overlay colour", "Choose the background and accent colours for F9 and F10. Warning colours stay the same.", "Purple|Slate|Midnight|Santos|Gold|Red|Synth");
            group = "Starting the game";
            Add("MenuGuide", "Show menu shortcuts before play", "Wait for confirmation before launching the game.");
            Add("Intro", "Intro videos", "Choose whether to show the opening videos.", "Skip|Play");

            // The Mods page draws these itself. They are listed here for Search.
            page = Section.Mods;
            group = "Mods";
            Add("ModMenu", "VISE loader", "Load ASI plugins, Luau scripts, the VISE menu and No Filter offline on Play.");
            Add("FullRendererCustomMods", "Custom VISE plugins and scripts", "Run enabled ASI plugins and Luau scripts. Use only code you trust.");
            Add("DirectDataMods", "Direct data mods", "Experimental. Use trusted data file replacements on Direct Play while the VISE loader is off.");

            page = Section.System;
            group = "Content";
            Add("Ultimate", "Ultimate Edition", "Enable Ultimate Edition content on the next launch.");
            Add("VintageViceCity", "Vintage Vice City Pack", "Enable the Vintage Vice City Pack on the next launch.");
            return all;
        }
    }
}
