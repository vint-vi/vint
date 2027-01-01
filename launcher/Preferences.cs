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
        internal static Values Defaults()
        {
            var result = new Values
            {
                ["GameDir"] = "", ["Profile"] = "Auto", ["FrameGen"] = "Off", ["FrameRate"] = "60", ["FgScheduler"] = "Smooth", ["AntiLag"] = "On",
                ["ModMenu"] = "Off", ["FullRendererCustomMods"] = "Off", ["DirectDataMods"] = "Off", ["Window"] = "Borderless",
                ["CrashReports"] = "Ask", ["TesterKey"] = "", ["AutoHideHelp"] = "Off",
                ["ShowUltraPill"] = "Off", ["Controls"] = "Auto", ["Overlay"] = "Off",
                ["MenuGuide"] = "On", ["OverlayOpacity"] = "80%", ["OverlayBlur"] = "Off", ["Intro"] = "Skip",
                ["Ultrawide"] = "Off", ["Prompts"] = "Auto",
                ["DsStrength"] = "Strong", ["DsHaptics"] = "Auto", ["FirstPerson"] = "Off", ["Hdr"] = "Auto",
                ["HdrMapper"] = "Game", ["HdrPeak"] = "Auto", ["HdrGame"] = "203", ["HdrUi"] = "203",
                ["Extra"] = "", ["Shortcut"] = "",
                ["FullRendererFolder"] = "", ["ConversionMode"] = "Direct", ["TextureReaders"] = "1",
                ["Theme"] = "Purple", ["Language"] = "English",
                ["UiScale"] = "Auto", ["CrashSeen"] = "", ["Vignette"] = "Off",
                ["RayRegeneration"] = "Off", ["RayScope"] = "Auto", ["RayRaw"] = "Off",
                ["RayResolution"] = "Half", ["RayRough"] = "Off", ["FsrMasks"] = "Off",
                ["TextureFilter"] = "16x", ["TextureBias"] = "Off",
                ["Weather"] = "Seasonal", ["WeatherVariance"] = "High", ["RainFix"] = "Off",
                ["DepthOfField"] = "On", ["Ultimate"] = "On", ["VintageViceCity"] = "On",
                ["ShaderOptSeen"] = "", ["RayTracing"] = "Profile", ["AutoUpdate"] = "On",
                // Always On. An earlier launcher reads it if someone goes back to one.
                ["FullRenderer"] = "On", ["Console"] = "PS5 Pro"
            };
            foreach (var opt in Option.All)
                if (!result.ContainsKey(opt.Key)) result[opt.Key] = "Profile";
            return result;
        }

        // Choices that only the removed standard renderer used. Old files,
        // presets and profile slots still name them. They are read past and
        // never written again.
        internal static bool Retired(string key) => Regex.IsMatch(key,
            "^(D_texture_detail|D_grass_lod|DsTouchpad|Mods|StreamBudget|CrashFix|Compile|CompileThreads|WaveWidth|CrashData|DebugMode|" +
            "FsrVersion|SmoothOnce|FgReserve|TreeEdges|TreeHold|Runtime[A-Z0-9]\\w*|V[2-9][A-Z]\\w*|Hustler[A-Z]\\w*)$", RegexOptions.IgnoreCase);

        internal static Values UpgradeOptions(IDictionary<string,string> source)
        {
            var saved = new Values(source);
            var result = new Values();
            // The original Ultimate switch controlled both packs. Preserve it
            // in old INIs, imported settings and profile slots until split.
            if (!saved.ContainsKey("VintageViceCity") && Option.ByKey["Ultimate"].Read(saved["Ultimate"]) is string edition)
                result["VintageViceCity"] = edition;
            return result;
        }

        internal static string CleanExtra(string text) => string.Join(";", (text ?? "").Split(';')
            .Select(x => x.Trim()).Where(x => x.Length > 0 &&
            !Regex.IsMatch(x, @"^VINT_(INPUT_SCRIPT|NATIVE_(?!(MOUSE|OUTPUT|SIZE)\s*=)\w+|PIECES_SHARED_GRAPHICS)\s*=", RegexOptions.IgnoreCase)));

        // Drop switches that only the standard renderer read.
        internal static string SupportedExtra(string text) => string.Join(";", CleanExtra(text).Split(';')
            .Where(x => x.IndexOf('=') > 0 && LaunchPlan.Allowed(x.Substring(0, x.IndexOf('=')).Trim())));

        // Shown once, when a file last used the standard renderer.
        internal static string MigrationNotice(string text)
        {
            var source = Values.Parse(text);
            if (source.Count == 0 || source["FullRenderer"].Equals("On", StringComparison.OrdinalIgnoreCase)) return null;
            string notice = "The standard renderer has been removed. VINT now plays through the Direct renderer, which reads the installed game files. " +
                "Your saves stay where they are and are backed up before you play.\n\n" +
                "Setup needs 6 GiB of free space and starts only when you choose Prepare.";
            if (Regex.IsMatch(source["FrameGen"], @"^\s*XeSS\b", RegexOptions.IgnoreCase))
                notice += "\n\nXeSS frame generation is not available, so frame generation is now off. You can choose FSR 2× in Display.";
            return notice;
        }

        internal static Values Load(string text)
        {
            var source = Values.Parse(text);
            var result = Defaults();
            foreach (var entry in source)
            {
                if (entry.Key.StartsWith("Native", StringComparison.OrdinalIgnoreCase) || Retired(entry.Key)) continue;
                string value = entry.Value;
                if (Option.ByKey.TryGetValue(entry.Key, out var opt))
                {
                    if (entry.Key.StartsWith("D_") && Regex.IsMatch(value, @"^\W*ultra$", RegexOptions.IgnoreCase))
                        value = "high";
                    value = opt.Read(value) ?? result[entry.Key];
                }
                result[entry.Key] = value;
            }
            // An early Full install had no mode key. Read its renderer choice
            // from the file, before the choice itself is retired.
            bool early = source["FullRenderer"].Equals("On", StringComparison.OrdinalIgnoreCase);
            result["ConversionMode"] = source["ConversionMode"].ToLowerInvariant() switch {
                "full" => "Full",
                "selective" => "Selective",
                "" when early => "Full",
                _ => "Direct"
            };
            result["FullRenderer"] = "On";
            if (result["TextureReaders"] is not ("2" or "4" or "8")) result["TextureReaders"] = "1";
            foreach (var entry in UpgradeOptions(source)) result[entry.Key] = entry.Value;
            result["Extra"] = SupportedExtra(result["Extra"]);
            if (result["Profile"] == "Ultra") result["Profile"] = "Auto";
            result["ShowUltraPill"] = "Off";
            return result;
        }

        internal static Values Export(Values source) => FullRenderer.SetupChoices(source, false);

        internal static void ApplySetup(Values target, Values changes, Values native = null) =>
            FullRenderer.ApplySetup(target, changes, native);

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
                    && opt.Exportable && opt.Read(line.Substring(separator + 1)) is string value)
                    result[opt.Key] = value;
            }
            foreach (var entry in UpgradeOptions(source)) result[entry.Key] = entry.Value;
            FullRenderer.ReadSetupRows(source, result, false);
            return result;
        }

        // A preset can explicitly restore a value that F10 changed while
        // the saved launcher value stayed the same. Only touch its own keys.
        internal static void RecordPreset(Values target, IEnumerable<string> keys)
        {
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
            s["UpscaleQuality"] = "Quality";
            s["FrameRate"] = "60";
            s["FrameGen"] = s["RayRegeneration"] = s["Ultrawide"] = s["Vignette"] = "Off";
            s["D_motion_blur"] = "off";
            s["D_upscaler_sharpening"] = "0.2";
            RecordPreset(s, new[] { "Resolution", "Upscaler", "UpscaleQuality", "FrameRate", "FrameGen",
                "RayRegeneration", "Vignette", "D_motion_blur", "D_upscaler_sharpening" });
        }

        internal static void Recommend(Values s, Hardware hw)
        {
            var defaults = Defaults();
            var keys = new[] { "FrameGen", "FgScheduler", "AntiLag", "Window",
                "Console", "Resolution", "Upscaler", "UpscaleQuality", "FrameRate" };
            foreach (var key in keys) s[key] = defaults[key];
            // Series X uses lighter graphics than PS5 Pro on smaller cards.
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
            Settings = FullRenderer.SetupChoices(s, true)
        };

        internal void Apply(Values target, bool local, Values native = null)
        {
            if (Settings == null) throw new InvalidDataException("No launcher settings were found in this profile.");
            var changes = new Values();
            foreach (var entry in Settings)
            {
                if (Option.ByKey.TryGetValue(entry.Key, out var opt) && opt.Portable && opt.Read(entry.Value) is string value)
                    changes[opt.Key] = value;
            }
            foreach (var entry in Preferences.UpgradeOptions(Settings)) changes[entry.Key] = entry.Value;
            FullRenderer.ReadSetupRows(new Values(Settings), changes, true);
            if (changes.Count == 0) throw new InvalidDataException("This profile contains no matching VINT settings.");
            if (new[] { "Auto", "RX 9000", "RX 7000", "RX 6000", "Other" }.Contains(Profile)) changes["Profile"] = Profile;
            if (local) changes["Extra"] = Preferences.SupportedExtra(Extra);
            changes.Serialize(); // validate before applying any key
            Preferences.ApplySetup(target, changes, native);
        }
    }

    internal sealed class Store
    {
        internal readonly string Root, Bin, Engine, Ini, Profiles, Data, Logs;
        internal string PackageVersion { get; private set; }
        internal string Version { get; private set; }
        internal string Migration { get; private set; }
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
                Migration = Preferences.MigrationNotice(original);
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
    }
}
