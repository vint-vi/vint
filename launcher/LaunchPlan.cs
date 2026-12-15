using System;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;

namespace Vint.Launcher
{
    // Pure counterpart to Get-Launch. No files, registry, processes or environment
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
                "taa ray_regeneration vignette dof").Split(' ')) g[key] = "default";
            if (hw.Low)
            {
                g["texture_detail"] = "1 level down"; g["lod_scale"] = "0.75"; g["grass_lod"] = "0.5";
                g["volumetrics_quality"] = g["directional_shadow_quality"] = g["reflection_quality"] = "medium";
                g["hair_gpu_memory_budget"] = g["texture_streaming_quality"] = "low";
                g["global_illumination_quality"] = "medium";
            }
            if (oldRadeon) g["directional_shadow_quality"] = "medium";
            g["upscaler_sharpening"] = "0.4";
            foreach (var option in Option.All.Where(o => o.Key.StartsWith("D_")))
                if (s[option.Key] != "Profile") g[option.Key.Substring(2)] = s[option.Key];

            Console = Pick("Console", "Series X");
            Rate = Pick("FrameRate", "60");
            Resolution = Pick("Resolution", "Monitor");
            if (Resolution == "Monitor") Resolution = hw.Height >= 2160 ? "Game" : hw.Height >= 1440 ? "1440p" : "1080p";
            Upscaler = Pick("Upscaler", "FSR");
            Preset = s["UpscaleQuality"];
            bool halfRate = Rate == "30 game, 60 shown";
            g["frame_rate"] = halfRate ? "30" : GameLink.ToGame("FrameRate", Rate);
            Generation = halfRate && s["FrameGen"] == "Off" ? "XeSS 2x" : s["FrameGen"];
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
            e["VINT_SPLIT_RECORDERS"] = e["VINT_PRIMARY_RECORDERS"] = "1";
            e["VINT_KEPT_MIPS_ADAPTIVE"] = e["VINT_DESCRIPTOR_FAST"] = "1";
            if (hw.Threads >= 16) e["VINT_SUBRENDER_WORKERS"] = "8";
            if (oldRadeon) e["VINT_BARRIER_DEDUP"] = "0";
            if (hw.Vram >= 16) e["VINT_ALIAS_SHARE"] = "0";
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
            if (hw.Ram >= 23) e["VINT_LAZY_COMPUTE"] = "0";
            FirstDred = firstRun && hw.Amd && s["SmoothOnce"] == "6" && !On("CrashData");
            if (On("CrashData") || FirstDred) e["VINT_D3D12_DRED"] = "1";
            if (On("DebugMode"))
            {
                e["VINT_LOG"] = "info,vint_gpu=debug,vint_hle=debug,vint=debug";
                e["VINT_D3D12_DRED"] = e["VINT_CARD_TIMES"] = e["VINT_PERF_LOG"] = "1";
                e["VINT_STACKS"] = "120,600,1800";
            }
            if (On("Overlay")) e["VINT_PERF_OVERLAY"] = "1";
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
            if (On("RayRegeneration")) e["VINT_RAY_REGENERATION"] = "1";
            if (s["RayScope"] != "Auto") e["VINT_RAY_SCOPE"] = s["RayScope"].ToLowerInvariant();
            if (On("Hdr") || s["Hdr"] == "Auto" && hw.Hdr) { e["VINT_HDR"] = "1"; e["VINT_HDR_PAPER_WHITE"] = "200"; }
            if (hw.Low && hw.Threads < 12) e["VINT_PRELOAD_THREADS"] = "medium";
            switch (s["CompileThreads"])
            {
                case "Max": e["VINT_PRELOAD_THREADS"] = hw.Amd ? "8" : "max"; break;
                case "Fewer": e["VINT_PRELOAD_THREADS"] = "medium"; break;
                case "Few": e["VINT_PRELOAD_THREADS"] = "low"; break;
            }
            if (s["WaveWidth"] != "Auto") e["VINT_HOST_MAX_WAVE"] = s["WaveWidth"];
            ApplyOverrides(e, s["Extra"]);
            Arguments = "--console " + (Console == "Series S" ? "series-s" : "series-x");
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
            var fg = e["VINT_FRAME_GENERATION"];
            // The F10 line selects the provider family. Auto follows a specific
            // advanced override or the AMD runtime, independently of upscaling.
            string fsrLine = fsrGeneration && !Regex.IsMatch(s["Extra"], @"(?:^|;)\s*VINT_FSR_FG_VERSION\s*=", RegexOptions.IgnoreCase)
                ? GameLink.ToGame("FrameGen", Generation) : "fsr 2x";
            g["frame_gen"] = UseOpti ? "default" : xe == "2" ? "xess 2x" : xe.Length > 0 ? "default"
                : fg == "2x" && e["VINT_FRAME_GENERATOR"] == "fsr" ? fsrLine
                : fg == "" || fg == "off" ? "off" : "default";
        }

        static void ApplyPalette(Values e, string name)
        {
            // Purple is the historic default INI token. Do not change it on disk.
            string pair = name switch
            {
                "Red" => "#ED1C24 #161619", "Midnight" => "#38BDF8 #131A24", "Santos" => "#34D399 #161B19",
                "Gold" => "#EAB308 #121216", "Synth" => "#EC4899 #180E26", "Slate" => "#CBD5E1 #1C1D21",
                _ => "#CBA6F7 #151515"
            };
            if (name == "Red" || name == "Santos" || name == "Gold") e["VINT_THEME"] = "red";
            e["VINT_THEME_ACCENT"] = pair.Substring(0, 7);
            e["VINT_THEME_BG"] = pair.Substring(8);
        }

        // Classic and desktop Play use the same explicit switch list.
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
                if (Allowed(key) && key != "VINT_COOP") env[key] = token.Substring(separator + 1).Trim();
            }
        }
    }
}
