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
        static readonly Dictionary<string, string> Graphics = new Dictionary<string, string>
        {
            ["D_motion_blur"] = "motion_blur", ["D_particle_quality"] = "particles",
            ["D_reflection_quality"] = "reflections", ["D_rt_directional_shadows"] = "rt_sun",
            ["D_rt_dynamic_shadows"] = "rt_moving_things", ["D_global_illumination_quality"] = "global_illumination",
            ["D_texture_streaming_quality"] = "texture_streaming", ["D_hair_gpu_memory_budget"] = "hair_memory",
            ["D_lod_scale"] = "draw_distance", ["D_small_cull_threshold"] = "small_cull",
            ["D_directional_shadow_quality"] = "sun_cascades"
        };

        internal static bool Generate(Values s) => s["FrameGen"] is "FSR 2x" or "FSR 4 2x";

        internal static bool UsesFsr(Values s) => Generate(s) || s["Upscaler"] is not ("Game" or "Off");

        static string Sharpness(string selected)
        {
            if (selected == "off") return "0";
            if (decimal.TryParse(selected, System.Globalization.NumberStyles.AllowDecimalPoint,
                System.Globalization.CultureInfo.InvariantCulture, out decimal value) && value >= 0 && value <= 1)
                return ((int)(value * 100)).ToString(System.Globalization.CultureInfo.InvariantCulture);
            return "default";
        }

        internal static string[] Unsupported(Values s, Hardware hw)
        {
            var changes = new List<string>();
            void If(bool show, string note) { if (show) changes.Add(note); }
            If(s["FrameGen"] != "Off" && !Generate(s), s["FrameGen"] + " is off. Select FSR 2x or FSR 4 2x.");
            If(Generate(s) && s["Upscaler"] is "Off" or "Game", "Frame generation requires FSR 4 upscaling");
            If(s["Hdr"] == "On" && !hw.Hdr, "Enable HDR on the main display in Windows. Otherwise the game uses SDR.");
            If(s["RayRegeneration"] == "On" && !UsesFsr(s), "Ray Regeneration requires FSR 4 upscaling");
            If(s["RayRaw"] == "On" && (s["RayRegeneration"] != "On" || s["RayScope"] is "Glass" or "Water"),
                "Beer requires Ray Regeneration on opaque surfaces");
            If(UsesFsr(s) && s["FsrVersion"].StartsWith("3.1"), "FSR 4 replaces FSR 3.1");
            If(s["UpscaleQuality"] == "Ultra Performance", "FSR Performance replaces Ultra Performance");
            If(s["FsrMasks"] != "Off" && !UsesFsr(s), "Temporal masks require FSR 4");
            If(s["D_upscaler_sharpening"] != "Profile" && !UsesFsr(s), "Sharpening requires FSR 4");
            If(s["Resolution"] is "720p" or "936p", "1080p is the minimum output");
            If(s["Ultrawide"] != "Off", "Ultrawide is off");
            If(s["Window"] is "Fullscreen" or "Borderless (No Signal fix)", "Borderless window");
            If(int.TryParse(s["FrameRate"], out int fps) && fps < 20, "20 FPS minimum cap");
            If(s["Theme"] != "Purple", "The overlay uses the standard VINT colours");
            If(s["Language"] != "English", "Choose the interface language in the full renderer’s F10 menu");
            If(s["UiScale"] != "Auto", "Choose panel and text sizes in the full renderer’s F10 menu");
            If(!string.IsNullOrWhiteSpace(s["Extra"]), "Extra VINT switches are ignored");
            foreach (var opt in Option.All.Where(o => o.Key.StartsWith("D_") && o.Key != "D_upscaler_sharpening" && !Graphics.ContainsKey(o.Key)))
                If(s[opt.Key] != "Profile", opt.Label + " override stays in normal VINT");
            return changes.ToArray();
        }

        internal static Values NativeOptions(Values s, Hardware hw)
        {
            string On(string key) => s[key] == "On" ? "on" : "off";
            string size = s["Resolution"] switch {
                "Monitor" or "Profile" => hw.Height >= 2160 ? "2160p" : hw.Height >= 1440 ? "1440p" : "1080p",
                "Game" or "4K" => "2160p", "1440p" => "1440p", _ => "1080p"
            };
            bool generate = Generate(s);
            bool ray = UsesFsr(s) && s["RayRegeneration"] == "On";
            bool beer = ray && s["RayRaw"] == "On" && s["RayScope"] is "Auto" or "All" or "Opaque";
            string preset = generate && s["Upscaler"] == "Off" ? "Native" : s["UpscaleQuality"];
            if (preset == "Profile") preset = s["Console"] == "PS5 Pro" ? "Balanced" :
                size == "2160p" ? "Performance" : size == "1440p" ? "Quality" : "Native";
            var values = new Values {
                ["defaults"] = "2",
                ["profile_revision"] = "1", // Launcher snapshot only.
                ["vint_profile"] = s["Console"] switch { "PS5 Pro" => "ps5-pro", "Series S" => "series-s", _ => "series-x" },
                ["internal_resolution"] = size,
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
                ["compact_cache"] = s["ConversionMode"] == "Selective" ? "on" : "off",
                ["fsr_masks"] = s["FsrMasks"].ToLowerInvariant(),
                ["render_scale"] = preset switch { "Quality" => "67", "Balanced" => "59", "Native" => "100", _ => "50" },
                ["anti_lag"] = On("AntiLag"), ["first_person"] = On("FirstPerson"),
                ["perf_overlay"] = s["Overlay"] switch { "Expanded" => "full", "On" => "compact", _ => "off" },
                ["overlay_opacity"] = s["OverlayOpacity"].TrimEnd('%'),
                ["effect_depth_of_field"] = On("DepthOfField"), ["effect_vignette"] = On("Vignette"),
                ["effect_heat_haze"] = "off", ["effect_dark_edges"] = "off",
                ["fix_weather"] = "off", ["wide_output"] = "off",
                ["hdr"] = s["Hdr"] == "On" || s["Hdr"] == "Auto" && hw.Hdr ? "on" : "off",
                ["hdr_tonemap"] = GameLink.ToGame("HdrMapper", s["HdrMapper"], "game"),
                ["hdr_peak"] = s["HdrPeak"].ToLowerInvariant(),
                ["hdr_game_white"] = s["HdrGame"], ["hdr_ui_white"] = s["HdrUi"]
            };
            foreach (var pair in Graphics)
                if (s[pair.Key] != "Profile" && s[pair.Key].Length != 0)
                    values["title." + pair.Value] = s[pair.Key].ToLowerInvariant();
            return values;
        }

        // Native F10 saves the resolved title rows. An older expanded PS5 Pro
        // file inherits the new defaults only where its saved value matched
        // the old preset. Keep explicit launcher rows ahead of that boundary.
        internal static string MergeSettings(string current, string previous, Values wanted)
        {
            var last = new JavaScriptSerializer().Deserialize<Dictionary<string,string>>(
                string.IsNullOrWhiteSpace(previous) ? "{}" : previous);
            bool Changed(string key) => !last.TryGetValue(key, out var old) || !wanted.TryGetValue(key, out var next) || old != next;
            var saved = Values.Parse(current);
            bool known = last.TryGetValue("vint_profile", out string prior);
            bool reset = current.Length == 0 || (known && prior != wanted["vint_profile"]);
            bool migrate = !reset && prior == "ps5-pro" && saved["console_profile"] == prior &&
                !last.ContainsKey("profile_revision");
            bool inherit = !reset && wanted["vint_profile"] == "ps5-pro" &&
                (migrate || saved["vint_inherit"] == "ps5-pro");
            bool removed = last.Keys.Any(k => k.StartsWith("title.") && !wanted.ContainsKey(k));
            bool apply = reset || inherit || removed || saved.ContainsKey("vint_profile") || !saved.ContainsKey("console_profile");
            var keep = new StringBuilder();
            var edits = new Values(wanted);
            using var reader = new StringReader(current);
            string line;
            while ((line = reader.ReadLine()) != null)
            {
                int eq = line.IndexOf('=');
                string key = eq < 0 ? "" : line.Substring(0, eq).Trim();
                if (key is "defaults" or "vint_profile" or "vint_inherit" or "profile_revision") continue;
                if (apply && key == "console_profile") continue;
                if (key.StartsWith("title."))
                {
                    if (reset || last.ContainsKey(key) && !wanted.ContainsKey(key)) continue;
                }
                if (wanted.ContainsKey(key))
                {
                    // Generation requires the selected FSR path even after a live F10 upscaler change.
                    if (Changed(key) || key is "texture_readers" or "compact_cache" or "texture_filter" or "texture_bias" or "dynamic_weather" or "weather_variance" or
                        "fix_dry_rain" or "overlay_blur" or "fix_weather" or "hdr" or "wide_output" or "frame_pacing" or "frame_generation" ||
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
            if (apply) text.AppendLine("vint_profile = " + wanted["vint_profile"]);
            foreach (var item in edits)
                if (item.Key != "defaults") text.AppendLine(item.Key + " = " + item.Value);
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
