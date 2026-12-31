using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;

namespace Vint.Launcher
{
    internal sealed class GameLink
    {
        internal readonly string Key, Field;
        internal readonly Values Map = new Values();

        GameLink(string key, string field, string values)
        {
            Key = key; Field = field;
            foreach (var pair in values.Split('|'))
            {
                var split = pair.Split('=');
                Map[split[0]] = split.Length > 1 ? split[1] : split[0].ToLowerInvariant();
            }
        }

        internal static readonly GameLink[] All =
        {
            new GameLink("Language", "language", "English=en|Deutsch=de|Français=fr|Polski=pl|Türkçe=tr|简体中文=zh-CN|繁體中文=zh-TW"),
            new GameLink("UpscaleQuality", "upscaler_mode", "Profile=default|Native|Ultra Quality|Quality|Balanced|Performance|Ultra Performance"),
            new GameLink("FsrVersion", "fsr_version", "4.1 (FSR 4)=4.1|3.1 (FSR 3)=3.1"),
            new GameLink("FrameGen", "frame_gen", "Off|XeSS 2x|FSR 2x"),
            new GameLink("FgScheduler", "frame_pacing", "Immediate|Smooth|Smooth+|EngineHook"),
            new GameLink("FgReserve", "fg_reserve", "Off|On"),
            new GameLink("Resolution", "resolution", "4K=3840x2160|1440p=2560x1440|1080p=1920x1080|936p=1664x936|720p=1280x720|Game=default"),
            new GameLink("Ultrawide", "ultrawide", "Off|Auto (this monitor)=auto|2560x1080 (21:9)=2560x1080|3440x1440 (21:9)=3440x1440|3840x1600 (21:9)=3840x1600|5120x2160 (21:9)=5120x2160|3840x1080 (32:9)=3840x1080|5120x1440 (32:9)=5120x1440"),
            new GameLink("Window", "display_mode", "Windowed|Borderless|Fullscreen"),
            new GameLink("FrameRate", "frame_rate", "Uncapped=0"),
            new GameLink("Hdr", "hdr_mode", "Auto|Off|On"),
            new GameLink("HdrMapper", "hdr_tonemap", "Game|PhotopicDRT=photopic|Vanilla+=vanilla plus|PsychoV|Neutral"),
            new GameLink("HdrPeak", "hdr_peak", Option.HdrPeaks),
            new GameLink("HdrGame", "hdr_game_white", Option.HdrWhites),
            new GameLink("HdrUi", "hdr_ui_white", Option.HdrWhites),
            new GameLink("AntiLag", "anti_lag", "Off|On")
        };

        internal static GameLink For(string key) => All.First(x => x.Key == key);
        internal static string InterfaceCode(string value) => ToGame("Language", Option.ByKey["Language"].Read(value) ?? "English");
        internal static string ToGame(string key, string value, string fallback = "default")
        {
            if (key == "FrameRate" && Option.ByKey[key].Read(value) is string rate)
                return rate == "Uncapped" ? "0" : rate == "Profile" ? "60" : rate;
            return For(key).Map.TryGetValue(value, out var result) ? result : fallback;
        }
    }

    internal sealed class GameSettings
    {
        readonly string file, marker;
        readonly Values current, previous;
        readonly string original;

        internal GameSettings(string data, Title title)
        {
            string dir = Path.Combine(data, title.Id);
            file = Path.Combine(dir, "settings.ini");
            marker = Path.Combine(dir, "launcher-wrote.ini");
            original = Store.ReadOptional(file);
            current = Values.Parse(original);
            previous = Values.Parse(Store.ReadOptional(marker));
        }

        // An edit belongs to F10 only if this launcher still resolves to the
        // value it wrote last time. Preserve later explicit launcher changes.
        internal bool Sync(Values settings, Values game, ISet<string> edited = null)
        {
            bool FromGame(string key) => previous.ContainsKey(key) && current.ContainsKey(key)
                && current[key] != previous[key] && previous[key] == game[key];
            bool changed = false;
            void Set(string key, string value)
            {
                if (value == null || settings[key] == value || edited?.Contains(key) == true) return;
                settings[key] = value;
                changed = true;
            }
            // Before the launcher exposed this control, Standard F10 alone
            // owned the language row. Retain that choice on the first sync.
            if (!previous.ContainsKey("language") && game["language"] == "en")
                Set("Language", Option.ByKey["Language"].Read(current["language"]));
            foreach (var link in GameLink.All.Where(x => FromGame(x.Field)))
            {
                var value = current[link.Field];
                if (link.Key == "FsrVersion")
                {
                    if (value == "off") { Set("Upscaler", "Game"); continue; }
                    if (value == "default") { Set("FsrVersion", "Auto"); continue; }
                    if (link.Map.ContainsValue(value)) Set("Upscaler", "FSR");
                }
                Set(link.Key, link.Key is "FrameRate" or "FrameGen" or "Language" ? Option.ByKey[link.Key].Read(value)
                    : link.Map.FirstOrDefault(x => x.Value == value).Key
                        // A tone mapper saved by a build that still had it.
                        ?? (link.Key == "HdrMapper" ? Option.ByKey[link.Key].Read(value) : null));
            }
            foreach (var opt in Option.All.Where(o => o.Key.StartsWith("D_")))
            {
                var field = opt.Key.Substring(2);
                if (FromGame(field)) Set(opt.Key, opt.Read(current[field]));
            }
            // ray_regeneration, rain_fix, dof and vignette are live, per-session F10
            // overrides. The startup preferences intentionally win next run.
            return changed;
        }

        internal static bool Removed(string provider) =>
            Regex.IsMatch(provider, "^(dlss|xess)$", RegexOptions.IgnoreCase);

        internal void Write(Values game)
        {
            if (Store.ReadOptional(file) != original) throw new IOException("The game settings changed. Try Play again.");
            // Auto omits exposure. Clear only a value that VINT itself
            // wrote, so an unrelated in-game adjustment remains untouched.
            if (!game.ContainsKey("exposure") && previous.ContainsKey("exposure") && current["exposure"] == previous["exposure"])
                game["exposure"] = "default";
            // An earlier build may have left a provider the runner no longer has.
            foreach (string key in new[] { "upscaler", "frame_generator" })
                if (!game.ContainsKey(key) && Removed(current[key])) game[key] = "fsr";
            var pending = new Values(game);
            var text = original.Length > 0 ? original : "[untested]\r\n";
            text = Regex.Replace(text, @"(?m)^[ \t]*(\w+)[ \t]*=[^\r\n]*", match =>
            {
                string key = match.Groups[1].Value;
                if (!game.ContainsKey(key)) return match.Value;
                pending.Remove(key);
                return key + " = " + game[key];
            });
            if (pending.Count > 0)
                text = text.TrimEnd() + "\r\n" + string.Join("\r\n", pending.Select(p => p.Key + " = " + p.Value)) + "\r\n";
            Store.Write(file, text, false);
            Store.Write(marker, game.Serialize(), false);
        }
    }
}
