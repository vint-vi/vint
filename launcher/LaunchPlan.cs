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
            Console = s["Console"];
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
            if (Generation != "Off" && Upscaler != "FSR")
            {
                if (Upscaler == "Off") Preset = "Native";
                Upscaler = "FSR";
            }
            e["VINT_UPSCALER"] = Upscaler == "FSR" ? "fsr" : "off";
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
            g["upscaler_mode"] = GameLink.ToGame("UpscaleQuality", Preset);
            g["fsr_version"] = Upscaler == "FSR" ? GameLink.ToGame("FsrVersion", s["FsrVersion"], "4.1") : "off";
            g["display_mode"] = e["VINT_DISPLAY_MODE"] = GameLink.ToGame("Window", s["Window"], "borderless");
            if (s["Window"].StartsWith("Borderless (")) e["VINT_BORDERLESS_SHORT"] = e["VINT_NO_TEARING"] = "1";
            e["VINT_CONTROLS"] = s["Controls"] == "Mouse and keyboard" ? "mnk" : s["Controls"] == "Controller only" ? "pad" : "auto";
            if (e["VINT_CONTROLS"] == "pad") e["VINT_MNK"] = "0";
            if (s["Prompts"] == "Keyboard" || s["Prompts"] == "Auto" && e["VINT_CONTROLS"] == "mnk") e["VINT_PROMPTS"] = "keys";
            else if (s["Prompts"] != "Auto") e["VINT_PROMPTS"] = s["Prompts"].ToLowerInvariant();

            if (s["DsStrength"] != "Strong") e["VINT_DS_TRIGGER_STRENGTH"] = s["DsStrength"].ToLowerInvariant();
            if (s["DsHaptics"] != "Auto") e["VINT_DS_HAPTICS"] = On("DsHaptics") ? "1" : "0";
            if (s["DsTouchpad"] != "Off") e["VINT_DS_TOUCHPAD"] = s["DsTouchpad"].ToLowerInvariant();

            e["VINT_FG_SCHEDULER"] = GameLink.ToGame("FgScheduler", s["FgScheduler"]);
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
            foreach (var option in Option.All.Where(o => o.Switches != null && s[o.Key] != "Off"))
                foreach (var name in option.Switches) e["VINT_" + name] = "1";
            if (s["RuntimeRecording"] == "Detailed") e["VINT_V5_MODE"] = "detailed";
            else if (s["RuntimeRecording"] == "Hitch capture") e["VINT_V5_MODE"] = "hitch";
            // V8Structures is VINT_V8_STRUCTURES, HustlerGI is VINT_HUSTLER_GI.
            foreach (var option in Option.All.Where(o => o.IsToggle && On(o.Key)))
            {
                var name = Regex.Match(option.Key, "^(V[2-9]|Hustler)([A-Z].*)$");
                if (name.Success)
                    e["VINT_" + name.Groups[1].Value.ToUpperInvariant() + "_" + name.Groups[2].Value.ToUpperInvariant()] = "1";
            }
            if (On("RuntimeV1")) e["VINT_RUNTIME_V1"] = "1";
            if (On("TreeEdges")) e["VINT_TREE_EDGES"] = "1";
            if (On("TreeHold")) e["VINT_TREE_HOLD"] = "1";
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
            if (s["NativeLightRecords"] == "Grouped reads") e["VINT_NATIVE_LIGHT_ROWS"] = "1";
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
            if (fsrGeneration) e["VINT_EVEN_PACING"] = "1";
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
            // The runner filters at 16x and leaves the bias out unless told otherwise.
            if (Option.ByKey["TextureFilter"].Values.Skip(1).Contains(s["TextureFilter"])) e["VINT_ANISOTROPY"] = s["TextureFilter"].TrimEnd('x').ToLowerInvariant();
            if (s["TextureBias"] == "Match output") e["VINT_UPSCALER_BIAS"] = "match";
            else if (s["TextureBias"] == "Full") e["VINT_UPSCALER_BIAS"] = "1";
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
            g["frame_pacing"] = e["VINT_FG_SCHEDULER"] is "immediate" or "smooth+" ? e["VINT_FG_SCHEDULER"] : "smooth";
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
                string value = token.Substring(separator + 1).Trim();
                // Saved overrides can still name a removed provider. Keep the launcher's choice.
                if ((key == "VINT_UPSCALER" || key == "VINT_FRAME_GENERATOR") && GameSettings.Removed(value)) continue;
                if (Allowed(key)) env[key] = value;
            }
        }
    }
}
