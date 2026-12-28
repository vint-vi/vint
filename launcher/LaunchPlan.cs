using System;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;

namespace Vint.Launcher
{
    // Resolve launch settings. No files, registry, processes or environment
    // changes. A preview and the actual Play action resolve the same choices.
    internal sealed class LaunchPlan
    {
        internal readonly Values Env = new Values(), Game = new Values();
        internal readonly string Console, Resolution, Upscaler, Preset, Rate, Generation;
        internal readonly string Arguments;
        internal readonly bool UseOpti, FirstDred;

        internal LaunchPlan(Store store, Values s, Hardware hw, bool firstRun = false)
        {
            var e = Env;
            var g = Game;
            string Pick(string key, string fallback) => s[key] == "Profile" ? fallback : s[key];
            bool On(string key) => s[key] == "On";
            bool oldRadeon = hw.Generation == "RDNA2" || hw.Generation.StartsWith("RDNA3");
            foreach (string key in ("texture_detail lod_scale grass_lod small_cull_threshold volumetrics_quality directional_shadow_quality " +
                "reflection_quality particle_quality hair_gpu_memory_budget texture_streaming_quality rt_directional_shadows " +
                "rt_local_shadows rt_lod_light_shadows rt_dynamic_shadows bvh_quality global_illumination_quality motion_blur " +
                "taa ray_regeneration rain_fix vignette dof").Split(' ')) g[key] = "default";
            Console = Pick("Console", "Series X");
            bool pro = Console == "PS5 Pro";
            if (hw.Low && !pro)
            {
                g["texture_detail"] = "1 level down"; g["lod_scale"] = "0.75"; g["grass_lod"] = "0.5";
                g["volumetrics_quality"] = g["directional_shadow_quality"] = g["reflection_quality"] = "medium";
                g["hair_gpu_memory_budget"] = g["texture_streaming_quality"] = "low";
                g["global_illumination_quality"] = "medium";
            }
            if (oldRadeon && !pro) g["directional_shadow_quality"] = "medium";
            g["upscaler_sharpening"] = "0.4";
            foreach (var option in Option.All.Where(o => o.Key.StartsWith("D_")))
                if (s[option.Key] != "Profile") g[option.Key.Substring(2)] = s[option.Key];

            Rate = Pick("FrameRate", "60");
            Resolution = Pick("Resolution", "Monitor");
            if (Resolution == "Monitor") Resolution = hw.Height >= 2160 ? "Game" : hw.Height >= 1440 ? "1440p" : "1080p";
            Upscaler = Pick("Upscaler", "FSR");
            Preset = pro && s["UpscaleQuality"] == "Profile" ? "Balanced" : s["UpscaleQuality"];
            g["frame_rate"] = GameLink.ToGame("FrameRate", Rate);
            Generation = s["FrameGen"];
            g["ultrawide"] = GameLink.ToGame("Ultrawide", s["Ultrawide"], "off");
            var wide = g["ultrawide"];
            if (wide == "auto") wide = hw.Width > hw.Height * 1.85 ? hw.Width + "x" + hw.Height : "off";
            if (wide == "off") g["resolution"] = GameLink.ToGame("Resolution", Resolution);
            else
            {
                e["VINT_ULTRAWIDE_DLL"] = Path.Combine(store.Root, "ultrawide", "ultrawide-mod.dll");
                Resolution = wide;
            }
            g["scaling_mode"] = Upscaler == "Off" ? "1/1" : "default";
            if (Generation != "Off" && Upscaler != "FSR" && Upscaler != "XeSS")
            {
                if (Upscaler == "Off") Preset = "Native";
                Upscaler = "FSR";
            }
            e["VINT_UPSCALER"] = Upscaler == "FSR" || Upscaler == "XeSS" ? Upscaler.ToLowerInvariant() : "off";
            UseOpti = Generation.EndsWith("(OptiScaler)");
            if (Generation == "Off" || Generation.StartsWith("XeSS")) g["frame_generation"] = "off";
            bool fsrGeneration = Generation == "FSR 2x" || Generation == "FSR 4 2x" || Generation == "FSR 3.1 2x";
            if (fsrGeneration)
            {
                g["frame_generation"] = e["VINT_FRAME_GENERATION"] = "2x";
                g["frame_generator"] = e["VINT_FRAME_GENERATOR"] = "fsr";
                if (hw.Generation != "RDNA4") e["VINT_FSR_FG_VERSION"] = "3.1";
            }
            else if (Generation.StartsWith("XeSS"))
            {
                e["VINT_XESS_FG"] = Regex.Match(Generation, @"\d").Value;
                if (UseOpti) e["VINT_XESS_FG_UNCAPPED"] = "1";
            }
            else if (Generation.StartsWith("ANR"))
            {
                g["frame_generation"] = e["VINT_FRAME_GENERATION"] = Regex.Match(Generation, @"\dx").Value;
                g["frame_generator"] = e["VINT_FRAME_GENERATOR"] = "dlss";
                e["VINT_REFLEX"] = "off"; e["VINT_FG_LABEL"] = "ANR";
            }
            g["upscaler_mode"] = GameLink.ToGame("UpscaleQuality", Preset);
            g["fsr_version"] = Upscaler == "FSR" ? GameLink.ToGame("FsrVersion", s["FsrVersion"], "4.1")
                : Upscaler == "XeSS" ? "default" : "off";
            g["display_mode"] = e["VINT_DISPLAY_MODE"] = GameLink.ToGame("Window", s["Window"], "borderless");
            if (s["Window"].StartsWith("Borderless (")) e["VINT_BORDERLESS_SHORT"] = e["VINT_NO_TEARING"] = "1";
            e["VINT_CONTROLS"] = s["Controls"] == "Mouse and keyboard" ? "mnk" : s["Controls"] == "Controller only" ? "pad" : "auto";
            if (e["VINT_CONTROLS"] == "pad") e["VINT_MNK"] = "0";
            if (s["Prompts"] == "Keyboard" || s["Prompts"] == "Auto" && e["VINT_CONTROLS"] == "mnk") e["VINT_PROMPTS"] = "keys";
            else if (s["Prompts"] != "Auto") e["VINT_PROMPTS"] = s["Prompts"].ToLowerInvariant();

            if (s["DsStrength"] != "Strong") e["VINT_DS_TRIGGER_STRENGTH"] = s["DsStrength"].ToLowerInvariant();
            if (s["DsHaptics"] != "Auto") e["VINT_DS_HAPTICS"] = On("DsHaptics") ? "1" : "0";
            if (s["DsTouchpad"] != "Off") e["VINT_DS_TOUCHPAD"] = s["DsTouchpad"].ToLowerInvariant();

            if (s["FgScheduler"] == "Smooth") e["VINT_FG_SCHEDULER"] = "smooth";
            if (On("FgReserve")) e["VINT_FG_RESERVE"] = "1";
            if (On("AntiLag") && (Generation == "Off" || fsrGeneration)) e["VINT_ANTILAG2"] = "1";
            g["anti_lag"] = e.ContainsKey("VINT_ANTILAG2") ? "on" : "off";
            if (s["CrashFix"] == "On (all AMD cards)" || s["CrashFix"] == "Auto" && hw.Generation == "RDNA2")
            {
                e["VINT_HEAP_FIRST_LANE"] = "1";
                e["VINT_MESH_COUNTS"] = "exact";
            }
            else if (s["CrashFix"] == "Off") e["VINT_HEAP_FIRST_LANE"] = "0";

            e["VINT_TITLE_PRIO_CLAMP"] = e["VINT_MEMORY_ORPHANS"] = "1";
            // Warm house walk, baseline 4. ApplyOverrides runs last.
            e["VINT_COPY_ON_GRAPHICS"] = "0";
            e["VINT_GRAPHICS_UPLOAD_KIB"] = "16384";
            e["VINT_LOCAL_UPLOAD_MIB"] = "128";
            e["VINT_UPLOAD_SPANS"] = e["VINT_VRAM_PACK"] = "1";
            e["VINT_SPLIT_RECORDERS"] = e["VINT_PRIMARY_RECORDERS"] = "1";
            e["VINT_KEPT_MIPS_ADAPTIVE"] = e["VINT_DESCRIPTOR_FAST"] = "1";
            if (On("V9Consolidate")) e["VINT_V9_CONSOLIDATE"] = "1";
            if (On("V9Submission")) e["VINT_V9_SUBMISSION"] = "1";
            if (On("V9Bursts")) e["VINT_V9_BURSTS"] = "1";
            if (On("V9Landing")) e["VINT_V9_LANDING"] = "1";
            if (On("V9Geometry")) e["VINT_V9_GEOMETRY"] = "1";
            if (On("V9Local")) e["VINT_V9_LOCAL"] = "1";
            if (On("V9Classified")) e["VINT_V9_CLASSIFIED"] = "1";
            if (On("V9Materials")) e["VINT_V9_MATERIALS"] = "1";
            if (On("V9Spatial")) e["VINT_V9_SPATIAL"] = "1";
            if (On("V9Glass")) e["VINT_V9_GLASS"] = "1";
            if (On("V9Checker")) e["VINT_V9_CHECKER"] = "1";
            if (On("V9Shadows")) e["VINT_V9_SHADOWS"] = "1";
            if (On("V9Barriers")) e["VINT_V9_BARRIERS"] = "1";
            if (On("V9Profile")) e["VINT_V9_PROFILE"] = "1";
            if (On("V8Consolidate")) e["VINT_V8_CONSOLIDATE"] = "1";
            if (On("V8Bursts")) e["VINT_V8_BURSTS"] = "1";
            if (On("V8Detile")) e["VINT_V8_DETILE"] = "1";
            if (On("V8Submission")) e["VINT_V8_SUBMISSION"] = "1";
            if (On("V8Cleanup")) e["VINT_V8_CLEANUP"] = "1";
            if (On("V8Geometry")) e["VINT_V8_GEOMETRY"] = "1";
            if (On("V8Local")) e["VINT_V8_LOCAL"] = "1";
            if (On("V8Classified")) e["VINT_V8_CLASSIFIED"] = "1";
            if (On("V8Materials")) e["VINT_V8_MATERIALS"] = "1";
            if (On("V8Spatial")) e["VINT_V8_SPATIAL"] = "1";
            if (On("V8Glass")) e["VINT_V8_GLASS"] = "1";
            if (On("V8Checker")) e["VINT_V8_CHECKER"] = "1";
            if (On("V8Structures")) e["VINT_V8_STRUCTURES"] = "1";
            if (On("V8Profile")) e["VINT_V8_PROFILE"] = "1";
            if (On("V7Submission")) e["VINT_V7_SUBMISSION"] = "1";
            if (On("V7Landing")) e["VINT_V7_LANDING"] = "1";
            if (On("V7Slots")) e["VINT_V7_SLOTS"] = "1";
            if (On("V7Indexed")) e["VINT_V7_INDEXED"] = "1";
            if (On("V7Predictive")) e["VINT_V7_PREDICTIVE"] = "1";
            if (On("V7Geometry")) e["VINT_V7_GEOMETRY"] = "1";
            if (On("V7Probes")) e["VINT_V7_PROBES"] = "1";
            if (On("V7Gathers")) e["VINT_V7_GATHERS"] = "1";
            if (On("V7Opaque")) e["VINT_V7_OPAQUE"] = "1";
            if (On("V7Glass")) e["VINT_V7_GLASS"] = "1";
            if (On("V7Resolve")) e["VINT_V7_RESOLVE"] = "1";
            if (On("V7Attribution")) e["VINT_V7_ATTRIBUTION"] = "1";
            if (On("V6Reclaim")) e["VINT_V6_RECLAIM"] = "1";
            if (On("V6Publication")) e["VINT_V6_PUBLICATION"] = "1";
            if (On("V6Indexed")) e["VINT_V6_INDEXED"] = "1";
            if (On("V6Geometry")) e["VINT_V6_GEOMETRY"] = "1";
            if (On("V6Probes")) e["VINT_V6_PROBES"] = "1";
            if (On("V6Gathers")) e["VINT_V6_GATHERS"] = "1";
            if (On("V6Opaque")) e["VINT_V6_OPAQUE"] = "1";
            if (On("V6Glass")) e["VINT_V6_GLASS"] = "1";
            if (On("V6Resolve")) e["VINT_V6_RESOLVE"] = "1";
            if (On("V6Predictive")) e["VINT_V6_PREDICTIVE"] = "1";
            if (On("V6Classification")) e["VINT_V6_CLASSIFICATION"] = "1";
            if (On("V6Producers")) e["VINT_V6_PRODUCERS"] = "1";
            if (On("V5Submission")) e["VINT_V5_SUBMISSION"] = "1";
            if (On("V5Geometry")) e["VINT_V5_GEOMETRY"] = "1";
            if (On("V5Resources")) e["VINT_V5_RESOURCES"] = "1";
            if (On("V5Lighting")) e["VINT_V5_LIGHTING"] = "1";
            if (On("V5Structures")) e["VINT_V5_STRUCTURES"] = "1";
            if (On("V5Diagnostics")) e["VINT_V5_DIAGNOSTICS"] = "1";
            if (On("V5Profile")) e["VINT_V5_PROFILE"] = "1";
            if (On("V5Profile") && s["V5Mode"] != "Lightweight")
                e["VINT_V5_MODE"] = s["V5Mode"] == "Detailed" ? "detailed" : "hitch";
            if (On("V4Geometry")) e["VINT_V4_GEOMETRY"] = "1";
            if (On("V4Submission")) e["VINT_V4_SUBMISSION"] = "1";
            if (On("V4Lighting")) e["VINT_V4_LIGHTING"] = "1";
            if (On("V4Textures")) e["VINT_V4_TEXTURES"] = "1";
            if (On("V4Streaming")) e["VINT_V4_STREAMING"] = "1";
            if (On("V4Profile")) e["VINT_V4_PROFILE"] = "1";
            if (On("V3Profile")) e["VINT_V3_PROFILE"] = "1";
            if (On("V3Textures")) e["VINT_V3_TEXTURES"] = "1";
            if (On("V3Streaming")) e["VINT_V3_STREAMING"] = "1";
            if (On("V3Compute")) e["VINT_V3_COMPUTE"] = "1";
            if (On("V3Pacing")) e["VINT_V3_PACING"] = "1";
            if (On("V2Relay")) e["VINT_V2_RELAY"] = "1";
            if (On("V2Composition")) e["VINT_V2_COMPOSITION"] = "1";
            if (On("V2Buffers")) e["VINT_V2_BUFFERS"] = "1";
            if (On("V2Streaming")) e["VINT_V2_STREAMING"] = "1";
            if (On("V2Textures")) e["VINT_V2_TEXTURES"] = "1";
            if (On("V2Submission")) e["VINT_V2_SUBMISSION"] = "1";
            if (On("V2Pacing")) e["VINT_V2_PACING"] = "1";
            if (On("V2Profile")) e["VINT_V2_PROFILE"] = "1";
            if (On("RuntimeV1")) e["VINT_RUNTIME_V1"] = "1";
            if (On("NativeBind")) e["VINT_NATIVE_BIND"] = "1";
            if (On("NativeDepthTiles")) e["VINT_NATIVE_DEPTH_TILES"] = "1";
            if (On("NativeLighting")) e["VINT_NATIVE_LIGHTING"] = "1";
            if (On("NativeGather")) e["VINT_NATIVE_GATHER"] = "1";
            else if (s["NativeGather"] == "Shader only") e["VINT_NATIVE_GATHER"] = "2";
            else if (s["NativeGather"] == "Batch only") e["VINT_NATIVE_GATHER"] = "3";
            else if (s["NativeGather"] == "Handwritten") e["VINT_NATIVE_GATHER"] = "5";
            else if (s["NativeGather"] == "Prefetch") e["VINT_NATIVE_GATHER"] = "6";
            if (On("NativeTemporal")) e["VINT_NATIVE_TEMPORAL"] = "1";
            if (On("NativeMasks")) e["VINT_NATIVE_MASKS"] = "1";
            if (On("NativeMarch")) e["VINT_NATIVE_MARCH"] = "1";
            else if (s["NativeMarch"] == "Scalar loads") e["VINT_NATIVE_MARCH"] = "2";
            else if (s["NativeMarch"] == "Guarded rows") e["VINT_NATIVE_MARCH"] = "3";
            else if (s["NativeMarch"] == "Grouped constants") e["VINT_NATIVE_MARCH"] = "4";
            else if (s["NativeMarch"] == "Shared depth") e["VINT_NATIVE_MARCH"] = "5";
            else if (s["NativeMarch"] == "Shared depth + slices") e["VINT_NATIVE_MARCH"] = "6";
            if (On("NativeDisocclusion")) e["VINT_NATIVE_DISOCCLUSION"] = "1";
            if (On("NativeBentAO")) e["VINT_NATIVE_BENT_AO"] = "1";
            if (On("NativeMeshRows")) e["VINT_NATIVE_MESH_ROWS"] = "1";
            if (On("NativeMeshAllocation")) e["VINT_NATIVE_MESH_ALLOCATION"] = "1";
            else if (s["NativeMeshAllocation"] == "Early exports") e["VINT_NATIVE_MESH_ALLOCATION"] = "2";
            else if (s["NativeMeshAllocation"] == "More shaders") e["VINT_NATIVE_MESH_ALLOCATION"] = "3";
            else if (s["NativeMeshAllocation"] == "Merged indices") e["VINT_NATIVE_MESH_ALLOCATION"] = "4";
            else if (s["NativeMeshAllocation"] == "Grouped counts") e["VINT_NATIVE_MESH_ALLOCATION"] = "5";
            if (On("NativeLuminance")) e["VINT_NATIVE_LUMINANCE"] = "1";
            if (On("NativeBlur")) e["VINT_NATIVE_BLUR"] = "1";
            else if (s["NativeBlur"] == "Wave rounding") e["VINT_NATIVE_BLUR"] = "3";
            if (On("NativeRadiance")) e["VINT_NATIVE_RADIANCE"] = "1";
            if (On("NativeReconstruction")) e["VINT_NATIVE_RECONSTRUCTION"] = "1";
            if (On("NativeShadows")) e["VINT_NATIVE_SHADOWS"] = "1";
            if (On("NativeTiled")) e["VINT_NATIVE_TILED"] = "1";
            if (On("NativePlacement")) e["VINT_NATIVE_PLACEMENT"] = "1";
            if (On("NativeLightRecords")) e["VINT_NATIVE_LIGHT_RECORDS"] = "1";
            else if (s["NativeLightRecords"] == "Grouped reads") e["VINT_NATIVE_LIGHT_ROWS"] = "1";
            else if (s["NativeLightRecords"] == "Include planes") e["VINT_NATIVE_LIGHT_ROWS"] = "3";
            if (On("NativeResolved")) e["VINT_NATIVE_RESOLVED"] = "1";
            else if (s["NativeResolved"] == "Constant offsets") e["VINT_NATIVE_RESOLVED"] = "3";
            else if (s["NativeResolved"] == "Constant buffer") e["VINT_NATIVE_RESOLVED"] = "5";
            else if (s["NativeResolved"] == "Direct reads") e["VINT_NATIVE_RESOLVED"] = "7";
            if (On("NativeCompact")) e["VINT_NATIVE_COMPACT"] = "1";
            if (On("NativeConstants")) e["VINT_NATIVE_CONSTANTS"] = "1";
            if (On("NativeDeferred")) e["VINT_NATIVE_DEFERRED"] = "1";
            if (On("NativeMeshConstants")) e["VINT_NATIVE_MESH_CONSTANTS"] = "1";
            else if (s["NativeMeshConstants"] == "Retain pipeline") e["VINT_NATIVE_MESH_CONSTANTS"] = "2";
            if (On("NativePanelSource")) e["VINT_NATIVE_PANEL_SOURCE"] = "1";
            if (On("NativeZeroTests")) e["VINT_NATIVE_ZERO_TESTS"] = "1";
            else if (s["NativeZeroTests"] == "Chains") e["VINT_NATIVE_ZERO_TESTS"] = "2";
            if (On("NativePlanePair")) e["VINT_NATIVE_PLANE_PAIR"] = "1";
            if (On("NativeTileOrder")) e["VINT_NATIVE_TILE_ORDER"] = "1";
            if (On("NativeRayClasses")) e["VINT_NATIVE_RAY_CLASSES"] = "1";
            if (On("NativePanelUpload")) e["VINT_NATIVE_PANEL_UPLOAD"] = "1";
            if (On("NativeRayRoutes")) e["VINT_NATIVE_RAY_ROUTES"] = "1";
            if (On("HustlerProfiles")) e["VINT_HUSTLER_PROFILES"] = "1";
            if (On("HustlerProbe")) e["VINT_HUSTLER_PROBE"] = "1";
            if (On("HustlerConstants")) e["VINT_HUSTLER_CONSTANTS"] = "1";
            if (On("HustlerCounters")) e["VINT_HUSTLER_COUNTERS"] = "1";
            if (On("HustlerGI")) e["VINT_HUSTLER_GI"] = "1";
            if (On("HustlerReflections")) e["VINT_HUSTLER_REFLECTIONS"] = "1";
            if (On("NativeProducts")) e["VINT_NATIVE_PRODUCTS"] = "1";
            if (On("NativeSharedGeometry")) e["VINT_PIECES_SHARED_GRAPHICS"] = "1";
            if (On("NativeOwner")) e["VINT_NATIVE_OWNER"] = "1";
            if (On("NativeAudit")) e["VINT_NATIVE_AUDIT"] = "1";
            if (hw.Threads >= 16) e["VINT_SUBRENDER_WORKERS"] = "8";
            if (oldRadeon) e["VINT_BARRIER_DEDUP"] = "0";
            if (hw.Vram >= 16) e["VINT_ALIAS_SHARE"] = hw.Vram == 16 ? "1" : "0";
            if (hw.Generation == "RDNA4")
            {
                e["VINT_ASYNC_COMPUTE"] = "0";
                e["VINT_MESH_WAVE32"] = e["VINT_RT_FAST_TRACE"] = "1";
            }
            if (hw.Threads >= 12)
            {
                e["VINT_WAIT_SPIN_US"] = "50";
                e["VINT_JOIN_WAKE"] = "1";
                e["VINT_DSTORAGE_WORKERS"] = "8";
            }
            if (On("V3Compute"))
            {
                e["VINT_ASYNC_COMPUTE"] = "1";
                e["VINT_ONE_QUEUE"] = "0";
                e["VINT_SUBRENDER_WORKERS"] = "5";
            }
            if (hw.Ram >= 23) e["VINT_LAZY_COMPUTE"] = "0";
            FirstDred = firstRun && hw.Amd && s["SmoothOnce"] == "6" && !On("CrashData");
            if (On("CrashData") || FirstDred) e["VINT_D3D12_DRED"] = "1";
            if (On("DebugMode"))
            {
                e["VINT_LOG"] = "info,vint_gpu=debug,vint_hle=debug,vint=debug";
                e["VINT_D3D12_DRED"] = e["VINT_CARD_TIMES"] = e["VINT_PERF_LOG"] = "1";
                e["VINT_STACKS"] = "120,600,1800";
            }
            e["VINT_OVERLAY_OPACITY"] = s["OverlayOpacity"].TrimEnd('%');
            if (On("OverlayBlur")) e["VINT_OVERLAY_BLUR"] = "1";
            if (s["Overlay"] == "Expanded") e["VINT_PERF_OVERLAY"] = "2";
            else if (On("Overlay")) e["VINT_PERF_OVERLAY"] = "1";
            if (s["FrameGen"] != "Off" && !s["FrameGen"].StartsWith("XeSS")) e["VINT_EVEN_PACING"] = "1";
            if (s["Compile"] == "Smooth") e["VINT_PIPELINE_SMOOTH"] = "1";
            e["VINT_SHADER_OPT"] = "200959";
            e["VINT_FEED_DIRECT"] = "1";
            if (hw.Vram < 12) e["VINT_LOAD_RESET"] = "0";
            if (On("FirstPerson")) e["VINT_FIRST_PERSON"] = "on";
            if (!On("Ultimate")) e["VINT_OWNED_ADDONS"] = "0";
            if (!On("Mods")) e["VINT_NO_MODS"] = "1";
            ApplyPalette(e, s["Theme"]);
            e["VINT_RELEASE"] = store.Version;
            if (On("Vignette")) e["VINT_VIGNETTE"] = "on";
            e["VINT_DOF"] = s["DepthOfField"].ToLowerInvariant();
            if (On("RayRaw")) e["VINT_RAY_RAW"] = "1";
            if (On("RayRaw") && s["RayResolution"] == "Full") e["VINT_RAY_FULL"] = "1";
            if (On("RayRaw") && On("RayRough")) e["VINT_RAY_ROUGH"] = "1";
            if (s["FsrMasks"] == "Reactive" || s["FsrMasks"] == "Composition" || s["FsrMasks"] == "Both")
                e["VINT_FSR_MASKS"] = s["FsrMasks"].ToLowerInvariant();
            if (On("RainFix")) e["VINT_RAIN_FIX"] = "1";
            if (s["Weather"] == "Off") e["VINT_WEATHER"] = "off";
            if (s["Weather"] == "Varied") {
                e["VINT_WEATHER"] = "varied";
                e["VINT_WEATHER_VARIANCE"] = s["WeatherVariance"].ToLowerInvariant();
            }
            if (On("RayRegeneration")) e["VINT_RAY_REGENERATION"] = "1";
            if (s["RayScope"] != "Auto") e["VINT_RAY_SCOPE"] = s["RayScope"].ToLowerInvariant();
            if (hw.Low && hw.Threads < 12) e["VINT_PRELOAD_THREADS"] = "medium";
            switch (s["CompileThreads"])
            {
                case "Max": e["VINT_PRELOAD_THREADS"] = hw.Amd ? "8" : "max"; break;
                case "Fewer": e["VINT_PRELOAD_THREADS"] = "medium"; break;
                case "Few": e["VINT_PRELOAD_THREADS"] = "low"; break;
            }
            if (s["WaveWidth"] != "Auto") e["VINT_HOST_MAX_WAVE"] = s["WaveWidth"];
            if (On("NativeWide")) ApplyOverrides(e, string.Join(";", Preferences.LightingSwitches(Preferences.WideLightingSelection)));
            ApplyOverrides(e, s["Extra"]);
            // Preserve advanced overrides as live, resettable launch values.
            // Resolve Auto in DXGI on the game window, not on the launcher monitor.
            void HdrSetting(string key, string field, string variable)
            {
                if (e.ContainsKey(variable)) { g[field] = "default"; return; }
                string value = g[field] = GameLink.ToGame(key, s[key]);
                e[variable] = value switch { "on" => "1", "off" => "0", "auto" when key == "HdrPeak" => "0", _ => value };
            }
            HdrSetting("Hdr", "hdr_mode", "VINT_HDR");
            HdrSetting("HdrMapper", "hdr_tonemap", "VINT_HDR_TONEMAP");
            HdrSetting("HdrPeak", "hdr_peak", "VINT_HDR_MAX_NITS");
            HdrSetting("HdrGame", "hdr_game_white", "VINT_HDR_GAME_NITS");
            HdrSetting("HdrUi", "hdr_ui_white", "VINT_HDR_PAPER_WHITE");
            Arguments = "--console " + (pro ? "ps5-pro" : Console == "Series S" ? "series-s" : "series-x");
            if (s["StreamBudget"] == "Auto" && hw.Vram < 10)
            {
                e["VINT_STREAM_AUTO"] = "1";
                e["VINT_STREAM_FLOOR_MB"] = Console == "Series S" ? "2000" : "3600";
            }
            if (int.TryParse(Regex.Match(s["StreamBudget"], @"^\d+").Value, out int budget) && budget > 0)
                Arguments += " --stream-budget " + budget;
            if (int.TryParse(e["VINT_CARD_BUDGET_MB"], out int cardBudget) && cardBudget > 0)
                Arguments += " --card-budget " + cardBudget;

            var xe = e["VINT_XESS_FG"];
            g["frame_pacing"] = e["VINT_FG_SCHEDULER"] == "smooth" ? "smooth" : "immediate";
            g["fg_reserve"] = e["VINT_FG_RESERVE"] == "1" ? "on" : "off";
            var fg = e["VINT_FRAME_GENERATION"];
            // The F10 line selects the provider family. Auto follows a specific
            // advanced override or the AMD runtime, independently of upscaling.
            string fsrLine = fsrGeneration && !Regex.IsMatch(s["Extra"], @"(?:^|;)\s*VINT_FSR_FG_VERSION\s*=", RegexOptions.IgnoreCase)
                ? GameLink.ToGame("FrameGen", Generation) : "fsr 2x";
            g["frame_gen"] = UseOpti ? "default" : xe == "2" ? "xess 2x" : xe.Length > 0 ? "default"
                : fg == "2x" && e["VINT_FRAME_GENERATOR"] == "fsr" ? fsrLine
                : fg == "" || fg == "off" ? "off" : "default";
        }

        internal string Timing()
        {
            var rate = Game["frame_rate"];
            bool fixedRate = int.TryParse(Env["VINT_FRAME_RATE"], out int forced) && forced >= 0 && forced <= 1000;
            if (fixedRate) rate = forced.ToString();
            string prefix = fixedRate ? "Advanced override · " : "";
            if (!int.TryParse(rate, out int fps) || fps == 0) return prefix + "Uncapped";
            string factor = Env["VINT_XESS_FG"] != "" ? Env["VINT_XESS_FG"] : Env["VINT_FRAME_GENERATION"].TrimEnd('x', 'X');
            if (factor == "1" && Env["VINT_XESS_FG"] == "") factor = "2";
            int count = int.TryParse(factor, out int n) && n >= 2 && n <= 4 ? n : 1;
            double rendered = (double)fps / count;
            string split = count == 1 ? "" : $" · {rendered:0.##} rendered + {fps - rendered:0.##} generated";
            return prefix + $"{fps} FPS{split} · {1000.0 / fps:0.00} ms per frame";
        }

        static void ApplyPalette(Values e, string name)
        {
            // Purple is the historic default INI token. Do not change it on disk.
            string pair = name switch
            {
                "Red" => "#ED1C24 #161619", "Midnight" => "#38BDF8 #131A24", "Santos" => "#34D399 #161B19",
                "Gold" => "#EAB308 #121216", "Synth" => "#EC4899 #180E26", "Slate" => "#CBD5E1 #1C1D21",
                _ => "#FFD3FF #26263D"
            };
            if (name == "Red" || name == "Santos" || name == "Gold") e["VINT_THEME"] = "red";
            e["VINT_THEME_ACCENT"] = pair.Substring(0, 7);
            e["VINT_THEME_BG"] = pair.Substring(8);
        }

        static readonly System.Collections.Generic.HashSet<string> Variables = ReadVariables();

        static System.Collections.Generic.HashSet<string> ReadVariables()
        {
            var names = new System.Collections.Generic.HashSet<string>(StringComparer.OrdinalIgnoreCase);
            using var input = typeof(LaunchPlan).Assembly.GetManifestResourceStream("Vint.LaunchVariables");
            using var reader = new StreamReader(input);
            while (reader.ReadLine() is string name) names.Add(name);
            return names;
        }

        internal static bool Allowed(string key) => Variables.Contains(key);

        static void ApplyOverrides(Values env, string text)
        {
            foreach (var token in Preferences.CleanExtra(text).Split(';'))
            {
                int separator = token.IndexOf('=');
                if (separator <= 0) continue;
                string key = token.Substring(0, separator).ToUpperInvariant();
                if (Allowed(key)) env[key] = token.Substring(separator + 1).Trim();
            }
        }
    }
}
