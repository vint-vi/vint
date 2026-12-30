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
            ["D_texture_streaming_quality"] = "texture_streaming", ["D_hair_gpu_memory_budget"] = "hair_memory"
        };

        internal static string[] Unsupported(Values s, Hardware hw)
        {
            var changes = new List<string>();
            void If(bool show, string note) { if (show) changes.Add(note); }
            If(s["FrameGen"] != "Off", "Frame generation is off");
            If(s["Hdr"] == "On" || s["Hdr"] == "Auto" && hw.Hdr, "SDR replaces HDR");
            If(s["RayRegeneration"] == "On", "Ray Regeneration is off");
            If(s["RayRaw"] == "On", "Beer reflections are off");
            If(s["ModMenu"] == "On", "VISE is off");
            If(s["Upscaler"] is not ("Off" or "Game") && s["FsrVersion"].StartsWith("3.1"), "FSR 4 replaces FSR 3.1");
            If(s["UpscaleQuality"] == "Ultra Performance", "FSR Performance replaces Ultra Performance");
            If(s["FsrMasks"] != "Off", "VINT temporal masks are off");
            If(s["Resolution"] is "720p" or "936p", "1080p is the minimum output");
            If(s["Ultrawide"] != "Off", "Ultrawide is off");
            If(s["Window"] is "Fullscreen" or "Borderless (No Signal fix)", "Borderless window");
            If(s["FgScheduler"] != "Immediate", "EngineHook controls pacing. VINT " + s["FgScheduler"] + " is unavailable.");
            If(int.TryParse(s["FrameRate"], out int fps) && fps < 20, "20 FPS minimum cap");
            If(s["TextureFilter"] != "Game" || s["TextureBias"] != "Off", "VINT texture filtering and sharpness overrides are off");
            If(s["Weather"] != "Off" || s["RainFix"] == "On", "VINT weather and rain fixes are off");
            If(s["OverlayBlur"] == "On", "Overlay blur is off");
            If(s["Theme"] != "Purple", "The overlay uses the standard VINT colours");
            If(s["Language"] != "English", "Choose the interface language in the full renderer’s F10 menu");
            If(s["UiScale"] != "Auto", "Choose panel and text sizes in the full renderer’s F10 menu");
            If(!string.IsNullOrWhiteSpace(s["Extra"]), "Extra VINT switches are ignored");
            foreach (var opt in Option.All.Where(o => o.Key.StartsWith("D_") && !Graphics.ContainsKey(o.Key)))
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
            string preset = s["UpscaleQuality"];
            if (preset == "Profile") preset = s["Console"] == "PS5 Pro" ? "Balanced" :
                size == "2160p" ? "Performance" : size == "1440p" ? "Quality" : "Native";
            var values = new Values {
                ["defaults"] = "2",
                ["vint_profile"] = s["Console"] switch { "PS5 Pro" => "ps5-pro", "Series S" => "series-s", _ => "series-x" },
                ["internal_resolution"] = size,
                ["fps_cap"] = int.TryParse(s["FrameRate"], out int fps) ? Math.Max(20, Math.Min(fps, 1000)).ToString() :
                    s["FrameRate"] == "Uncapped" ? "uncapped" : "60",
                ["upscaler"] = s["Upscaler"] switch { "Off" => "native", "Game" => "rockstar", _ => "fsr" },
                ["fsr4_model"] = "auto",
                ["render_scale"] = preset switch { "Quality" => "67", "Balanced" => "59", "Native" => "100", _ => "50" },
                ["anti_lag"] = On("AntiLag"), ["first_person"] = On("FirstPerson"),
                ["perf_overlay"] = s["Overlay"] switch { "Expanded" => "full", "On" => "compact", _ => "off" },
                ["overlay_opacity"] = s["OverlayOpacity"].TrimEnd('%'),
                ["effect_depth_of_field"] = On("DepthOfField"), ["effect_vignette"] = On("Vignette"),
                ["effect_heat_haze"] = "off", ["effect_dark_edges"] = "off",
                ["fix_weather"] = "off", ["wide_output"] = "off", ["hdr"] = "off"
            };
            foreach (var pair in Graphics)
                if (s[pair.Key] != "Profile" && s[pair.Key].Length != 0)
                    values["title." + pair.Value] = s[pair.Key].ToLowerInvariant();
            return values;
        }

        // Apply a console table only on a profile change. The native F10 editor
        // expands the table into individual title.* values when saving.
        internal static string MergeSettings(string current, string previous, Values wanted)
        {
            var last = new JavaScriptSerializer().Deserialize<Dictionary<string,string>>(
                string.IsNullOrWhiteSpace(previous) ? "{}" : previous);
            bool Changed(string key) => !last.TryGetValue(key, out var old) || !wanted.TryGetValue(key, out var next) || old != next;
            bool profile = current.Length == 0 || Changed("vint_profile") ||
                last.Keys.Any(k => k.StartsWith("title.") && !wanted.ContainsKey(k));
            var keep = new StringBuilder();
            var edits = new Values(wanted);
            using var reader = new StringReader(current);
            string line;
            while ((line = reader.ReadLine()) != null)
            {
                int eq = line.IndexOf('=');
                string key = eq < 0 ? "" : line.Substring(0, eq).Trim();
                if (key == "defaults") continue;
                if (profile && (key == "console_profile" || key.StartsWith("title."))) continue;
                if (wanted.ContainsKey(key))
                {
                    if (Changed(key) || key == "fix_weather" || key == "hdr" || key == "wide_output") continue;
                    edits.Remove(key);
                }
                keep.AppendLine(line);
            }
            if (!profile) edits.Remove("vint_profile");
            var text = new StringBuilder("defaults = 2\r\n");
            foreach (var item in edits)
                if (item.Key != "defaults") text.AppendLine(item.Key + " = " + item.Value);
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
