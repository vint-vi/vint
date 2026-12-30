using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;

namespace Vint.Launcher
{
    // Sidebar and bumper order. Settings pages stay contiguous, from Display to
    // Experiments. Mods is drawn from the files on disk.
    internal enum Section { Overview, Profiles, Display, Picture, World, Controls, Mods, System, Experiments, Tools, Search }

    // Stable wire values are shared with F10 and older five-slot exports.
    internal sealed class Option
    {
        internal readonly Section Page;
        internal readonly string Group, Key, Label, Help;
        internal readonly string[] Values;
        // Runner switches (without VINT_) that one combined Runtime choice sets.
        internal readonly string[] Switches;
        internal bool IsToggle => Values.Length == 2 && Values.Contains("Off") && Values.Contains("On");
        internal bool IsSlider => Key == "FrameRate" || Key == "D_upscaler_sharpening" || Key == "D_exposure";
        internal bool Portable => Key != "MenuGuide" && Key != "Theme";

        private Option(Section page, string group, string key, string label, string help, string choices, string switches)
        {
            Page = page;
            Group = group;
            Key = key;
            Label = label;
            Help = help;
            Values = choices.Split('|');
            Switches = switches?.Split(' ');
        }

        internal string Read(string value)
        {
            var raw = (value ?? "").Trim().TrimStart('★').TrimStart();
            if (Key == "UpscaleQuality" && (raw.Equals("Ultra Quality", StringComparison.OrdinalIgnoreCase)
                || raw.Equals("Native AA", StringComparison.OrdinalIgnoreCase))) return "Native";
            // Saved choices from builds that still offered these providers.
            if (Key == "Upscaler" && Regex.IsMatch(raw, "^(XeSS|DLSS)$", RegexOptions.IgnoreCase)) return "FSR";
            if (Key == "FrameGen" && Regex.IsMatch(raw, "^(ANR|DLSS)\\b", RegexOptions.IgnoreCase)) return "FSR 2x";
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
            if (Key == "StreamBudget" && Regex.IsMatch(raw, @"^[0-9]{1,6}(?:\s*MB)?$", RegexOptions.IgnoreCase))
                return Regex.Match(raw, @"^[0-9]+").Value + " MB";
            return Values.FirstOrDefault(x => string.Equals(raw, x, StringComparison.OrdinalIgnoreCase));
        }

        internal string Caption(string value)
        {
            if (Key == "NativeBlur" && value == "On") return "Native";
            if (Key == "NativeMeshAllocation" && value == "On") return "Early allocation";
            if (Key == "NativeResolved" && value == "On") return "View indices";
            if (Key == "NativeMeshConstants" && value == "On") return "Restore after draw";
            if (Key == "NativeZeroTests" && value == "On") return "Pairs";
            if (Key == "NativeMarch" && value == "On") return "Reuse inputs";
            if (Key == "NativeGather" && value == "On") return "Shader and batch";
            if (Key == "Prompts" && value == "PlayStation") return "PS5 (PlayStation)";
            if (value == "Profile") return "Auto";
            if (Key == "FrameRate" && int.TryParse(value, out _)) return value + " FPS";
            if (Key == "UpscaleQuality" && value == "Native") return "Native AA";
            if (Key == "FrameGen" && value == "FSR 2x") return "FSR 2x (Auto)";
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
            if (Key == "FsrVersion" && value == "4.1 (FSR 4)") return "FSR 4.1";
            if (Key == "FsrVersion" && value == "3.1 (FSR 3)") return "FSR 3.1";
            if (Key == "D_upscaler_sharpening" && value == "off") return "Off";
            if (Key.StartsWith("D_") && !string.IsNullOrEmpty(value)) return char.ToUpperInvariant(value[0]) + value.Substring(1);
            return value;
        }

        internal bool Matches(string query)
        {
            var haystack = string.Join(" ", Page, Group, Label, Key.Replace('_', ' '), Help, string.Join(" ", Values));
            if (Key == "FrameRate") haystack += " frame rate limit";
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
            void Add(string key, string title, string hint, string options = toggle, string switches = null) =>
                all.Add(new Option(page, group, key, title, hint, options, switches));

            Add("Resolution", "Resolution", "Output size before any ultrawide override.", "Profile|Monitor|Game|4K|1440p|1080p|936p|720p");
            Add("Window", "Window mode", "Choose how the game fills your display.", "Borderless|Fullscreen|Windowed|Borderless (No Signal fix)");
            Add("Ultrawide", "Ultrawide", "Uses the optional ultrawide add-on.", "Off|Auto (this monitor)|2560x1080 (21:9)|3440x1440 (21:9)|3840x1600 (21:9)|5120x2160 (21:9)|3840x1080 (32:9)|5120x1440 (32:9)");

            group = "Upscaling";
            Add("Upscaler", "Upscaler", "Game uses the title’s renderer. With frame generation on, Game and Off use FSR.", "Profile|Game|FSR|Off");
            Add("FsrVersion", "FSR upscaling", "Auto requests FSR 4.1. Frame generation has its own version.", "Auto|4.1 (FSR 4)|3.1 (FSR 3)");
            Add("UpscaleQuality", "FSR preset", "Auto picks Balanced on PS5 Pro. Other consoles use Native AA at 1080p, Quality at 1440p and Performance at 4K.", "Profile|Native|Quality|Balanced|Performance|Ultra Performance");
            Add("FsrMasks", "FSR temporal masks", "Estimate unstable shading and mixed motion. Uses extra VRAM.", "Off|Reactive|Composition|Both");

            group = "Frame rate and pacing";
            Add("FrameRate", "FPS cap", "Includes generated frames. Type 1–1000 FPS, 0 for uncapped or Auto for 60.", "Profile|60|Uncapped");
            Add("FrameGen", "Frame generation", "FSR Auto selects FSR 4 on supported RX 9000 cards and FSR 3.1 on older cards. Check F10 for the active version.", "Off|FSR 2x|FSR 4 2x|FSR 3.1 2x|XeSS 2x|XeSS 3x|XeSS 4x|XeSS 3x (OptiScaler)|XeSS 4x (OptiScaler)");
            Add("FgScheduler", "Frame pacing", "Smooth buffers frames for steadier timing with generation off or FSR 2x. Smooth+ times each frame by when the game started it and needs no FPS cap. Both add input delay. Smooth can also be switched on in F10 while playing. Smooth+ needs a restart.", "Immediate|Smooth|Smooth+");
            Add("AntiLag", "AMD Anti-Lag 2", "Available with frame generation off or set to FSR 2×.");

            group = "HDR";
            Add("Hdr", "HDR output", "Auto follows Windows HDR for native HDR scenes. On also puts an SDR game on an HDR display at paper white. Restart for native HDR after an SDR start.", "Auto|Off|On");
            Add("HdrMapper", "HDR tone mapper", "Game keeps the original look. PhotopicDRT, Vanilla+ and PsychoV map the full scene range to this display. Neutral only softens the game's highlights.", HdrMappers);
            Add("HdrPeak", "HDR peak (nits)", "Auto reads the current display. Override only if Windows reports the wrong peak brightness.", HdrPeaks);
            Add("HdrGame", "Scene white (nits)", "Adjust scene brightness independently of the interface. 203 nits is the reference.", HdrWhites);
            Add("HdrUi", "UI white (nits)", "Set the brightness of separate menus, HUD and overlays on HDR displays.", HdrWhites);

            page = Section.Picture;
            group = "Reflections";
            Add("RayRegeneration", "FSR Ray Regeneration", "Request AMD denoising for reflections at launch. Toggle live in F10 → Picture.");
            Add("RayScope", "Reflection surfaces", "Also applies to F10. Water is experimental and may look softer.", "Auto|All|Opaque|Water|Glass");

            Add("RayRaw", "Beer raw reflections", "Recover glossy edges on selected surfaces with Ray Regeneration. Opaque surfaces also use directional ray filtering.");
            Add("RayResolution", "Beer reflection resolution", "Full denoises opaque reflections at render size and uses more VRAM. Ray count stays fixed.", "Half|Full");
            Add("RayRough", "Beer rough surfaces", "Stabilize rough reflections with Beer. Uses extra VRAM.");

            group = "Camera and image";
            Add("D_motion_blur", "Motion blur", "Blur moving objects and camera motion.", "Profile|off|on");
            Add("Vignette", "Vignette", "Darken the edges of the frame.");
            Add("DepthOfField", "Depth of field", "Turn off to remove foreground and background focus blur. Motion blur is controlled separately.");
            Add("D_upscaler_sharpening", "Sharpening", "Adjust detail after upscaling.", "Profile|off|0.1|0.2|0.3|0.4|0.5|0.6|0.7|0.8|0.9|1.0");
            Add("D_exposure", "Exposure", "Adjust brightness around the game’s neutral value.", "Profile|-1.0|-0.75|-0.5|-0.25|0.0|+0.25|+0.5|+0.75|+1.0");

            page = Section.World;
            group = "Starting point";
            Add("Console", "Console profile", "Sets the graphics defaults behind every Auto choice. PS5 Pro uses its own detail settings and Balanced upscaling on Auto. Your choices below still apply.", "PS5 Pro|Series X|Series S");
            group = "Geometry and textures";
            Add("D_texture_detail", "Textures", "Set the highest available texture resolution.", "Profile|full|1 level down|2 levels down");
            Add("D_texture_streaming_quality", "Texture streaming", "Control the quality of streamed textures.", quality);
            Add("TextureFilter", "Texture filtering", "Sharpen roads, floors and walls seen at a shallow angle. Game keeps the original 2x to 8x.", "16x|8x|4x|2x|Game");
            Add("TextureBias", "Texture sharpness", "How sharp textures are when upscaling. Match output aims for the detail of your output resolution. Full is the game's own setting and can make skin and wet surfaces look glossy.", "Off|Match output|Full");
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

            group = "Weather";
            Add("Weather", "Dynamic weather", "Seasonal applies VINT's cycle fixes. Varied uses Beer weather spells outside missions. Off leaves the story schedule intact.", "Seasonal|Varied|Off");
            Add("WeatherVariance", "Weather variance", "Choose the variation in Beer weather spells. Only applies to Varied.", "Low|Medium|High|Extreme");
            Add("RainFix", "Rain fix", "Restore missing rain during wet weather in free roam. Toggle live in F10 under Picture.");

            page = Section.Controls;
            group = "Input";
            Add("Controls", "Input device", "Auto switches between controller and keyboard.", "Auto|Mouse and keyboard|Controller only");
            Add("Prompts", "Button icons", "Auto follows keyboard, mouse, Xbox and PlayStation input after a short delay. Select a layout to keep it fixed.", "Auto|Keyboard|PlayStation|Xbox");
            Add("FirstPerson", "First-person view", "Enable the first-person camera.");
            group = "DualSense";
            Add("DsStrength", "DualSense trigger strength", "Scale adaptive trigger resistance and vibration. Off releases the triggers.", "Strong|Medium|Weak|Off");
            Add("DsHaptics", "DualSense haptics", "Send game audio haptics to a supported DualSense over USB.", "Auto|Off|On");
            Add("DsTouchpad", "DualSense touchpad", "Map enables one-finger pan and two-finger pinch zoom. On adds D-pad swipes outside the map. Split adds right-side clicks for Options.", "Off|Map|On|Split");
            group = "In-game panels";
            Add("Overlay", "Performance overlay", "On shows the compact panel. Expanded opens the full panel. Cycle with F9 or View + Y.", "Off|On|Expanded");
            Add("OverlayOpacity", "Background opacity", "F9, F10 and status panels. Text stays sharp. FPS-only stays clear.", "100%|90%|80%|70%|60%|50%|40%|30%|20%|10%|0%");
            Add("OverlayBlur", "Background blur", "Soften the game behind translucent panels. Choose less than 100% opacity to see the effect.");
            Add("Theme", "Overlay colour", "Select the colour palette for in-game notices.", "Purple|Slate|Midnight|Santos|Gold|Red|Synth");
            group = "Starting the game";
            Add("MenuGuide", "Show menu shortcuts before play", "Wait for confirmation before launching the game.");
            Add("Intro", "Intro videos", "Choose whether to show the opening videos.", "Skip|Play");

            // The Mods page draws these two itself. They are listed here for Search.
            page = Section.Mods;
            group = "Mods";
            Add("ModMenu", "VISE loader", "Load ASI plugins, Luau scripts, the VISE menu and No Filter offline on Play.");
            Add("Mods", "Mods folder loader", "VINT's own loader for .dll and .asi files in the mods folder.");

            page = Section.System;
            group = "Hardware";
            Add("StreamBudget", "Streaming memory", "Auto adapts to available graphics memory on smaller GPUs.",
                "Auto|" + string.Join("|", Enumerable.Range(16,45).Select(i => (i * 100) + " MB")) + "|Game's own (6236 MB)");
            Add("CrashFix", "AMD compatibility fix", "Auto applies this workaround to RDNA 2.", "Auto|On (all AMD cards)|Off");
            group = "Shaders";
            Add("Compile", "Pipeline compilation", "Both modes learn pipelines for startup. Smooth can defer some draws. Complete waits for missing pipelines and can hitch.", "Complete|Smooth");
            Add("CompileThreads", "Compilation threads", "Control how many workers build shaders at startup.", "Auto|Max|Fewer|Few");
            Add("WaveWidth", "Shader wave width", "Auto lets VINT select the host wave size.", "Auto|32|64");
            group = "Content";
            Add("Ultimate", "Ultimate edition", "Use the configured edition settings.");
            group = "Diagnostics";
            Add("CrashData", "GPU crash details", "Collect D3D12 device removal data locally.");
            Add("DebugMode", "Debug logging", "Collect extra timing and stack data. This can slow down play.");
            page = Section.Experiments;
            group = "Runtime";
            Add("RuntimeSubmission", "Work submission", "Sends finished work to the graphics card sooner and in smaller groups.", toggle,
                "V2_RELAY V2_SUBMISSION V4_SUBMISSION V5_SUBMISSION V7_SUBMISSION V8_SUBMISSION V8_CONSOLIDATE V9_SUBMISSION");
            Add("RuntimeStreaming", "Asset streaming", "Puts late and urgent files first when many are requested at once.", toggle,
                "V2_STREAMING V3_STREAMING V4_STREAMING V8_BURSTS V9_BURSTS");
            Add("RuntimeTextures", "Texture preparation", "Prepares streamed textures on several threads before they are needed.", toggle,
                "V2_TEXTURES V3_TEXTURES V4_TEXTURES V5_RESOURCES V6_PUBLICATION V7_LANDING V8_DETILE V8_CONSOLIDATE V9_LANDING");
            Add("RuntimeBuffers", "Buffer updates", "Skips buffers that have not changed since the last draw.", toggle,
                "V2_BUFFERS V4_GEOMETRY V6_INDEXED V7_INDEXED V8_CONSOLIDATE");
            Add("RuntimeReclaim", "Memory clean-up", "Spreads the release of finished memory across frames.", toggle, "V6_RECLAIM V7_SLOTS");
            Add("RuntimePipelines", "Pipeline prediction", "Learns which pipelines arrive late and prepares them first next time.", toggle,
                "V6_PREDICTIVE V7_PREDICTIVE V8_CONSOLIDATE");
            Add("RuntimeBarriers", "Barrier grouping", "Removes repeated synchronisation between passes.", toggle, "V9_BARRIERS");
            Add("RuntimeRays", "Ray tracing preparation", "Reuses sizes and geometry when ray tracing structures are built.", toggle, "V4_LIGHTING");
            Add("RuntimeComposition", "Combined SDR output", "Draws the scene and HUD together on SDR displays.", toggle, "V2_COMPOSITION");
            Add("RuntimePacing", "Adaptive pacing", "Adjusts Smooth pacing to the current frame rate. Only applies without an FPS cap.", toggle, "V2_PACING V3_PACING");
            Add("RuntimeGeometry", "Outdoor geometry and foliage", "Faster shaders for terrain, plants and other outdoor meshes.", toggle,
                "V5_GEOMETRY V6_GEOMETRY V7_GEOMETRY V8_GEOMETRY V9_GEOMETRY");
            Add("RuntimeProbes", "Light probes", "Faster placement of the probes used for indirect light.", toggle, "V6_PROBES V7_PROBES");
            Add("RuntimeGathers", "Lighting gathers", "Faster collection of indirect light.", toggle, "V6_GATHERS V7_GATHERS V8_CLASSIFIED V9_CLASSIFIED");
            Add("RuntimeLocal", "Local lights", "Faster ray marching for lamps and other local lights.", toggle, "V8_LOCAL V9_LOCAL");
            Add("RuntimeMaterials", "Lighting materials", "Faster lighting on common materials.", toggle, "V8_MATERIALS V9_MATERIALS");
            Add("RuntimeOpaque", "Opaque reflections", "Faster reconstruction of reflections on solid surfaces.", toggle, "V6_OPAQUE V7_OPAQUE V8_SPATIAL V9_SPATIAL");
            Add("RuntimeGlass", "Glass reflections", "Faster reconstruction of reflections on glass.", toggle, "V6_GLASS V7_GLASS V8_GLASS V9_GLASS");
            Add("RuntimeResolve", "Temporal resolve", "Groups the passes that combine frames over time.", toggle, "V6_RESOLVE V7_RESOLVE");
            Add("RuntimeChecker", "Checkerboard lighting", "Faster reconstruction of checkerboard lighting.", toggle, "V8_CHECKER V9_CHECKER");
            Add("RuntimeShadows", "Shadows", "Faster versions of supported shadow shaders.", toggle, "V9_SHADOWS");
            Add("RuntimeRecording", "Recording detail", "What Shift+F9 collects. Lightweight has the least effect on speed. Detailed samples pipelines. Hitch capture adds detail after a long frame.", "Off|Lightweight|Detailed|Hitch capture",
                "V2_PROFILE V3_PROFILE V5_DIAGNOSTICS V5_PROFILE V6_CLASSIFICATION V6_PRODUCERS V7_ATTRIBUTION V8_PROFILE V9_PROFILE");
            Add("V8Structures", "Ray tracing structure reuse", "Skips rebuilding ray tracing structures that have not changed. Its effect in play has not been measured yet.");
            Add("V3Compute", "Async compute", "Runs compute work beside graphics and lowers the game to five render workers. It may hang the graphics card.");
            Add("RuntimeV1", "Direct copies and mip reads", "An early group of memory and storage shortcuts, kept for testing. No gain has been shown.");

            group = "Frame pacing";
            Add("FgReserve", "FSR pacing reserve", "Hold early frames for up to 4 ms to reduce jitter. May add input delay. Requires an FPS cap, Smooth pacing and FSR 2x on the AMD swap chain. Switch live in F10.");
            group = "Foliage";
            Add("TreeEdges", "Distant tree outline fix", "May remove the blocky outline around distant trees on AMD cards. Not proven in the game yet, and its effect on speed has not been measured. The affected shaders compile again after a change.");
            Add("TreeHold", "Keep distant trees longer", "Untested. Keeps the distant version of a tree until you are closer, which may stop trees vanishing before the detailed version appears. Both can be drawn for a moment. The affected shaders compile again after a change.");
            group = "Hybrid native renderer";
            Add("NativeBind", "Native compute bindings", "Prepare reusable binding layouts for compute shaders. Unsupported shaders use the standard binding path.");
            Add("NativeDepthTiles", "Native depth tiles", "Use a native shader for 4K alpha-transmission depth reduction. Unsupported shaders or dispatches use the standard path.");
            Add("NativeLighting", "Native lighting", "Specialise 4K screen probe activation on matching shaders. First launch may take several minutes to compile.");
            Add("NativeGather", "Native final gather", "Handwritten uses two native lighting shaders. Prefetch reads the first layer of four cells together. Shader only had one unexplained GPU hang.", "Off|On|Shader only|Batch only|Handwritten|Prefetch");
            Add("NativeTemporal", "Temporal GI reprojection", "Use a native 4K shader to combine current indirect lighting with reprojected history.");
            Add("NativeMasks", "Material mask generation", "Use a native 4K shader to classify materials and prepare normals, roughness and lighting flags.");
            Add("NativeWide", "Extended lighting trial", "Optimise 16 lighting shaders and enable parallel recording. First launch may take several minutes. Advanced switches take precedence.");
            Add("NativeMarch", "Ray marching", "Reuse depth samples across lanes in AMD ray marching shaders. Choose Shared depth + slices to group volume writes while keeping them in order.", "Off|On|Scalar loads|Guarded rows|Grouped constants|Shared depth|Shared depth + slices");
            Add("NativeLuminance", "Local exposure grid", "Use a native 4K shader to build the luminance grid for local exposure.");
            Add("NativeBlur", "Alpha transmission blur", "Filter the five 4K transmission levels horizontally and vertically. Wave rounding checks all samples before using an alternative half-precision rounding sequence.", "Off|On|Wave rounding");
            Add("NativeRadiance", "Probe radiance filter", "Use a native shader to filter screen probe lighting at 4K.");
            Add("NativeDisocclusion", "History rejection", "Use a native 4K shader to reject previously hidden pixels and compute history weights from depth, motion and material masks.");
            Add("NativeMeshRows", "Mesh constant reads", "Combine adjacent constant reads in selected mesh shaders on AMD GPUs. Out-of-range data uses the original reads.");
            Add("NativeMeshAllocation", "Mesh outputs", "Reserve space and export vertices earlier in selected AMD mesh shaders. Merged indices combines triangle writes. Choose Grouped counts to share output counts before vertex transforms in eight more shaders.", "Off|On|Early exports|More shaders|Merged indices|Grouped counts");
            Add("NativeReconstruction", "Ray-march reconstruction", "Reconstruct lighting from the original list of classified tiles using a native shader.");
            Add("NativeShadows", "Checkerboard shadows", "Group aligned light and shadow record reads in the AMD checkerboard pass.");
            Add("NativeTiled", "Tiled material lighting", "Share uniform light data in six tiled lighting shaders on supported AMD GPUs. Descriptor broadcasts only change when the heap workaround is active.");
            Add("NativePlacement", "AMD expression placement", "Move repeated probe calculations closer to their uses on AMD GPUs. Includes native probe specialisation when supported.");
            Add("NativeLightRecords", "Light record reads", "Group adjacent light fields in six AMD material shaders. Choose Include planes to group all four coefficients of each light plane.", "Off|Grouped reads|Include planes");
            Add("NativeResolved", "Resolve shader views", "Prepare view indices once for selected AMD shaders. Choose Direct reads to bind constant data separately when every access fits.", "Off|On|Constant offsets|Constant buffer|Direct reads");
            Add("NativeCompact", "Compact shader bindings", "Pass resource indices directly to native temporal GI, material masks and handwritten final gather. Requires at least one of those shaders.");
            Add("NativeConstants", "Constant buffer cache", "Share matching constant data within a command list. Changes to bindings or GPU writes invalidate reuse.");
            Add("NativeDeferred", "Water lighting", "Use the visible mip level directly for deferred water lighting when all three textures expose one level.");
            Add("NativeMeshConstants", "Direct mesh constants", "Read fixed mesh constants from their bound GPU range in eight AMD shaders. Choose Retain pipeline to reuse it while rechecking each command.", "Off|On|Retain pipeline");
            Add("NativePanelSource", "Direct overlay blur input", "Read the original frame for the first translucent panel when a 4K SDR copy preserves the same pixels.");
            Add("NativeZeroTests", "Zero checks in lighting", "Combine pairs of zero checks in selected AMD lighting shaders. Choose Chains to combine checks across several multiplications while preserving intermediate results.", "Off|On|Chains");
            Add("NativePlanePair", "Combined depth and stencil", "Copy compatible depth and stencil planes together on GPUs that support pixel shader stencil output.");
            Add("NativeTileOrder", "Tiled GI and masks", "Process compact temporal GI and material mask groups in 16 × 16 pixel tiles. Requires compact bindings and the corresponding shader.");
            Add("NativeRayClasses", "Ray value checks", "Test floating-point bit patterns directly for infinities and NaNs in five supported ray shaders.");
            Add("NativePanelUpload", "GPU-local performance panel", "Keep the expanded performance panel in CPU-visible graphics memory on supported 4K SDR systems. Falls back to normal uploads.");
            Add("NativeRayRoutes", "Shared ray traversal", "Combine mutually exclusive ray queries while keeping each lane’s original hit decisions and traversal cap. Works independently of Ray value checks.");
            Add("NativeProducts", "Legacy multiplication", "Remove redundant zero checks in selected AMD shaders only when the result is identical, including the sign of zero.");
            Add("NativeSharedGeometry", "Shared geometry uploads", "Send uploads to shared geometry buffers through the graphics queue to keep them in order with earlier draws.");
            Add("NativeOwner", "Native buffer reuse", "Skip repeated buffer scans when write tracking proves prior data is current. New writes still upload.");
            Add("NativeAudit", "Native pass diagnostics", "Compare bindings while using the standard values and log candidate passes. Logging may affect performance.");
            group = "Hustler-AMD";
            Add("HustlerProfiles", "Shader register tuning", "Tune work placement and buffer reads for selected lighting, mesh and compute programs. First use recompiles affected shaders.");
            Add("HustlerProbe", "Probe loop split", "Separate the remaining clear passes after a wave runs out of probe samples.");
            Add("HustlerConstants", "Constant buffer reuse", "Reuse eligible constant views and aligned copies while recording a command list.");
            Add("HustlerCounters", "Skip ray diagnostic writes", "Remove unused position counters in six ray shaders. Diagnostic builds keep the counters.");
            Add("HustlerGI", "GI history stability", "Blend nearby lighting on newly visible surfaces during the first eight frames. May soften fine detail.");
            Add("HustlerReflections", "Reflection stability", "Stabilise sparse reflection history and vary rough-surface noise over a longer cycle. May soften reflections in motion.");
            return all;
        }
    }
}
