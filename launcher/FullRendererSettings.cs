using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Web.Script.Serialization;

namespace Vint.Launcher
{
    internal sealed partial class FullRenderer
    {
        internal static readonly Dictionary<string, string> Graphics = new Dictionary<string, string>
        {
            ["D_motion_blur"] = "motion_blur", ["D_particle_quality"] = "particles",
            ["D_reflection_quality"] = "reflections", ["D_rt_directional_shadows"] = "rt_sun",
            ["D_rt_dynamic_shadows"] = "rt_moving_things", ["D_global_illumination_quality"] = "global_illumination",
            ["D_texture_streaming_quality"] = "texture_streaming", ["D_hair_gpu_memory_budget"] = "hair_memory",
            ["D_lod_scale"] = "draw_distance", ["D_small_cull_threshold"] = "small_cull",
            ["D_directional_shadow_quality"] = "sun_cascades"
        };

        internal static bool Generate(Values s) => s["FrameGen"] == "FSR 2x";

        internal static bool UsesFsr(Values s) => Generate(s) || s["Upscaler"] is not ("Game" or "Off");

        static string Sharpness(string selected)
        {
            if (selected == "off") return "0";
            if (decimal.TryParse(selected, System.Globalization.NumberStyles.AllowDecimalPoint,
                System.Globalization.CultureInfo.InvariantCulture, out decimal value) && value >= 0 && value <= 1)
                return ((int)(value * 100)).ToString(System.Globalization.CultureInfo.InvariantCulture);
            return "default";
        }

        // These settings describe specific work done by the normal renderer.
        // A similar F10 label (e.g. texture distance rather than a mip limit)
        // is not enough to treat the two as the same setting.
        internal static bool NormalOnly(Option option) =>
            option.Page == Section.Experiments && option.Key != "FullRenderer" ||
            option.Key is "D_texture_detail" or "D_grass_lod"
                or "DsTouchpad" or "Mods"
                or "StreamBudget" or "CrashFix" or "Compile" or "CompileThreads" or "WaveWidth"
                or "CrashData" or "DebugMode";

        static string WideOutput(Values s, Hardware hw)
        {
            string size = GameLink.ToGame("Ultrawide", s["Ultrawide"], "off");
            if (size != "auto") return size;
            string monitor = hw.Width + "x" + hw.Height;
            // Mirror WideOutput::of_monitor. Do not invent a size for the
            // native file's strict parser or load the normal renderer's DLL.
            return GameLink.For("Ultrawide").Map.ContainsValue(monitor) ? monitor : "off";
        }

        // Native lighting covers up to 4096 render pixels per row. At 5120
        // native AA would silently switch to the game's upscaler at startup,
        // invalidating requests for FSR generation, masks and denoising.
        static (string size, string wide, string scale, string warning) Output(Values s, Hardware hw)
        {
            string size = s["Resolution"] switch {
                "Monitor" or "Profile" => hw.Height >= 2160 ? "2160p" : hw.Height >= 1440 ? "1440p" : "1080p",
                "Game" or "4K" => "2160p", "1440p" => "1440p", _ => "1080p"
            };
            string wide = WideOutput(s, hw);
            string warning = null;
            bool large = wide.StartsWith("5120x", StringComparison.Ordinal);
            if (wide == "off" && s["Ultrawide"].StartsWith("Auto") && hw.Width > hw.Height * 1.85)
                warning = "This monitor size is unavailable. Choose a listed ultrawide resolution.";
            if (large && !Generate(s) && s["Upscaler"] == "Off")
            {
                wide = "off";
                warning = "5120-wide output requires upscaling. The selected 16:9 resolution applies instead.";
            }
            string preset = Generate(s) && s["Upscaler"] == "Off" ? "Native" : s["UpscaleQuality"];
            if (preset == "Profile")
            {
                string height = wide == "off" ? size : wide.Split('x')[1] + "p";
                preset = s["Console"] == "PS5 Pro" ? "Balanced" :
                    height == "2160p" ? "Performance" : height == "1080p" ? "Native" : "Quality";
            }
            string scale = preset switch { "Ultra Quality" => "77", "Quality" => "67", "Balanced" => "59", "Native" => "100", _ => "50" };
            if (large && UsesFsr(s) && scale == "100")
            {
                scale = "77";
                warning = "5120-wide output uses 77% FSR rendering to stay within the game's lighting limit.";
            }
            return (size, wide, scale, warning);
        }

        static readonly string[] PictureSwitches = {
            "VINT_FSR_FG_VERSION", "VINT_EXPOSURE", "VINT_THEME_ACCENT", "VINT_THEME_BG"
        };
        static readonly string[] PlaySwitches = PictureSwitches.Concat(new[] {
            "VINT_OWNED_ADDONS", "VINT_DS_TRIGGER_STRENGTH", "VINT_DS_HAPTICS", "VINT_HAPTICS_GAIN_DB"
        }).ToArray();

        static void ApplyRunOptions(Values s, System.Collections.Specialized.StringDictionary env, bool play)
        {
            if (play) ControllerOptions(s, env);
            var overrides = new Values();
            if (s["Theme"] is not ("" or "Purple")) LaunchPlan.ApplyPalette(overrides, s["Theme"]);
            string ev = Option.ByKey["D_exposure"].Read(s["D_exposure"]);
            if (ev is not (null or "Profile" or "0.0")) overrides["VINT_EXPOSURE"] = ev;
            if (play) LaunchPlan.ApplyPlayOverrides(overrides, s);
            else LaunchPlan.ApplyOverrides(overrides, s["Extra"]);
            // Never forward arbitrary advanced switches or VINT_DATA_DIR.
            // Play uses an explicit save argument and benchmarks have their own home.
            foreach (string name in play ? PlaySwitches : PictureSwitches)
                if (overrides.TryGetValue(name, out string value)) env[name] = value;
        }

        internal static string[] Unsupported(Values s, Hardware hw)
        {
            var changes = new List<string>();
            void If(bool show, string note) { if (show) changes.Add(note); }
            If(s["FrameGen"] != "Off" && !Generate(s), s["FrameGen"] + " is off. Select FSR 2×.");
            If(Generate(s) && s["Upscaler"] is "Off" or "Game", "Frame generation requires FSR 4 upscaling");
            If(s["Hdr"] == "On" && !hw.Hdr, "Enable HDR on the main display in Windows. Otherwise the game uses SDR.");
            If(s["RayRegeneration"] == "On" && !UsesFsr(s), "Ray Regeneration requires FSR 4 upscaling");
            If(s["RayRaw"] == "On" && (s["RayRegeneration"] != "On" || s["RayScope"] is "Glass" or "Water"),
                "Beer requires Ray Regeneration on opaque surfaces");
            If(UsesFsr(s) && s["FsrVersion"].StartsWith("3.1"), "FSR 4 replaces FSR 3.1");
            If(UsesFsr(s) && s["UpscaleQuality"] == "Ultra Performance" && !(Generate(s) && s["Upscaler"] == "Off"),
                "FSR Performance replaces Ultra Performance");
            If(!UsesFsr(s) && s["UpscaleQuality"] != "Profile", "The FSR preset needs FSR upscaling");
            If(s["RayRegeneration"] != "On" && s["RayScope"] != "Auto", "Reflection surfaces require Ray Regeneration");
            If(s["RayRaw"] != "On" && (s["RayResolution"] == "Full" || s["RayRough"] == "On"),
                "Beer resolution and rough surfaces require Beer raw reflections");
            If(s["FsrMasks"] != "Off" && !UsesFsr(s), "Temporal masks require FSR 4");
            If(s["D_upscaler_sharpening"] != "Profile" && !UsesFsr(s), "Sharpening requires FSR 4");
            var output = Output(s, hw);
            If(output.wide == "off" && s["Resolution"] is "720p" or "936p", "1080p is the minimum output");
            If(output.warning != null, output.warning);
            If(s["Window"] is "Fullscreen" or "Borderless (No Signal fix)", "Borderless window");
            If(int.TryParse(s["FrameRate"], out int fps) && fps < 20, "20 FPS minimum cap");
            If(s["UiScale"] != "Auto", "Choose panel and text sizes in the full renderer’s F10 menu");
            string extra = Preferences.CleanExtra(s["Extra"]);
            if (extra.Length > 0)
            {
                var overrides = new Values();
                LaunchPlan.ApplyOverrides(overrides, extra);
                bool Supported(string token)
                {
                    int separator = token.IndexOf('=');
                    if (separator <= 0) return false;
                    string key = token.Substring(0, separator);
                    if (key.Equals("VINT_DATA_DIR", StringComparison.OrdinalIgnoreCase)) return overrides[key].Length != 0;
                    return PlaySwitches.Contains(key, StringComparer.OrdinalIgnoreCase) && overrides.ContainsKey(key);
                }
                If(extra.Split(';').Any(t => !Supported(t)), "Direct accepts VINT_DATA_DIR and " +
                    string.Join(", ", PlaySwitches) + ". Other advanced switches need normal VINT.");
            }
            var defaults = Preferences.Defaults();
            var normal = Option.All.Where(o => NormalOnly(o) && o.Key != "Mods" &&
                s.ContainsKey(o.Key) && s[o.Key] != defaults[o.Key]);
            // The setup page separately checks whether loose DLL/ASI files
            // actually exist. Do not warn merely because that loader is enabled.
            foreach (var group in normal.GroupBy(o => o.Group))
                changes.Add(group.Count() == 1 ? group.First().Label + " override stays in normal VINT"
                    : group.Key + " settings stay in normal VINT (" + group.Count() + " changed)");
            return changes.ToArray();
        }

        // The native input readers use the child environment, independent of F10.
        // A fixed icon layout never changes which devices can play.
        static void ControllerOptions(Values s, System.Collections.Specialized.StringDictionary env)
        {
            bool controller = s["Controls"] == "Controller only";
            bool keyboard = s["Controls"] == "Mouse and keyboard";
            env["ENGINEHOOK_CONTROLS"] = controller ? "gamepad" : keyboard ? "keyboard" : "auto";
            env["ENGINEHOOK_MNK"] = controller ? "0" : "1";
            if (s["DsStrength"] is "Weak" or "Medium" or "Off")
                env["VINT_DS_TRIGGER_STRENGTH"] = s["DsStrength"].ToLowerInvariant();
            if (s["DsHaptics"] is "On" or "Off")
                env["VINT_DS_HAPTICS"] = s["DsHaptics"] == "On" ? "1" : "0";
            env["ENGINEHOOK_PROMPTS"] = s["Prompts"] switch {
                "PlayStation" => "playstation", "Xbox" => "xbox", "Keyboard" => "keys",
                _ => keyboard ? "keys" : "auto"
            };
        }

        static string ProfileId(string name) => name switch {
            "PS5 Pro" => "ps5-pro", "PS5" => "ps5", "Series S" => "series-s", _ => "series-x"
        };

        internal static Values NativeOptions(Values s, Hardware hw)
        {
            string On(string key) => s[key] == "On" ? "on" : "off";
            var output = Output(s, hw);
            bool generate = Generate(s);
            bool ray = UsesFsr(s) && s["RayRegeneration"] == "On";
            bool beer = ray && s["RayRaw"] == "On" && s["RayScope"] is "Auto" or "All" or "Opaque";
            var values = new Values {
                ["defaults"] = "2",
                ["profile_revision"] = "1", // Launcher snapshot only.
                ["vint_profile"] = ProfileId(s["Console"]),
                ["interface_language"] = GameLink.InterfaceCode(s["Language"]).ToLowerInvariant(),
                ["internal_resolution"] = output.size,
                ["fps_cap"] = int.TryParse(s["FrameRate"], out int fps) ? Math.Max(20, Math.Min(fps, 1000)).ToString() :
                    s["FrameRate"] == "Uncapped" ? "uncapped" : "60",
                ["upscaler"] = UsesFsr(s) ? "fsr" : s["Upscaler"] == "Game" ? "rockstar" : "native",
                ["frame_generation"] = generate ? "fsr-2x" : "off",
                ["fsr_sharpness"] = s["Console"] == "PS5 Pro" && s["D_upscaler_sharpening"] == "Profile"
                    ? "40" : Sharpness(s["D_upscaler_sharpening"]),
                ["ray_regeneration"] = ray ? "on" : "off",
                ["ray_scope"] = s["RayScope"].ToLowerInvariant(),
                ["ray_raw"] = beer ? "on" : "off",
                ["ray_full"] = beer && s["RayResolution"] == "Full" ? "on" : "off",
                ["ray_rough"] = beer ? On("RayRough") : "off",
                ["fsr4_model"] = "auto",
                ["frame_pacing"] = GameLink.ToGame("FgScheduler", s["FgScheduler"], "enginehook"),
                ["texture_filter"] = s["TextureFilter"].TrimEnd('x').ToLowerInvariant(),
                ["texture_bias"] = s["TextureBias"] == "Match output" ? "match" : s["TextureBias"].ToLowerInvariant(),
                ["dynamic_weather"] = s["Weather"].ToLowerInvariant(),
                ["weather_variance"] = s["WeatherVariance"].ToLowerInvariant(),
                ["fix_dry_rain"] = On("RainFix"),
                ["overlay_blur"] = On("OverlayBlur"),
                ["texture_readers"] = s["TextureReaders"] is "2" or "4" or "8" ? s["TextureReaders"] : "1",
                ["storage_mode"] = s["ConversionMode"] switch { "Full" => "full", "Selective" => "selective", _ => "direct" },
                ["fsr_masks"] = s["FsrMasks"].ToLowerInvariant(),
                ["render_scale"] = output.scale,
                ["anti_lag"] = On("AntiLag"), ["first_person"] = On("FirstPerson"),
                ["perf_overlay"] = s["Overlay"] switch { "Expanded" => "full", "On" => "compact", _ => "off" },
                ["overlay_opacity"] = s["OverlayOpacity"].TrimEnd('%'),
                ["effect_depth_of_field"] = On("DepthOfField"), ["effect_vignette"] = On("Vignette"),
                ["effect_heat_haze"] = "off", ["effect_dark_edges"] = "off",
                ["fix_weather"] = "off", ["wide_output"] = output.wide,
                ["hdr"] = s["Hdr"] == "On" || s["Hdr"] == "Auto" && hw.Hdr ? "on" : "off",
                ["hdr_tonemap"] = GameLink.ToGame("HdrMapper", s["HdrMapper"], "game"),
                ["hdr_peak"] = s["HdrPeak"].ToLowerInvariant(),
                ["hdr_game_white"] = s["HdrGame"], ["hdr_ui_white"] = s["HdrUi"]
            };
            foreach (var pair in Graphics)
                if (s[pair.Key] != "Profile" && s[pair.Key].Length != 0)
                    values["title." + pair.Value] = s[pair.Key].ToLowerInvariant();
            IncludeNativeEdits(values, s);
            return values;
        }

        // Native F10 saves the resolved title rows. An older expanded PS5 Pro
        // file inherits the new defaults only where its saved value matched
        // the old preset. Keep explicit launcher rows ahead of that boundary.
        internal static string MergeSettings(string current, string previous, Values wanted)
        {
            var last = new JavaScriptSerializer().Deserialize<Dictionary<string,string>>(
                string.IsNullOrWhiteSpace(previous) ? "{}" : previous);
            if (last == null) throw new InvalidDataException("Unreadable full renderer settings snapshot.");
            bool Edited(string key) => wanted.TryGetValue(EditPrefix + key, out string token) &&
                (!last.TryGetValue(EditPrefix + key, out string old) || old != token);
            bool Changed(string key)
            {
                if (Edited(key)) return true;
                if (last.TryGetValue(key, out var old)) return old != wanted[key];
                // Older launchers had no authority over either fog row.
                // A Standard preference alone must not replace saved F10 values.
                if (FogFields.Contains(key)) return false;
                if (key == "interface_language") return wanted[key] != "en";
                return last.Count != 0;
            }
            var saved = ReadNative(current);
            bool known = last.TryGetValue("vint_profile", out string prior);
            bool reset = current.Length == 0 || Edited("vint_profile") || (known && prior != wanted["vint_profile"]);
            string profile = reset || Profile(saved).Length == 0 ? wanted["vint_profile"] : Profile(saved);
            bool migrate = !reset && prior == "ps5-pro" && saved["console_profile"] == prior &&
                !last.ContainsKey("profile_revision");
            bool inherit = !reset && profile == "ps5-pro" && (migrate || saved["vint_inherit"] == "ps5-pro");
            bool Removed(string key) => key.StartsWith("title.", StringComparison.Ordinal) &&
                !wanted.ContainsKey(key) && (last.ContainsKey(key) || Edited(key));
            bool apply = reset || inherit || (profile != "none" && saved.Keys.Any(Removed)) ||
                saved.ContainsKey("vint_profile") || !saved.ContainsKey("console_profile");
            bool large = wanted["wide_output"].StartsWith("5120x", StringComparison.Ordinal);
            var keep = new StringBuilder();
            var edits = new Values(wanted);
            using var reader = new StringReader(current);
            string line;
            while ((line = reader.ReadLine()) != null)
            {
                int eq = line.IndexOf('=');
                string key = eq < 0 ? "" : line.Substring(0, eq).Trim();
                // VINT, 2026-12-31. The launcher owns storage policy, including after F10 saves.
                if (key is "defaults" or "vint_profile" or "vint_inherit" or "profile_revision" or "compact_cache" or "storage_mode") continue;
                if (apply && key == "console_profile") continue;
                if (key.StartsWith(EditPrefix, StringComparison.Ordinal)) continue;
                if (key.StartsWith("title.", StringComparison.Ordinal) && (reset || Removed(key))) continue;
                if (wanted.ContainsKey(key))
                {
                    // Generation requires the selected FSR path even after a live F10 upscaler change.
                    if (Changed(key) || large && (key == "render_scale" && saved[key] == "100" ||
                            key == "upscaler" && saved[key] == "native") ||
                        key is "texture_readers" or "fix_weather" or "wide_output" ||
                        (key == "upscaler" && wanted[key] == "fsr" && (wanted["frame_generation"] == "fsr-2x" ||
                            wanted["ray_regeneration"] == "on" || wanted["fsr_masks"] != "off"))) continue;
                    // Preserve unchanged F10 values in the same slot. Expanding
                    // them after vint_inherit could drop an explicitly pinned
                    // value that happened to equal the old profile default.
                    edits[key] = line.Substring(eq + 1).Trim();
                    continue;
                }
                keep.AppendLine(line);
            }
            edits.Remove("profile_revision");
            edits.Remove("vint_profile");
            var text = new StringBuilder("defaults = 2\r\n");
            if (apply) text.AppendLine("vint_profile = " + profile);
            foreach (var item in edits)
                if (item.Key != "defaults" && !item.Key.StartsWith(EditPrefix, StringComparison.Ordinal))
                    text.AppendLine(item.Key + " = " + item.Value);
            if (inherit) text.AppendLine("vint_inherit = ps5-pro");
            return text.Append(keep).ToString();
        }

        void WriteSettings(Title title, Values s, Hardware hw)
        {
            var json = new JavaScriptSerializer();
            string paths = "[paths]\r\ngame_dir = " + json.Serialize(title.Directory) +
                "\r\ncache_dir = " + json.Serialize(folder) + "\r\n";
            void Write(string name, string text)
            {
                string file = Path.Combine(home, name);
                Plain(file);
                if (Store.ReadOptional(file) != text) Store.Write(file, text, false);
            }
            Write("enginehook.toml", paths);
            const string ini = "enginehook-settings.ini", snapshot = "vint-settings.json";
            Plain(Path.Combine(home, ini));
            Plain(Path.Combine(home, snapshot));
            var desired = NativeOptions(s, hw);
            Write(ini, MergeSettings(Store.ReadOptional(Path.Combine(home, ini)), Store.ReadOptional(Path.Combine(home, snapshot)), desired));
            Write(snapshot, json.Serialize(desired));
        }
    }
}
