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
            string line;
            while ((line = reader.ReadLine()) != null)
            {
                var match = Regex.Match(line, @"^\s*(\w+)\s*=(.*)$");
                if (match.Success) result[match.Groups[1].Value] = match.Groups[2].Value.Trim();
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
        // Apply the measured combination to the visible controls. Every
        // choice stays individually editable and Extra still takes precedence.
        internal static Values HybridCore()
        {
            var defaults = Defaults();
            var result = new Values();
            foreach (var opt in Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Hybrid native renderer"))
                result[opt.Key] = defaults[opt.Key];
            result["NativeGather"] = "Handwritten";
            result["NativeBlur"] = "Wave rounding";
            result["NativeMeshAllocation"] = "Merged indices";
            result["NativeMarch"] = "Shared depth + slices";
            result["NativeLightRecords"] = "Grouped reads";
            foreach (var key in new[] {
                "NativePlacement", "NativeConstants", "NativeWide", "NativeTemporal", "NativeMasks",
                "NativeLuminance", "NativeTiled", "NativeRadiance", "NativeCompact",
                "NativeReconstruction", "NativeResolved", "NativeDisocclusion", "NativeSharedGeometry"
            }) result[key] = "On";
            return result;
        }

        internal static Values Defaults()
        {
            var result = new Values
            {
                ["GameDir"] = "", ["Profile"] = "Auto", ["FrameGen"] = "Off", ["FgScheduler"] = "Immediate", ["AntiLag"] = "On",
                ["V9Consolidate"] = "Off",
                ["V9Submission"] = "Off",
                ["V9Bursts"] = "Off",
                ["V9Landing"] = "Off",
                ["V9Geometry"] = "Off",
                ["V9Local"] = "Off",
                ["V9Classified"] = "Off",
                ["V9Materials"] = "Off",
                ["V9Spatial"] = "Off",
                ["V9Glass"] = "Off",
                ["V9Checker"] = "Off",
                ["V9Shadows"] = "Off",
                ["V9Barriers"] = "Off",
                ["V9Profile"] = "Off",
                ["V8Consolidate"] = "Off",
                ["V8Bursts"] = "Off",
                ["V8Detile"] = "Off",
                ["V8Submission"] = "Off",
                ["V8Cleanup"] = "Off",
                ["V8Geometry"] = "Off",
                ["V8Local"] = "Off",
                ["V8Classified"] = "Off",
                ["V8Materials"] = "Off",
                ["V8Spatial"] = "Off",
                ["V8Glass"] = "Off",
                ["V8Checker"] = "Off",
                ["V8Structures"] = "Off",
                ["V8Profile"] = "Off",
                ["V7Submission"] = "Off",
                ["V7Landing"] = "Off",
                ["V7Slots"] = "Off",
                ["V7Indexed"] = "Off",
                ["V7Predictive"] = "Off",
                ["V7Geometry"] = "Off",
                ["V7Probes"] = "Off",
                ["V7Gathers"] = "Off",
                ["V7Opaque"] = "Off",
                ["V7Glass"] = "Off",
                ["V7Resolve"] = "Off",
                ["V7Attribution"] = "Off",
                ["V6Reclaim"] = "Off",
                ["V6Publication"] = "Off",
                ["V6Indexed"] = "Off",
                ["V6Geometry"] = "Off",
                ["V6Probes"] = "Off",
                ["V6Gathers"] = "Off",
                ["V6Opaque"] = "Off",
                ["V6Glass"] = "Off",
                ["V6Resolve"] = "Off",
                ["V6Predictive"] = "Off",
                ["V6Classification"] = "Off",
                ["V6Producers"] = "Off",
                ["V5Submission"] = "Off",
                ["V5Geometry"] = "Off",
                ["V5Resources"] = "Off",
                ["V5Lighting"] = "Off",
                ["V5Structures"] = "Off",
                ["V5Diagnostics"] = "Off",
                ["V5Profile"] = "Off",
                ["V5Mode"] = "Lightweight",
                ["V4Geometry"] = "Off",
                ["V4Submission"] = "Off",
                ["V4Lighting"] = "Off",
                ["V4Textures"] = "Off",
                ["V4Streaming"] = "Off",
                ["V4Profile"] = "Off",
                ["V3Profile"] = "Off",
                ["V3Textures"] = "Off",
                ["V3Streaming"] = "Off",
                ["V3Compute"] = "Off",
                ["V3Pacing"] = "Off",
                ["V2Relay"] = "Off",
                ["V2Composition"] = "Off",
                ["V2Buffers"] = "Off",
                ["V2Streaming"] = "Off",
                ["V2Textures"] = "Off",
                ["V2Submission"] = "Off",
                ["V2Pacing"] = "Off",
                ["V2Profile"] = "Off",
                ["RuntimeV1"] = "Off", ["FgReserve"] = "Off", ["NativeBind"] = "Off", ["NativeDepthTiles"] = "Off",
                ["NativeLighting"] = "Off", ["NativeGather"] = "Off", ["NativeAudit"] = "Off",
                ["NativeWide"] = "Off", ["NativeTemporal"] = "Off", ["NativeMasks"] = "Off",
                ["NativeBlur"] = "Off", ["NativeRadiance"] = "Off",
                ["NativeLightRecords"] = "Off", ["NativeResolved"] = "Off",
                ["NativeReconstruction"] = "Off", ["NativeBentAO"] = "Off", ["NativeDisocclusion"] = "Off", ["NativeMeshRows"] = "Off", ["NativeMeshAllocation"] = "Off",
                ["NativeLuminance"] = "Off", ["NativeMarch"] = "Off", ["NativeTiled"] = "Off", ["NativeShadows"] = "Off",
                ["NativeDeferred"] = "Off", ["NativeMeshConstants"] = "Off",
                ["NativePanelSource"] = "Off", ["NativeZeroTests"] = "Off",
                ["NativePlanePair"] = "Off",
                ["NativeTileOrder"] = "Off", ["NativeRayClasses"] = "Off",
                ["NativePanelUpload"] = "Off", ["NativeRayRoutes"] = "Off",
                ["HustlerProfiles"] = "Off", ["HustlerProbe"] = "Off", ["HustlerConstants"] = "Off", ["HustlerCounters"] = "Off", ["HustlerGI"] = "Off", ["HustlerReflections"] = "Off",
                ["NativeProducts"] = "Off", ["NativeSharedGeometry"] = "Off",
                ["NativeOwner"] = "Off", ["NativeCompact"] = "Off", ["NativeConstants"] = "Off", ["NativePlacement"] = "Off",
                ["CrashFix"] = "Auto", ["Compile"] = "Smooth", ["ModMenu"] = "Off", ["Window"] = "Borderless",
                ["CrashReports"] = "Ask", ["TesterKey"] = "", ["AutoHideHelp"] = "Off",
                ["ShowUltraPill"] = "Off", ["Controls"] = "Auto", ["Overlay"] = "Off",
                ["MenuGuide"] = "On", ["OverlayOpacity"] = "80%", ["OverlayBlur"] = "Off", ["Intro"] = "Skip",
                ["Ultrawide"] = "Off", ["Prompts"] = "Auto",
                ["DsStrength"] = "Strong", ["DsHaptics"] = "Auto", ["DsTouchpad"] = "Off", ["FirstPerson"] = "Off", ["Hdr"] = "Auto",
                ["HdrMapper"] = "Game", ["HdrPeak"] = "Auto", ["HdrGame"] = "203", ["HdrUi"] = "200",
                ["FsrVersion"] = "Auto", ["CrashData"] = "Off", ["Extra"] = "", ["Shortcut"] = "",
                ["CacheDir"] = "", ["SmoothOnce"] = "6", ["Theme"] = "Purple", ["Language"] = "English",
                ["UiScale"] = "Auto", ["CrashSeen"] = "", ["StreamBudget"] = "Auto", ["Vignette"] = "Off",
                ["RayRegeneration"] = "Off", ["RayScope"] = "Auto", ["RayRaw"] = "Off",
                ["RayResolution"] = "Half", ["RayRough"] = "Off", ["FsrMasks"] = "Off",
                ["Weather"] = "Seasonal", ["WeatherVariance"] = "High", ["RainFix"] = "Off", ["CompileThreads"] = "Auto",
                ["WaveWidth"] = "Auto", ["DepthOfField"] = "On", ["Ultimate"] = "On",
                ["Mods"] = "On", ["ShaderOptSeen"] = "", ["DebugMode"] = "Off",
                ["RayTracing"] = "Profile", ["AutoUpdate"] = "On"
            };
            foreach (var opt in Option.All)
                if (!result.ContainsKey(opt.Key)) result[opt.Key] = "Profile";
            return result;
        }

        internal static string CleanExtra(string text) => string.Join(";", (text ?? "").Split(';')
            .Select(x => x.Trim()).Where(x => x.Length > 0 &&
            !Regex.IsMatch(x, @"^VINT_INPUT_SCRIPT\s*=", RegexOptions.IgnoreCase)));

        // Keep the eight-shader advanced switch preset and its legacy
        // removal rules independent of the explicit 16-shader experiment.
        internal const string LightingSelection =
            "39f0e9aeb156a61c=295698432," + LightingTail;
        const string LightingTail =
            "87df99711607dd60=67108864,5cf00dc39042edaf=101187584," +
            "915ed81ea580a276=67108864,34fb51b8a0312e82=33554432,f0c91b4d2578f5bf=33554432," +
            "5a51983c7d66607b=33554432,9938c251a313fe28=33554432";

        internal const string WideLightingSelection =
            "39f0e9aeb156a61c=2443182080,87df99711607dd60=67108864,5cf00dc39042edaf=1185415168," +
            "915ed81ea580a276=67108864,34fb51b8a0312e82=1117782016,f0c91b4d2578f5bf=1117782016," +
            "5a51983c7d66607b=33554432,9938c251a313fe28=33554432,48e74d16cbfa45e3=1084227584," +
            "21e71a8255a23fba=1084227584,e3bcc5316b65b7b0=1084227584,2dc364df5d3278b8=1084227584," +
            "8cb27ccf2d50c606=1084227584,117143a278e9a631=1084227584,940c2635dc1312f4=1084227584," +
            "0a5ecfee6b79e13b=1084227584";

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

        internal static Values Load(string text)
        {
            var source = Values.Parse(text);
            var result = Defaults();
            foreach (var entry in source)
            {
                string value = entry.Value;
                if (Option.ByKey.TryGetValue(entry.Key, out var opt))
                {
                    if (entry.Key.StartsWith("D_") && Regex.IsMatch(value, @"^\W*ultra$", RegexOptions.IgnoreCase))
                        value = "high";
                    value = opt.Read(value) ?? result[entry.Key];
                }
                result[entry.Key] = value;
            }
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
            foreach (var opt in Option.All.Where(x => x.Key != "MenuGuide" && x.Key != "CrashReports")) result[opt.Key] = source[opt.Key];
            return result;
        }

        internal static Values Import(string text)
        {
            var result = new Values();
            using var reader = new StringReader(text);
            string line;
            while ((line = reader.ReadLine()) != null)
            {
                int separator = line.IndexOf('=');
                if (separator > 0 && Option.ByKey.TryGetValue(line.Substring(0, separator).Trim(), out var opt)
                    && opt.Key != "MenuGuide" && opt.Key != "CrashReports" && opt.Read(line.Substring(separator + 1)) is string value)
                    result[opt.Key] = value;
            }
            return result;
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
        }

        internal static void Recommend(Values s, Hardware hw)
        {
            var defaults = Defaults();
            foreach (var key in new[] { "FrameGen", "FgScheduler", "AntiLag", "Compile", "CrashFix", "CrashData", "Window",
                "Console", "Resolution", "Upscaler", "UpscaleQuality", "FrameRate", "FsrVersion", "StreamBudget" })
                s[key] = defaults[key];
            s["Profile"] = hw.Series;
            if (!hw.Low && (hw.Generation == "RDNA2" || hw.Vram < 16)) s["UpscaleQuality"] = "Quality";
            if (hw.Threads < 12) s["FrameRate"] = "40";
            if (hw.Height < 1080) s["Resolution"] = "Monitor";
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
            if (changes.Count == 0) throw new InvalidDataException("This profile contains no matching VINT settings.");
            if (new[] { "Auto", "RX 9000", "RX 7000", "RX 6000", "Other" }.Contains(Profile)) changes["Profile"] = Profile;
            if (local) changes["Extra"] = Preferences.CleanExtra(Extra);
            changes.Serialize(); // validate before applying any key
            foreach (var change in changes) target[change.Key] = change.Value;
        }
    }

    internal sealed class Store
    {
        internal readonly string Root, Bin, Engine, Ini, Profiles, Data, Logs, PackageVersion;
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
            PackageVersion = ReadOptional(Path.Combine(Root, "version.txt")).Trim();
            RefreshVersion();
        }

        internal void RefreshVersion() => Version = RunnerUpdate.ReadVersion(Engine) ?? PackageVersion;

        internal static string ReadOptional(string file) => File.Exists(file) ? File.ReadAllText(file) : "";

        internal Values Load()
        {
            lock (gate)
            {
                original = ReadOptional(Ini);
                var s = Preferences.Load(original);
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
