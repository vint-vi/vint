using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Web.Script.Serialization;
using System.Xml;
using System.Xml.Linq;

namespace Vint.Launcher
{
    internal sealed class Values : Dictionary<string, string>
    {
        internal Values() : base(StringComparer.OrdinalIgnoreCase) { }
        internal Values(IDictionary<string,string> source) : base(source, StringComparer.OrdinalIgnoreCase) { }
        internal new string this[string key]
        {
            get => TryGetValue(key, out var value) ? value : "";
            set => base[key] = value ?? "";
        }

        internal static Values Parse(string text)
        {
            var result = new Values();
            using var reader = new StringReader(text);
            // Skip lines damaged by an interrupted write. Null characters would block every later save.
            string line;
            while ((line = reader.ReadLine()) != null)
            {
                var match = Regex.Match(line, @"^\s*(\w+)\s*=(.*)$");
                if (match.Success && line.IndexOf('\0') < 0) result[match.Groups[1].Value] = match.Groups[2].Value.Trim();
            }
            return result;
        }

        internal string Serialize()
        {
            if (AnyInvalid()) throw new InvalidDataException("Remove line breaks and null characters from settings.");
            return string.Join("\r\n", this.Select(x => x.Key + "=" + x.Value)) + "\r\n";
        }
        bool AnyInvalid() => this.Any(x => x.Value.IndexOfAny(new[] { '\n', '\r', '\0' }) >= 0);
    }

    internal sealed class Title
    {
        internal readonly string Directory, Executable, Id, Name;
        internal Title(string directory, string executable, string id, string name)
        {
            Directory = directory; Executable = executable; Id = id; Name = name;
        }

        internal static Title Read(string directory)
        {
            directory = Path.GetFullPath(directory);
            string file = Path.Combine(directory, "MicrosoftGame.Config");
            if (!File.Exists(file)) throw new InvalidDataException("Choose the folder containing MicrosoftGame.Config.");
            using var xml = XmlReader.Create(file, new XmlReaderSettings
            {
                DtdProcessing = DtdProcessing.Prohibit, XmlResolver = null, MaxCharactersInDocument = 4 * 1024 * 1024
            });
            var document = XDocument.Load(xml);
            string Attr(string element, string attr) =>
                document.Descendants().FirstOrDefault(n => n.Name.LocalName == element)?.Attribute(attr)?.Value.Trim();
            var exe = Attr("Executable", "Name");
            var id = document.Descendants().FirstOrDefault(n => n.Name.LocalName == "TitleId")?.Value.Trim() ?? "";
            if (!Regex.IsMatch(id, @"\A[0-9A-Fa-f]+\z")) throw new InvalidDataException("Missing or invalid title ID in MicrosoftGame.Config.");
            if (string.IsNullOrEmpty(exe) || Path.IsPathRooted(exe) || exe.Contains(":") ||
                !exe.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Missing or invalid executable in MicrosoftGame.Config.");
            var path = Path.GetFullPath(Path.Combine(directory, exe));
            if (!path.StartsWith(directory.TrimEnd('\\') + "\\", StringComparison.OrdinalIgnoreCase) || !File.Exists(path))
                throw new InvalidDataException("The configured game executable is missing from this folder.");
            var name = Attr("ShellVisuals", "DefaultDisplayName");
            if (string.IsNullOrWhiteSpace(name) || name.StartsWith("ms-resource:", StringComparison.OrdinalIgnoreCase))
                name = Path.GetFileNameWithoutExtension(exe);
            return new Title(directory, path, id.ToUpperInvariant(), name);
        }
    }

    internal static class Preferences
    {
        // VINT, 2026-12-31. Only the complete package can start in Direct.
        internal static Values Defaults(bool nativeInstalled = false)
        {
            var result = new Values
            {
                ["GameDir"] = "", ["Profile"] = "Auto", ["FrameGen"] = "Off", ["FrameRate"] = "60", ["FgScheduler"] = "Smooth", ["AntiLag"] = "On",
                ["CrashFix"] = "Auto", ["Compile"] = "Smooth", ["ModMenu"] = "Off", ["FullRendererCustomMods"] = "Off", ["Window"] = "Borderless",
                ["CrashReports"] = "Ask", ["TesterKey"] = "", ["AutoHideHelp"] = "Off",
                ["ShowUltraPill"] = "Off", ["Controls"] = "Auto", ["Overlay"] = "Off",
                ["MenuGuide"] = "On", ["OverlayOpacity"] = "80%", ["OverlayBlur"] = "Off", ["Intro"] = "Skip",
                ["Ultrawide"] = "Off", ["Prompts"] = "Auto",
                ["DsStrength"] = "Strong", ["DsHaptics"] = "Auto", ["DsTouchpad"] = "Off", ["FirstPerson"] = "Off", ["Hdr"] = "Auto",
                ["HdrMapper"] = "Game", ["HdrPeak"] = "Auto", ["HdrGame"] = "203", ["HdrUi"] = "203",
                ["FsrVersion"] = "Auto", ["CrashData"] = "Off", ["Extra"] = "", ["Shortcut"] = "",
                ["CacheDir"] = "", ["FullRendererFolder"] = "", ["ConversionMode"] = "Direct", ["TextureReaders"] = "1",
                ["SmoothOnce"] = "6", ["Theme"] = "Purple", ["Language"] = "English",
                ["UiScale"] = "Auto", ["CrashSeen"] = "", ["StreamBudget"] = "Auto", ["Vignette"] = "Off",
                ["RayRegeneration"] = "Off", ["RayScope"] = "Auto", ["RayRaw"] = "Off",
                ["RayResolution"] = "Half", ["RayRough"] = "Off", ["FsrMasks"] = "Off",
                ["TextureFilter"] = "16x", ["TextureBias"] = "Off",
                ["Weather"] = "Seasonal", ["WeatherVariance"] = "High", ["RainFix"] = "Off", ["CompileThreads"] = "Auto",
                ["WaveWidth"] = "Auto", ["DepthOfField"] = "On", ["Ultimate"] = "On", ["VintageViceCity"] = "On",
                ["Mods"] = "On", ["ShaderOptSeen"] = "", ["DebugMode"] = "Off",
                ["RayTracing"] = "Profile", ["AutoUpdate"] = "On",
                ["FullRenderer"] = nativeInstalled ? "On" : "Off", ["Console"] = "PS5 Pro", ["RuntimeRecording"] = "Lightweight"
            };
            foreach (var opt in Option.All)
                if (!result.ContainsKey(opt.Key))
                    result[opt.Key] = opt.Switches != null ? "On" // the combined Runtime work
                        : opt.Page == Section.Experiments ? opt.Values[0] : "Profile"; // experiments start off
            return result;
        }

        internal static Values UpgradeOptions(IDictionary<string,string> source)
        {
            var saved = new Values(source);
            var result = new Values();
            // The original Ultimate switch controlled both packs. Preserve it
            // in old INIs, imported settings and profile slots until split.
            if (!saved.ContainsKey("VintageViceCity") && Option.ByKey["Ultimate"].Read(saved["Ultimate"]) is string edition)
                result["VintageViceCity"] = edition;

            // Builds up to 2026.12.29 saved a switch for each Runtime version,
            // V2 to V9. All off meant no choice was made, so use today's defaults.
            var combined = Option.All.Where(o => o.Switches != null).ToArray();
            var old = saved.Keys.Where(k => k != "V5Mode" && Regex.IsMatch(k, "^(V[2-9][A-Z]|RuntimeV1$)")).ToArray();
            if (combined.Any(o => saved.ContainsKey(o.Key)) || !old.Any(k => k.StartsWith("V"))) return result;
            bool WasOn(string name) => saved[name.Replace("_", "")].Equals("On", StringComparison.OrdinalIgnoreCase);
            bool chosen = old.Any(WasOn);
            var defaults = Defaults();
            foreach (var opt in combined)
                result[opt.Key] = !chosen ? defaults[opt.Key]
                    : opt.Switches.Any(x => x != "V8_CONSOLIDATE" && WasOn(x)) ? "On" : "Off";
            if (chosen && result["RuntimeRecording"] == "On")
                result["RuntimeRecording"] = WasOn("V5Profile") && Option.ByKey["RuntimeRecording"].Read(saved["V5Mode"]) is string mode
                    && mode != "Off" ? mode : "Lightweight";
            if (WasOn("V4Profile") && result["RuntimeRecording"] != "Hitch capture") result["RuntimeRecording"] = "Detailed";
            // V9 consolidation bypassed structure reuse even when it was selected.
            if (WasOn("V9Consolidate")) result["V8Structures"] = "Off";
            return result;
        }

        internal static string CleanExtra(string text) => string.Join(";", (text ?? "").Split(';')
            .Select(x => x.Trim()).Where(x => x.Length > 0 &&
            !Regex.IsMatch(x, @"^VINT_(INPUT_SCRIPT|NATIVE_(?!(MOUSE|OUTPUT|SIZE)\s*=)\w+|PIECES_SHARED_GRAPHICS)\s*=", RegexOptions.IgnoreCase)));

        internal const string LightingSelection =
            "39f0e9aeb156a61c=295698432," + LightingTail;
        const string LightingTail =
            "87df99711607dd60=67108864,5cf00dc39042edaf=101187584," +
            "915ed81ea580a276=67108864,34fb51b8a0312e82=33554432,f0c91b4d2578f5bf=33554432," +
            "5a51983c7d66607b=33554432,9938c251a313fe28=33554432";

        internal static string[] LightingSwitches(string selection) => new[] {
            "VINT_RT_RECORD_BATCH=1", "VINT_RECORDER_SIBLINGS=2", "VINT_TABLE_RECORDS=1", "VINT_ROOT_SPANS=1",
            "VINT_SHADER_TUNE=" + selection };

        internal static bool TrySeparateMemory(string extra, out bool remove, out string next)
        {
            const string separate = "VINT_ALIAS_SHARE=0";
            var switches = CleanExtra(extra).Split(new[] { ';' }, StringSplitOptions.RemoveEmptyEntries);
            var overlap = switches.Where(t => Regex.IsMatch(t, @"^VINT_ALIAS_(SHARE|PACK)\s*=", RegexOptions.IgnoreCase)).ToArray();
            remove = overlap.Length == 1 && overlap[0] == separate;
            next = extra;
            if (!remove && overlap.Length != 0) return false;
            next = string.Join(";", remove ? switches.Where(t => t != separate) : switches.Concat(new[] { separate }));
            return true;
        }

        internal static bool TryLightingTrial(string extra, out bool remove, out string next)
        {
            var trial = LightingSwitches(LightingSelection);
            var current = CleanExtra(extra).Split(new[] { ';' }, StringSplitOptions.RemoveEmptyEntries);
            var keys = new HashSet<string>(trial.Select(t => t.Split('=')[0]), StringComparer.OrdinalIgnoreCase);
            var matching = current.Where(t => keys.Contains(t.Split('=')[0].Trim())).ToArray();
            // Users may have the exact earlier four-switch trial saved in a local slot.
            // Keep it removable without treating a custom selection as ours.
            if (matching.Length == 4)
                trial = new[] { "VINT_RECORDER_SIBLINGS=1", "VINT_TABLE_RECORDS=1", "VINT_ROOT_SPANS=1",
                    "VINT_SHADER_TUNE=39f0e9aeb156a61c=27262976," + LightingTail };
            remove = matching.Length == trial.Length && trial.All(t => matching.Contains(t));
            next = extra;
            if (!remove && matching.Length != 0) return false;
            next = string.Join(";", remove ? current.Where(t => !trial.Contains(t)) : current.Concat(trial));
            return true;
        }

        internal static Values Load(string text, bool nativeInstalled = false)
        {
            var source = Values.Parse(text);
            // A populated file from before renderer selection used Standard.
            // Preserve it, and preserve an early Full install with no mode key.
            var result = Defaults(nativeInstalled && source.Count == 0);
            foreach (var entry in source)
            {
                if (entry.Key.StartsWith("Native", StringComparison.OrdinalIgnoreCase)) continue;
                string value = entry.Value;
                if (Option.ByKey.TryGetValue(entry.Key, out var opt))
                {
                    if (entry.Key.StartsWith("D_") && Regex.IsMatch(value, @"^\W*ultra$", RegexOptions.IgnoreCase))
                        value = "high";
                    value = opt.Read(value) ?? result[entry.Key];
                }
                result[entry.Key] = value;
            }
            result["ConversionMode"] = source["ConversionMode"].ToLowerInvariant() switch {
                "full" => "Full",
                "selective" => "Selective",
                "" when result["FullRenderer"] == "On" && source.ContainsKey("FullRenderer") => "Full",
                _ => "Direct"
            };
            if (result["TextureReaders"] is not ("2" or "4" or "8")) result["TextureReaders"] = "1";
            foreach (var entry in UpgradeOptions(source)) result[entry.Key] = entry.Value;
            result["Language"] = Regex.Replace(result["Language"], @"\s*\([^)]+\)$", "");
            result["Extra"] = CleanExtra(result["Extra"]);
            if (result["Profile"] == "Ultra") result["Profile"] = "Auto";
            result["ShowUltraPill"] = "Off";
            // Preserve explicit rendering choices even for old installs. New defaults
            // fill missing fields only.
            if (!int.TryParse(result["SmoothOnce"], out var revision) || revision < 6)
                result["SmoothOnce"] = "6";
            return result;
        }

        internal static Values Export(Values source)
        {
            var result = new Values();
            foreach (var opt in Option.All.Where(x => x.Key != "MenuGuide" && x.Key != "FullRenderer" && x.Key != "FullRendererCustomMods")) result[opt.Key] = source[opt.Key];
            return result;
        }

        internal static Values Import(string text)
        {
            var result = new Values();
            var source = new Values();
            using var reader = new StringReader(text);
            string line;
            while ((line = reader.ReadLine()) != null)
            {
                int separator = line.IndexOf('=');
                if (separator > 0) source[line.Substring(0, separator).Trim()] = line.Substring(separator + 1).Trim();
                if (separator > 0 && Option.ByKey.TryGetValue(line.Substring(0, separator).Trim(), out var opt)
                    && opt.Key != "MenuGuide" && opt.Key != "FullRenderer" && opt.Key != "FullRendererCustomMods" && opt.Read(line.Substring(separator + 1)) is string value)
                    result[opt.Key] = value;
            }
            foreach (var entry in UpgradeOptions(source)) result[entry.Key] = entry.Value;
            return result;
        }

        // A preset can explicitly restore a value that F10 changed while
        // the saved launcher value stayed the same. Only touch its own keys.
        internal static void RecordPreset(Values target, IEnumerable<string> keys)
        {
            if (target["FullRenderer"] != "On") return;
            foreach (string key in keys) FullRenderer.RecordEdit(target, key);
        }

        internal static void IndoorNative(Values s)
        {
            IndoorQuality(s);
            s["Console"] = "PS5 Pro";
            foreach (string field in ("texture_streaming_quality directional_shadow_quality reflection_quality " +
                "global_illumination_quality rt_directional_shadows rt_dynamic_shadows volumetrics_quality " +
                "particle_quality hair_gpu_memory_budget").Split(' '))
                s["D_" + field] = "Profile";
            s["Resolution"] = "4K";
            s["UpscaleQuality"] = "Native";
            s["FgScheduler"] = "Smooth";
            s["Overlay"] = "Expanded";
            RecordPreset(s, new[] { "Console", "Resolution", "UpscaleQuality", "FgScheduler", "Overlay" });
        }

        internal static void IndoorQuality(Values s)
        {
            s["Resolution"] = "1440p";
            s["Upscaler"] = "FSR";
            s["FsrVersion"] = "4.1 (FSR 4)";
            s["UpscaleQuality"] = "Quality";
            s["FrameRate"] = "60";
            s["Compile"] = "Complete";
            s["FrameGen"] = s["RayRegeneration"] = s["Ultrawide"] = s["Vignette"] = "Off";
            s["D_motion_blur"] = "off";
            s["D_upscaler_sharpening"] = "0.2";
            RecordPreset(s, new[] { "Resolution", "Upscaler", "UpscaleQuality", "FrameRate", "FrameGen",
                "RayRegeneration", "Vignette", "D_motion_blur", "D_upscaler_sharpening" });
        }

        internal static void Recommend(Values s, Hardware hw)
        {
            var defaults = Defaults();
            var keys = new[] { "FrameGen", "FgScheduler", "AntiLag", "Compile", "CrashFix", "CrashData", "Window",
                "Console", "Resolution", "Upscaler", "UpscaleQuality", "FrameRate", "FsrVersion", "StreamBudget" };
            foreach (var key in keys) s[key] = defaults[key];
            foreach (var opt in Option.All.Where(o => o.Group == "Runtime")) s[opt.Key] = defaults[opt.Key];
            // Series X keeps the automatic detail reductions for smaller cards.
            if (hw.Low) s["Console"] = "Series X";
            s["Profile"] = hw.Series;
            if (!hw.Low && (hw.Generation == "RDNA2" || hw.Vram < 16)) s["UpscaleQuality"] = "Quality";
            if (hw.Threads < 12) s["FrameRate"] = "40";
            if (hw.Height < 1080) s["Resolution"] = "Monitor";
            RecordPreset(s, keys);
        }
    }

    // Preserve the exact public field name in the original JSON contract.
    internal sealed class Slot
    {
        public string Saved { get; set; }
        public string Extra { get; set; }
        public string Profile { get; set; }
        public Dictionary<string,string> Settings { get; set; }

        internal static Slot From(Values s, bool local) => new Slot
        {
            Saved = DateTime.Now.ToString("s"), Profile = s["Profile"],
            Extra = local ? Preferences.CleanExtra(s["Extra"]) : null,
            Settings = Option.All.Where(x => x.Portable).ToDictionary(x => x.Key, x => s[x.Key])
        };

        internal void Apply(Values target, bool local)
        {
            if (Settings == null) throw new InvalidDataException("No launcher settings were found in this profile.");
            var changes = new Values();
            foreach (var entry in Settings)
            {
                if (Option.ByKey.TryGetValue(entry.Key, out var opt) && opt.Portable && opt.Read(entry.Value) is string value)
                    changes[opt.Key] = value;
            }
            foreach (var entry in Preferences.UpgradeOptions(Settings)) changes[entry.Key] = entry.Value;
            if (changes.Count == 0) throw new InvalidDataException("This profile contains no matching VINT settings.");
            if (new[] { "Auto", "RX 9000", "RX 7000", "RX 6000", "Other" }.Contains(Profile)) changes["Profile"] = Profile;
            if (local) changes["Extra"] = Preferences.CleanExtra(Extra);
            changes.Serialize(); // validate before applying any key
            foreach (var change in changes) target[change.Key] = change.Value;
            Preferences.RecordPreset(target, changes.Keys);
        }
    }

    internal sealed class Store
    {
        internal readonly string Root, Bin, Engine, Ini, Profiles, Data, Logs;
        internal string PackageVersion { get; private set; }
        internal string Version { get; private set; }
        readonly object gate = new object();
        string original, slotsText;

        internal Store(string root)
        {
            Root = Path.GetFullPath(root);
            Bin = Path.Combine(Root, "bin");
            Engine = Path.Combine(Bin, "vint.exe");
            Ini = Path.Combine(Root, "vint.ini");
            Profiles = Path.Combine(Root, "profiles.json");
            Data = Path.Combine(Root, "data");
            Logs = Path.Combine(Root, "logs");
            RefreshVersion();
        }

        internal void RefreshVersion()
        {
            PackageVersion = ReadOptional(Path.Combine(Root, "version.txt")).Trim();
            Version = RunnerUpdate.ReadVersion(Engine) ?? PackageVersion;
        }

        internal static string ReadOptional(string file) => File.Exists(file) ? File.ReadAllText(file) : "";

        internal Values Load()
        {
            lock (gate)
            {
                original = ReadOptional(Ini);
                var s = Preferences.Load(original, FullRenderer.Enabled(this));
                if (string.IsNullOrEmpty(s["GameDir"]))
                {
                    var parent = Path.GetDirectoryName(Root.TrimEnd('\\'));
                    foreach (var possible in new[] { parent, Root, Path.Combine(parent ?? Root, "game") })
                    {
                        if (possible == null || !File.Exists(Path.Combine(possible, "MicrosoftGame.Config"))) continue;
                        try { s["GameDir"] = Title.Read(possible).Directory; break; }
                        catch (Exception ex) when (ex is XmlException || ex is InvalidDataException || ex is IOException || ex is ArgumentException) { }
                    }
                }
                return s;
            }
        }

        internal void Save(Values s)
        {
            lock (gate)
            {
                var data = s.Serialize();
                if (ReadOptional(Ini) != original)
                    throw new IOException("Settings changed in another window. Reload the file before making more changes.");
                if (data == original) return;
                Write(Ini, data);
                original = data;
            }
        }

        internal Dictionary<string,Slot> ReadSlots()
        {
            lock (gate)
            {
                slotsText = ReadOptional(Profiles);
                if (string.IsNullOrWhiteSpace(slotsText)) return new Dictionary<string,Slot>();
                return new JavaScriptSerializer().Deserialize<Dictionary<string,Slot>>(slotsText)
                    ?? throw new InvalidDataException("Invalid profiles.json. Your saved profiles have been left intact.");
            }
        }

        internal Dictionary<string,Slot> SaveSlot(int number, Values s)
        {
            if (number < 1 || number > 5) throw new ArgumentOutOfRangeException(nameof(number));
            lock (gate)
            {
                if (ReadOptional(Profiles) != slotsText) throw new IOException("Profiles changed. Reload before saving this slot.");
                var slots = ReadSlots();
                slots["Slot" + number] = Slot.From(s, true);
                var data = new JavaScriptSerializer().Serialize(slots);
                Write(Profiles, data);
                slotsText = data;
                return slots;
            }
        }

        internal static void Write(string file, string text, bool bom = true)
        {
            Paths.CheckOutput(file);
            Directory.CreateDirectory(Path.GetDirectoryName(file));
            var temp = file + "." + Guid.NewGuid().ToString("N") + ".tmp";
            try
            {
                File.WriteAllText(temp, text, new UTF8Encoding(bom));
                if (File.Exists(file)) File.Replace(temp, file, null);
                else File.Move(temp, file);
            }
            finally { if (File.Exists(temp)) File.Delete(temp); }
        }

        internal string Cache(Values s)
        {
            if (!string.IsNullOrWhiteSpace(s["CacheDir"])) return Path.GetFullPath(Path.Combine(Root, s["CacheDir"]));
            var shared = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "vint", "cache");
            var local = Path.Combine(Root, "cache");
            const string probe = @"pipelines\created-pipelines.bin";
            return !File.Exists(Path.Combine(shared, probe)) && Directory.Exists(local)
                && Directory.EnumerateFileSystemEntries(local).Any() ? local : shared;
        }
    }
}
