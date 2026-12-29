using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;

namespace Vint.Launcher
{
    internal enum Section { Overview, Display, Picture, World, Controls, System, Experiments, Profiles, Tools, Search }

    // Stable wire values are shared with F10 and older five-slot exports.
    internal sealed class Option
    {
        internal readonly Section Page;
        internal readonly string Group, Key, Label, Help;
        internal readonly string[] Values;
        internal bool IsToggle => Values.Length == 2 && Values.Contains("Off") && Values.Contains("On");
        internal bool IsSlider => Key == "FrameRate" || Key == "D_upscaler_sharpening" || Key == "D_exposure";
        internal bool Portable => Key != "MenuGuide" && Key != "Theme";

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
            // Saved choices from builds that still offered these providers.
            if (Key == "Upscaler" && Regex.IsMatch(raw, "^(XeSS|DLSS)$", RegexOptions.IgnoreCase)) return "FSR";
            if (Key == "FrameGen" && Regex.IsMatch(raw, "^(ANR|DLSS)\\b", RegexOptions.IgnoreCase)) return "FSR 2x";
            if (Key == "HdrMapper" && Regex.IsMatch(raw, "^(RenoDX|RenoDRT)$", RegexOptions.IgnoreCase)) return "PhotopicDRT";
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
            void Add(string key, string title, string hint, string options = toggle) =>
                all.Add(new Option(page, group, key, title, hint, options));

            Add("Resolution", "Resolution", "Output size before any ultrawide override.", "Profile|Monitor|Game|4K|1440p|1080p|936p|720p");
            Add("Window", "Window mode", "Choose how the game fills your display.", "Borderless|Fullscreen|Windowed|Borderless (No Signal fix)");
            Add("Ultrawide", "Ultrawide", "Uses the optional ultrawide add-on.", "Off|Auto (this monitor)|2560x1080 (21:9)|3440x1440 (21:9)|3840x1600 (21:9)|5120x2160 (21:9)|3840x1080 (32:9)|5120x1440 (32:9)");

            group = "HDR";
            Add("Hdr", "HDR output", "Auto follows Windows HDR for native HDR scenes. On also puts an SDR game on an HDR display at paper white. Restart for native HDR after an SDR start.", "Auto|Off|On");
            Add("HdrMapper", "HDR tone mapper", "Game keeps the original look. PhotopicDRT, Vanilla+ and PsychoV map the full scene range to this display. Neutral only softens the game's highlights.", HdrMappers);
            Add("HdrPeak", "HDR peak (nits)", "Auto reads the current display. Override only if Windows reports the wrong peak brightness.", HdrPeaks);
            Add("HdrGame", "Scene white (nits)", "Adjust scene brightness independently of the interface. 203 nits is the reference.", HdrWhites);
            Add("HdrUi", "UI white (nits)", "Set the brightness of separate menus, HUD and overlays on HDR displays.", HdrWhites);

            group = "Frame pacing";
            Add("FrameRate", "FPS cap", "Includes generated frames. Type 1–1000 FPS, 0 for uncapped or Auto for 60.", "Profile|60|Uncapped");
            Add("FrameGen", "Frame generation", "FSR Auto selects FSR 4 on supported RX 9000 cards and FSR 3.1 on older cards. Check F10 for the active version.", "Off|FSR 2x|FSR 4 2x|FSR 3.1 2x|XeSS 2x|XeSS 3x|XeSS 4x|XeSS 3x (OptiScaler)|XeSS 4x (OptiScaler)");
            Add("FgScheduler", "Frame pacing", "Smooth buffers frames for steadier timing with generation off or FSR 2x. Smooth+ times each frame by when the game started it and needs no FPS cap. Both add input delay. Smooth can also be switched on in F10 while playing. Smooth+ needs a restart.", "Immediate|Smooth|Smooth+");
            Add("AntiLag", "AMD Anti-Lag 2", "Available with frame generation off or set to FSR 2×.");

            group = "Reconstruction";
            Add("Upscaler", "Upscaler", "Game uses the title’s renderer. With frame generation on, Game and Off use FSR.", "Profile|Game|FSR|Off");
            Add("FsrVersion", "FSR upscaling", "Auto requests FSR 4.1. Frame generation has its own version.", "Auto|4.1 (FSR 4)|3.1 (FSR 3)");
            Add("UpscaleQuality", "FSR preset", "Auto picks Native AA at 1080p, Quality at 1440p and Performance at 4K.", "Profile|Native|Quality|Balanced|Performance|Ultra Performance");

            page = Section.Picture;
            group = "Ray tracing";
            Add("RayRegeneration", "FSR Ray Regeneration", "Request AMD denoising for reflections at launch. Toggle live in F10 → Picture.");
            Add("RayScope", "Reflection surfaces", "Also applies to F10. Water is experimental and may look softer.", "Auto|All|Opaque|Water|Glass");

            Add("RayRaw", "Beer raw reflections", "Recover glossy edges on selected surfaces with Ray Regeneration. Opaque surfaces also use directional ray filtering.");
            Add("RayResolution", "Beer reflection resolution", "Full denoises opaque reflections at render size and uses more VRAM. Ray count stays fixed.", "Half|Full");
            Add("RayRough", "Beer rough surfaces", "Stabilize rough reflections with Beer. Uses extra VRAM.");
            Add("FsrMasks", "FSR temporal masks", "Estimate unstable shading and mixed motion. Uses extra VRAM.", "Off|Reactive|Composition|Both");

            group = "Camera and image adjustments";
            Add("D_motion_blur", "Motion blur", "Blur moving objects and camera motion.", "Profile|off|on");
            Add("Vignette", "Vignette", "Darken the edges of the frame.");
            Add("DepthOfField", "Depth of field", "Turn off to remove foreground and background focus blur. Motion blur is controlled separately.");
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

            group = "Weather";
            Add("Weather", "Dynamic weather", "Seasonal applies VINT's cycle fixes. Varied uses Beer weather spells outside missions. Off leaves the story schedule intact.", "Seasonal|Varied|Off");
            Add("WeatherVariance", "Weather variance", "Choose the variation in Beer weather spells. Only applies to Varied.", "Low|Medium|High|Extreme");
            Add("RainFix", "Rain fix", "Restore missing rain during wet weather in free roam. Toggle live in F10 under Picture.");

            page = Section.Controls;
            group = "Input";
            Add("Controls", "Input device", "Auto switches between controller and keyboard.", "Auto|Mouse and keyboard|Controller only");
            Add("Prompts", "Button icons", "Auto follows keyboard, mouse, Xbox and PlayStation input after a short delay. Select a layout to keep it fixed.", "Auto|Keyboard|PlayStation|Xbox");
            Add("DsStrength", "DualSense trigger strength", "Scale adaptive trigger resistance and vibration. Off releases the triggers.", "Strong|Medium|Weak|Off");
            Add("DsHaptics", "DualSense haptics", "Send game audio haptics to a supported DualSense over USB.", "Auto|Off|On");
            Add("DsTouchpad", "DualSense touchpad", "Map enables one-finger pan and two-finger pinch zoom. On adds D-pad swipes outside the map. Split adds right-side clicks for Options.", "Off|Map|On|Split");
            Add("FirstPerson", "First-person view", "Enable the first-person camera.");
            group = "In game";
            Add("MenuGuide", "Show menu shortcuts before play", "Wait for confirmation before launching the game.");
            Add("Overlay", "Performance overlay", "On shows the compact panel. Expanded opens the full panel. Cycle with F9 or View + Y.", "Off|On|Expanded");
            Add("OverlayOpacity", "Background opacity", "F9, F10 and status panels. Text stays sharp. FPS-only stays clear.", "100%|90%|80%|70%|60%|50%|40%|30%|20%|10%|0%");
            Add("OverlayBlur", "Background blur", "Soften the game behind translucent panels. Choose less than 100% opacity to see the effect.");
            Add("Theme", "Overlay colour", "Select the colour palette for in-game notices.", "Purple|Slate|Midnight|Santos|Gold|Red|Synth");
            Add("Intro", "Intro videos", "Choose whether to show the opening videos.", "Skip|Play");

            page = Section.System;
            group = "Hardware";
            Add("Console", "Console profile", "PS5 Pro uses Series X with LMB graphics defaults and Balanced upscaling on Auto. Detail overrides still apply.", "Profile|Series X|Series S|PS5 Pro");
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
            group = "Diagnostics";
            Add("CrashData", "GPU crash details", "Collect D3D12 device removal data locally.");
            Add("DebugMode", "Debug logging", "Collect extra timing and stack data. This can slow down play.");
            page = Section.Experiments;
            group = "Runtime V9";
            Add("V9Consolidate", "Runtime consolidation V2", "Bypass V8 structure reuse and descriptor cleanup, even if selected below.");
            Add("V9Submission", "Producer-side submission", "Build dependency summaries on recording workers before submission.");
            Add("V9Bursts", "Streaming burst management V2", "Adapt priority to resource age and GPU starvation.");
            Add("V9Landing", "Parallel texture landing V3", "Distribute independent texture landing work before publication.");
            Add("V9Geometry", "Native geometry and foliage V5", "Reuse compatible geometry work and simplify outdoor shaders.");
            Add("V9Local", "Local-light raymarching", "Optimise compatible local light programs.");
            Add("V9Classified", "Classified lighting gathers", "Reduce repeated work in classified tile gathers.");
            Add("V9Materials", "Lighting material evaluation", "Optimise compatible material evaluation.");
            Add("V9Spatial", "Opaque spatial reconstruction", "Reduce repeated spatial filter work.");
            Add("V9Glass", "Glass temporal reconstruction", "Optimise compatible glass history reconstruction.");
            Add("V9Checker", "Checkerboard reconstruction", "Optimise compatible checkerboard resolve work.");
            Add("V9Shadows", "Native shadows", "Optimise eligible shadow programs.");
            Add("V9Barriers", "Barrier consolidation", "Eliminate redundant synchronization where ordering permits.");
            Add("V9Profile", "Critical-path profiling V2", "Trace command group timing, shader changes and GPU work during captures.");
            group = "Runtime V8";
            Add("V8Consolidate", "Runtime consolidation", "Bypass V7 range merging, extra gate polls, family prediction and release indexing, and V6 duplicate remake checks.");
            Add("V8Bursts", "Streaming burst management", "Prioritise time-sensitive resource requests when streaming queues fill.");
            Add("V8Detile", "Parallel detiling V2", "Share independent texture conversion work across workers.");
            Add("V8Submission", "GPU submission continuity V3", "Prepare command list metadata earlier and publish ready groups in order.");
            Add("V8Cleanup", "Descriptor cleanup V2", "Reuse valid descriptor state while retiring completed slots.");
            Add("V8Geometry", "Native geometry and foliage V4", "Optimise compatible outdoor geometry and foliage programs.");
            Add("V8Local", "Native local-light gathering", "Optimise classified raymarched local-light work.");
            Add("V8Classified", "Native classified gathering", "Optimise compatible classified lighting gathers.");
            Add("V8Materials", "Native lighting materials", "Optimise compatible lighting material shading.");
            Add("V8Spatial", "Native opaque spatial filtering", "Optimise opaque spatial reconstruction.");
            Add("V8Glass", "Native glass temporal filtering", "Optimise glass temporal reconstruction.");
            Add("V8Checker", "Native checkerboard processing", "Optimise compatible checkerboard lighting work.");
            Add("V8Structures", "Persistent acceleration structure reuse", "Reuse validated acceleration structure work across compatible builds.");
            Add("V8Profile", "Critical-path profiling", "Record producer waits, queue state, workload and GPU samples for hitch analysis.");

            group = "Runtime V7";
            Add("V7Submission", "GPU starvation prevention V2", "Prepare watch ranges at list close and publish completed work in adaptive groups.");
            Add("V7Landing", "Parallel resource landing", "Overlap texture landing and preparation while preserving publication order.");
            Add("V7Slots", "Batched descriptor reclamation", "Batch cleanup of completed slots before returning them to the game.");
            Add("V7Indexed", "Indexed buffer processing V2", "Reuse dirty-range metadata when updating buffer views.");
            Add("V7Predictive", "Predictive pipeline readiness V2", "Prioritise late and related pipelines and report prediction coverage.");
            Add("V7Geometry", "Native geometry and foliage V3", "Optimise compatible outdoor mesh and material computations.");
            Add("V7Probes", "Native probe placement V3", "Optimise compatible lighting probe computations.");
            Add("V7Gathers", "Native lighting gathers V3", "Optimise compatible lighting gathers.");
            Add("V7Opaque", "Opaque reconstruction V3", "Optimise opaque reconstruction shaders.");
            Add("V7Glass", "Glass reconstruction V3", "Optimise glass reconstruction shaders.");
            Add("V7Resolve", "Temporal resolve V3", "Optimise compatible temporal resolve work.");
            Add("V7Attribution", "GPU workload attribution V2", "Rotate pipeline sampling during play profiles, including Lightweight. Turn off for timing without extra queries.");

            group = "Runtime V6";
            Add("V6Reclaim", "Incremental resource reclamation", "Spread idle view scans across frames and release completed upload buffers on a bounded worker queue.");
            Add("V6Publication", "Descriptor and texture publication", "Prepare texture layouts on two workers and coalesce descriptor updates before submission.");
            Add("V6Indexed", "Indexed buffer processing", "Group watched ranges by length to narrow searches for overlapping writes.");
            Add("V6Geometry", "Native geometry and foliage V2", "Use reviewed wind mesh paths and packed geometry operations.");
            Add("V6Probes", "Native probe placement", "Select compatible native probe placement passes.");
            Add("V6Gathers", "Native lighting gathers", "Prepare supported lighting gathers independently of probe placement.");
            Add("V6Opaque", "Opaque ray reconstruction", "Use compatible native opaque reconstruction passes.");
            Add("V6Glass", "Glass ray reconstruction", "Use compatible native glass reconstruction passes.");
            Add("V6Resolve", "Temporal resolve batching", "Group compatible temporal resolves in recorded order.");
            Add("V6Predictive", "Predictive pipeline readiness", "Learn first demands and late pipelines to prioritise work on later runs.");
            Add("V6Classification", "GPU workload classification", "Classify sampled pipeline spans in Detailed or Hitch capture mode or with V4 pipeline profiling.");
            Add("V6Producers", "Producer starvation diagnostics", "Measure list recording, queue delays, and idle submissions during capture.");

            group = "Runtime V5";
            Add("V5Submission", "GPU starvation prevention", "Prioritise ready queue work under low occupancy and reduce completion delays.");
            Add("V5Geometry", "Native foliage and geometry", "Use targeted mesh and depth paths for supported outdoor shaders.");
            Add("V5Resources", "Resource preparation", "Prepare texture layouts off-thread and reuse detiled rows before ordered publication.");
            Add("V5Lighting", "Native lighting and reconstruction", "Use compatible native probe and gather paths and batch eligible reconstruction work.");
            Add("V5Structures", "Acceleration structure reuse", "Reuse matching ray-tracing build work within a compatible batch.");
            Add("V5Diagnostics", "Rendering diagnostics", "Record skipped rendering commands, pipeline identity and rejection reasons during capture.");
            Add("V5Profile", "GPU starvation profiling", "Record queue occupancy, submission waits and preparation timings during a play capture.");
            Add("V5Mode", "Profiling mode", "Requires GPU starvation profiling. Detailed samples pipelines. Hitch capture adds detail after a long frame or marker. Leave V4 pipeline profiling off for a lightweight run.", "Lightweight|Detailed|Hitch capture");

            group = "Runtime V4";
            Add("V4Geometry", "Geometry reuse", "Reduce repeated indexed buffer work during draw recording.");
            Add("V4Submission", "Submission scheduling", "Release completed batches sooner under queue pressure. Keeps resource and signal order.");
            Add("V4Lighting", "Lighting and ray tracing", "Reuse acceleration structure sizing and matching geometry preparation work.");
            Add("V4Textures", "Texture publication", "Prepare texture uploads ahead of submission while retaining publication order.");
            Add("V4Streaming", "Adaptive streaming V4", "Give ageing requests more decode capacity and retire V3 read merging while active.");
            Add("V4Profile", "GPU pipeline profiling", "Sample individual graphics and compute pipelines during capture. Additional timestamps can affect performance.");

            group = "Runtime V3";
            Add("V3Profile", "GPU pass profiling", "Collect grouped GPU timestamps during play capture. Queries add overhead.");
            Add("V3Textures", "Texture preparation", "Plan texture layouts during reads and batch compatible uploads.");
            Add("V3Streaming", "Adaptive streaming", "Combine adjacent reads and adjust decode concurrency under frame pressure.");
            Add("V3Compute", "Async compute", "Allow separate graphics and compute queues. Uses five title render workers to keep compute available.");
            Add("V3Pacing", "Adaptive pacing V3", "Refine uncapped Smooth pacing and sample display timing. Leave frame generation off.");

            group = "Runtime V2";
            Add("V2Relay", "Completion relay", "Reuse the V1 completion path while keeping writes and signals in order.");
            Add("V2Composition", "SDR composition", "Combine a matching SDR scene and HUD in one draw. HDR and unsupported planes keep the original path.");
            Add("V2Buffers", "Incremental buffer processing", "Reuse unchanged buffer bindings and prepare larger updates on a worker.");
            Add("V2Streaming", "Adaptive streaming", "Add reserve workers when storage requests wait too long. Limited by RAM and CPU capacity.");
            Add("V2Textures", "Texture preparation", "Reuse texture upload layouts across matching streamed mips.");
            Add("V2Submission", "Submission scheduling", "Retire smaller batches when the list limit blocks new submissions.");
            Add("V2Pacing", "Adaptive pacing", "Adjust buffering to the uncapped render rate. Select Smooth pacing and Uncapped FPS with frame generation off or supported buffered FSR 2x.");
            Add("V2Profile", "Extended profiling", "Record GPU list timings, queue idle time, storage, buffer and pacing counters with Shift+F9. Timing adds overhead.");
            group = "Runtime performance";
            Add("RuntimeV1", "Runtime V1", "Test memory comparison, completion, direct mip reads, streaming and two-plane SDR composition together. Shift+F9 starts or saves a performance profile. Restart the game to apply.");
            group = "Frame pacing";
            Add("FgReserve", "FSR pacing reserve", "Hold early frames for up to 4 ms to reduce jitter. May add input delay. Requires an FPS cap, Smooth pacing and FSR 2x on the AMD swap chain. Switch live in F10.");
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
