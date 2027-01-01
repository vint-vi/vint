using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;

namespace Vint.Launcher
{
    internal sealed partial class FullRenderer
    {
        // F10 rewrites the INI, expanding a preset into individual title rows.
        // Use the same merge to preview the next run as we do to launch it.
        // Reading alone never edits the launcher file. Explicit saves take a
        // snapshot of these choices, including edits made only in F10.
        static readonly Dictionary<string, string> SharedFields = new Dictionary<string, string> {
            ["Language"] = "interface_language",
            ["Ultrawide"] = "wide_output",
            ["Console"] = "vint_profile", ["Resolution"] = "internal_resolution", ["FrameRate"] = "fps_cap",
            ["Upscaler"] = "upscaler", ["FrameGen"] = "frame_generation", ["UpscaleQuality"] = "render_scale",
            ["D_upscaler_sharpening"] = "fsr_sharpness", ["FsrMasks"] = "fsr_masks", ["FgScheduler"] = "frame_pacing",
            ["AntiLag"] = "anti_lag", ["RayRegeneration"] = "ray_regeneration", ["RayScope"] = "ray_scope",
            ["RayRaw"] = "ray_raw", ["RayResolution"] = "ray_full", ["RayRough"] = "ray_rough",
            ["TextureFilter"] = "texture_filter", ["TextureBias"] = "texture_bias", ["Weather"] = "dynamic_weather",
            ["WeatherVariance"] = "weather_variance", ["RainFix"] = "fix_dry_rain", ["FirstPerson"] = "first_person",
            ["Overlay"] = "perf_overlay", ["OverlayOpacity"] = "overlay_opacity", ["OverlayBlur"] = "overlay_blur",
            ["DepthOfField"] = "effect_depth_of_field", ["Vignette"] = "effect_vignette", ["Hdr"] = "hdr",
            ["HdrMapper"] = "hdr_tonemap", ["HdrPeak"] = "hdr_peak", ["HdrGame"] = "hdr_game_white", ["HdrUi"] = "hdr_ui_white"
        };

        internal static string TitleField(string key) => Graphics.TryGetValue(key, out string name) ? "title." + name : null;
        internal static bool NativeOnly(string key) => NativeGraphics.Options.Any(o => o.Key == key);
        internal static string NativeField(Option option) => option.Key == "game_language" ? "language" : option.Key;

        internal static readonly string[] QualityLevels = { "title", "low", "medium", "high", "ultra" };
        internal static string CurrentQuality(Values native)
        {
            string profile = Profile(native);
            foreach (string level in QualityLevels)
                if (NativeGraphics.PresetFields.All(field =>
                    (native.TryGetValue(field, out string value) ? value : NativeGraphics.ProfileValue(field, profile)) ==
                        NativeGraphics.PresetValue(field, level))) return level;
            return "Custom";
        }

        // Settings::set_preset changes only ordinary level rows. Its levels
        // are per-field choices, including Medium sun cascades on Low.
        internal static void ApplyQuality(Values s, string level)
        {
            if (!QualityLevels.Contains(level)) throw new ArgumentException("Unknown graphics quality level.");
            foreach (string field in NativeGraphics.PresetFields)
            {
                string shared = Graphics.FirstOrDefault(pair => "title." + pair.Value == field).Key;
                RecordEdit(s, shared ?? field, NativeGraphics.PresetValue(field, level));
            }
        }

        // One local revision per edited control. Comparing only values misses
        // an explicit return to a previous launcher choice after an F10 edit.
        // Once acknowledged by vint-settings.json, the revision stops winning.
        const string EditPrefix = "_edit.";
        static string Token(string field) => "FullEdit_" + field.Replace('.', '_');
        static string Local(string field) => "FullValue_" + field.Replace('.', '_');

        // A full-only level (e.g. Ultra) belongs to the shared selection on
        // which it was made. A later slot, preset or regular edit supersedes it.
        static string Basis(Values s, string key) => "|" + s[key] + "|" + s["Console"];
        // The game uses the overall level only when it creates defaults.
        // Keep independent edit tokens so a later F10 tweak to either row wins.
        const string Fog = "D_volumetrics_quality";
        static readonly string[] FogFields = { "title.volumetrics_lighting", "title.volumetrics_raymarch" };
        internal static bool LocalTitleOption(string key) => key == Fog || Graphics.ContainsKey(key);
        internal static void RecordEdit(Values s, string key, string local = null)
        {
            if (key == Fog)
            {
                foreach (string row in FogFields) RecordEdit(s, row, local);
                return;
            }
            var direct = NativeGraphics.Options.FirstOrDefault(o => o.Key == key);
            string field = direct == null ? TitleField(key) : NativeField(direct);
            if (field == null && !SharedFields.TryGetValue(key, out field)) return;
            if (field == "vint_profile")
            {
                foreach (var name in s.Keys.Where(k => k.StartsWith("FullValue_title_", StringComparison.Ordinal)).ToArray())
                    s.Remove(name);
                if (local != null)
                {
                    // F10 set_profile replaces every title row. Mask the
                    // pinned D_ choices here without overwriting them.
                    foreach (string shared in Graphics.Keys) RecordEdit(s, shared, "Profile");
                    RecordEdit(s, Fog, "Profile");
                    local += "|" + s["Console"];
                }
            }
            if (local != null && FogFields.Contains(field)) s[Local(field)] = local + Basis(s, Fog);
            else if (local != null && Graphics.ContainsKey(key)) s[Local(field)] = local + Basis(s, key);
            else if (local == null || local == "Profile") s.Remove(Local(field));
            else s[Local(field)] = local;
            s[Token(field)] = Guid.NewGuid().ToString("N");
        }

        static void IncludeNativeEdits(Values wanted, Values s)
        {
            void Revision(string field)
            {
                if (Guid.TryParseExact(s[Token(field)], "N", out var id))
                    wanted[EditPrefix + field] = id.ToString("N");
            }
            foreach (string field in SharedFields.Values)
            {
                Revision(field);
                if (ExtraValue(field, s[Local(field)])) wanted[field] = s[Local(field)];
            }
            foreach (string console in new[] { "Series S", "Series X", "PS5", "PS5 Pro" })
                if (s[Local("vint_profile")] == console + "|" + s["Console"])
                    wanted["vint_profile"] = ProfileId(console);
            foreach (var pair in Graphics)
            {
                string field = "title." + pair.Value;
                Revision(field);
                string local = s[Local(field)];
                if (local.Length == 0) continue;
                string basis = Basis(s, pair.Key);
                if (local == "Profile" + basis) wanted.Remove(field);
                else if (local == "title" + basis) wanted[field] = "title";
                else
                    foreach (string level in NativeGraphics.Choices(field))
                        if (local == level + basis && (!NativeGraphics.Advanced(field) || Option.ByKey[pair.Key].Values.Contains(level)))
                            wanted[field] = level;
            }
            // Use the catalog as an allowlist. No arbitrary key or text from
            // the launcher INI can reach the native settings parser.
            foreach (var option in NativeGraphics.Options)
            {
                string field = NativeField(option);
                Revision(field);
                if (FogFields.Contains(field))
                {
                    string basis = Basis(s, Fog), edit = s[Local(field)];
                    string level = edit.EndsWith(basis, StringComparison.Ordinal)
                        ? option.Read(edit.Substring(0, edit.Length - basis.Length))
                        : option.Read(edit) ?? Option.ByKey[Fog].Read(s[Fog]);
                    if (level != null && level != "Profile") wanted[field] = level;
                    continue;
                }
                if (!s.ContainsKey(Local(field))) continue;
                string value = option.Read(s[Local(field)]);
                if (value != null && value != "Profile")
                    wanted[field] = field == "frame_log_key" ? value : value.ToLowerInvariant();
            }
        }

        internal static Values ReadNative(string text)
        {
            var result = new Values();
            using var input = new StringReader(text);
            string line;
            while ((line = input.ReadLine()) != null)
            {
                int eq = line.IndexOf('=');
                if (eq > 0) result[line.Substring(0, eq).Trim()] = line.Substring(eq + 1).Trim();
            }
            return result;
        }

        internal static string Profile(Values native) => native.ContainsKey("vint_profile")
            ? native["vint_profile"] : native["console_profile"];

        static string FromNative(Option option, string raw)
        {
            // F10 offers additional languages. Show those as display-only
            // choices and leave the saved native value alone until edited.
            if (option.Key == "Language")
                return option.Read(raw) ?? (raw.ToLowerInvariant() switch {
                    "it" => "Italiano (F10)", "es" => "Español (F10)", "pt-br" => "Português (Brasil, F10)",
                    "ru" => "Русский (F10)", "ja" => "日本語 (F10)", "ko" => "한국어 (F10)", _ => null
                });
            // Native Auto follows the display. Launcher Auto has always meant
            // 60 in full mode. Keep exact F10 caps visible until edited.
            if (option.Key == "FrameRate")
            {
                if (raw == "auto") return "F10 Auto";
                if (ExtraValue("fps_cap", raw)) return raw;
            }
            string value = (option.Key, raw) switch {
                ("Console", "ps5-pro") => "PS5 Pro", ("Console", "series-x") => "Series X",
                ("Console", "series-s") => "Series S", ("Console", "ps5") => "PS5",
                ("Console", "none") => "Game (F10)",
                ("Resolution", "2160p") => "4K", ("Upscaler", "rockstar") => "Game", ("Upscaler", "native") => "Off",
                ("Ultrawide", _) => GameLink.For(option.Key).Map.FirstOrDefault(p => p.Value == raw).Key,
                ("FrameGen", "fsr-2x") => "FSR 2x", ("RayResolution", "on") => "Full", ("RayResolution", "off") => "Half",
                ("UpscaleQuality", "100") => "Native", ("UpscaleQuality", "77") => "Ultra Quality",
                ("UpscaleQuality", "67") => "Quality", ("UpscaleQuality", "59") => "Balanced", ("UpscaleQuality", "50") => "Performance",
                ("Overlay", "compact") => "On", ("Overlay", "full") => "Expanded", ("OverlayOpacity", _) => raw + "%",
                ("TextureFilter", _) when raw != "game" => raw + "x", ("TextureBias", "match") => "Match output",
                ("D_upscaler_sharpening", "default") => "Profile", ("D_upscaler_sharpening", "0") => "off",
                ("D_upscaler_sharpening", _) when int.TryParse(raw, out int sharp) =>
                    (sharp / 100m).ToString("0.0#", CultureInfo.InvariantCulture),
                ("HdrMapper", _) => GameLink.For(option.Key).Map.FirstOrDefault(p => p.Value == raw).Key,
                _ => raw
            };
            if (value != raw && value is "PS5" or "Game (F10)") return value;
            return value == null ? null : option.Read(value);
        }

        internal static Values Project(Values s, Hardware hw, string current, string previous, out Values native)
        {
            var wanted = NativeOptions(s, hw);
            native = ReadNative(MergeSettings(current, previous, wanted));
            // Older F10 files used the overlay scale for both sizes.
            if (!native.ContainsKey("counter_size") && native.TryGetValue("overlay_scale", out string scale))
                native["counter_size"] = scale switch { "1" => "small", "3" => "large", _ => "medium" };
            var view = new Values(s);
            foreach (var p in SharedFields)
            {
                string value = p.Key == "Console" ? Profile(native) : native[p.Value];
                if (value.Length > 0 && (value != wanted[p.Value] || p.Key == "Console" || ExtraValue(p.Value, s[Local(p.Value)])))
                    view[p.Key] = FromNative(Option.ByKey[p.Key], value) ?? value;
            }
            foreach (var p in Graphics)
            {
                string field = "title." + p.Value;
                string value = native[field];
                if (value == "title") view[p.Key] = "title";
                else if (value.Length == 0 || s[p.Key] == "Profile" &&
                    value == NativeGraphics.ProfileValue(field, Profile(native)) && !wanted.ContainsKey(field))
                    view[p.Key] = "Profile";
                else view[p.Key] = value;
            }
            foreach (var option in NativeGraphics.Options)
            {
                string field = NativeField(option);
                string value = native[field];
                if (value.Length == 0 && field.StartsWith("title.", StringComparison.Ordinal))
                {
                    value = NativeGraphics.ProfileValue(field, Profile(native));
                    if (value == "title") value = "Profile";
                }
                view[option.Key] = value.Length == 0 ? option.Values[0] : option.Read(value) ?? value;
            }
            string lighting = native[FogFields[0]], march = native[FogFields[1]];
            string profile = Profile(native);
            bool Auto(string key, string value) => !wanted.ContainsKey(key) &&
                (value.Length == 0 || value == NativeGraphics.ProfileValue(key, profile));
            view[Fog] = Auto(FogFields[0], lighting) && Auto(FogFields[1], march) ? "Profile"
                : lighting == march && lighting.Length > 0 ? lighting : "Custom";
            return view;
        }
    }

    internal partial class Shell
    {
        string nativeIni = "", nativeSnapshot = "";
        Values nativeValues = new Values(), projection;
        internal Values DisplaySettings => projection != null ? projection : Settings;

        bool ReloadNative()
        {
            if (Files == null) return false;
            string Read(string name)
            {
                string path = Path.Combine(Files.Root, "native-data", name);
                FullRenderer.Plain(path);
                return Store.ReadOptional(path);
            }
            try
            {
                string ini = Read("enginehook-settings.ini"), snapshot = Read("vint-settings.json");
                if (nativeIni == ini && nativeSnapshot == snapshot) return false;
                nativeIni = ini;
                nativeSnapshot = snapshot;
                return true;
            }
            catch (Exception ex) { Notify("Could not read F10 settings. " + ex.Message, true); return false; }
        }

        void ProjectNative()
        {
            projection = null;
            try { projection = FullRenderer.Project(Settings, Machine, nativeIni, nativeSnapshot, out nativeValues); }
            catch (Exception ex)
            {
                nativeValues = new Values();
                nativeIni = nativeSnapshot = "";
                Notify("Could not preview F10 settings. " + ex.Message, true);
            }
        }

        void SetNativeSetting(string field, string value)
        {
            FullRenderer.RecordEdit(Settings, field, value);
            ProjectNative();
            Changed();
        }

        string Selected(Option option) => DisplaySettings.TryGetValue(option.Key, out var value) ? value : option.Values[0];
    }
}
