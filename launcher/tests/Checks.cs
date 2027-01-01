using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Reflection;
using System.Threading.Tasks;
using System.Xml;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static void Fails<T>(Action action, string label) where T : Exception
        {
            try { action(); } catch (T) { checks++; return; }
            throw new InvalidOperationException("Expected failure: " + label);
        }

        static async Task VerifyCore()
        {
            string root = Path.Combine(scratch, "test package");
            Directory.CreateDirectory(root);
            File.WriteAllText(Path.Combine(root, "version.txt"), "test-1");
            var store = new Store(root);
            var defaults = store.Load();
            Assert(!File.Exists(store.Ini) && store.Migration == null, "Read-only startup without a notice.");
            Assert(defaults["ModMenu"] == "Off" && defaults["FrameGen"] == "Off" && defaults["RayRegeneration"] == "Off",
                "No fresh add-on downloads, frame generation or ray regeneration.");
            Assert(defaults["DepthOfField"] == "On", "Original DOF is retained.");
            foreach (var opt in Option.All)
            {
                Assert(defaults.ContainsKey(opt.Key) && opt.Values.Contains(defaults[opt.Key]), "Invalid default: " + opt.Key);
                foreach (var choice in opt.Values)
                {
                    Assert(opt.Read(choice) == choice, "Invalid wire value: " + choice);
                    Assert(opt.Caption(choice).Length > 0, "Missing display text: " + choice);
                }
            }

            var old = new Store(Path.Combine(scratch, "legacy"));
            Directory.CreateDirectory(old.Root);
            var oldName = Path.Combine(old.Root, "vint.ini");
            File.WriteAllText(oldName, "Language=Deutsch (German)\nUnknown=survives\nD_particle_quality=ultra\n" +
                "SmoothOnce=6\nUpscaleQuality=Native\nResolution=1440p\nModMenu=On\nExtra=VINT_INPUT_SCRIPT=unsafe;VINT_LOG=a,b=c;VINT_EXPOSURE=0.5\n");
            old = new Store(old.Root);
            Assert(old.Ini == oldName, "Read the VINT settings file.");
            var read = old.Load();
            Assert(read["Language"] == "Deutsch" && read["D_particle_quality"] == "high", "Legacy migration.");
            Assert(read["Extra"] == "VINT_EXPOSURE=0.5" && read["ModMenu"] == "On", "Preserve existing choices and only the switches that still work.");
            old.Save(read);
            Assert(old.Load()["Resolution"] == "1440p" && old.Load()["UpscaleQuality"] == "Native", "No recurring migration.");
            Assert(old.Load()["Unknown"] == "survives", "Unknown INI fields survive.");
            File.AppendAllText(oldName,"OtherWindow=changed\n");
            Fails<IOException>(() => old.Save(read), "concurrent write");
            read["Extra"] = "x\r\nPath=evil";
            Fails<InvalidDataException>(() => read.Serialize(), "multiline values");

            var policy = Path.Combine(scratch, "mock-source");
            Directory.CreateDirectory(policy);
            File.WriteAllText(Path.Combine(policy, ".vint-root"), "");
            Fails<IOException>(() => Paths.CheckOutput(Path.Combine(policy, "new", "sub", "file.txt")), "source marker");
            Fails<IOException>(() => Store.Write(Path.Combine(policy, "new", "output.ini"), "test"), "source write refused");

            string deep = Path.Combine(scratch, new string('a', 130), new string('b', 130));
            string extended = Paths.Extended(deep);
            Directory.CreateDirectory(extended);
            Paths.CheckOutput(deep);
            File.WriteAllText(Path.Combine(extended, ".vint-root"), "");
            Fails<IOException>(() => Paths.CheckOutput(deep), "source marker beyond MAX_PATH");

            string folder = Path.Combine(scratch, "Sample & Example");
            Directory.CreateDirectory(folder);
            var cfg = Path.Combine(folder, "MicrosoftGame.Config");
            File.WriteAllText(cfg, "<Game><Executable Name='../elsewhere.exe'/><TitleId>ABC01234</TitleId></Game>");
            File.WriteAllText(Path.Combine(scratch,"elsewhere.exe"),"inert placeholder");
            Fails<InvalidDataException>(() => Title.Read(folder), "title path traversal");
            File.WriteAllText(cfg, "<!DOCTYPE cfg [<!ENTITY x 'text'>]><Game><Executable Name='bad.exe'/></Game>");
            Fails<XmlException>(() => Title.Read(folder), "DTD rejected");
            File.WriteAllText(cfg, "<Game><Executable Name='Demo.exe'/><TitleId>..</TitleId></Game>");
            Fails<InvalidDataException>(() => Title.Read(folder), "title ID traversal");
            File.WriteAllText(cfg, "<Game xmlns='urn:synthetic'><Executable Type='Demo' Name='Demo.exe'/><TitleId>ab12ef34</TitleId>" +
                "<ShellVisuals DefaultDisplayName='Coastal Drive'/></Game>");
            Fails<InvalidDataException>(() => Title.Read(folder), "missing binary");
            File.WriteAllText(Path.Combine(folder,"Demo.exe"),"inert text file");
            var title = Title.Read(folder);
            Assert(title.Id == "AB12EF34" && title.Name == "Coastal Drive", "Read namespaced synthetic title.");
            var s = Preferences.Defaults();
            s["Console"] = "Series X";
            s["GameDir"] = folder;
            s["TesterKey"] = "Private";
            s["Resolution"] = "1440p";
            s["Upscaler"] = "FSR";
            s["UpscaleQuality"] = "Native";
            s["RayRegeneration"] = "On";
            s["RayScope"] = "Water";
            s["Extra"] = "VINT_EXPOSURE=0.5;PATH=evil;VINT_INPUT_SCRIPT=unsafe";
            foreach (string name in new[] { "VINT_COOP", "VINT_PGO_CAPTURE", "VINT_DLSS_PATH", "VINT_REFLEX", "VINT_INPUT_SCRIPT", "VINT_CACHE_DIR", "PATH" })
                Assert(!LaunchPlan.Allowed(name), "Unavailable variable " + name);
            var dir = Path.Combine(store.Data, title.Id);
            var saves = Path.Combine(dir, "saves");
            Directory.CreateDirectory(Path.Combine(saves,"nested"));
            var original = Path.Combine(saves,"nested","test.dat");
            File.WriteAllText(original,"synthetic");
            Runtime.Backup(dir);
            var archive = Directory.GetFiles(Path.Combine(dir,"auto-backups"),"*.zip").Single();
            using (var zip = ZipFile.OpenRead(archive))
                Assert(zip.Entries.Single().FullName == "nested/test.dat" && File.ReadAllText(original) == "synthetic", "Separate intact save backup.");

            Assert(store.ReadSlots().Count == 0, "Empty slots.");
            for (int i = 1; i <= 5; i++) store.SaveSlot(i,s);
            var slots = store.ReadSlots();
            Assert(slots.Count == 5 && slots["Slot1"].Settings["RayScope"] == "Water", "Five-slot JSON compatibility.");
            var restored = Preferences.Defaults();
            slots["Slot5"].Apply(restored,true);
            Assert(restored["UpscaleQuality"] == "Native" && restored["RayRegeneration"] == "On" && restored["RayScope"] == "Water", "Profile reload.");
            Assert(restored["GameDir"] == "" && !restored["Extra"].Contains("INPUT_SCRIPT"), "Profile excludes paths and automation.");
            File.AppendAllText(store.Profiles,"\n");
            Fails<IOException>(() => store.SaveSlot(1,s), "stale profile overwrite blocked");
            var portable = Preferences.Export(s);
            Assert(!portable.ContainsKey("GameDir") && !portable.ContainsKey("CacheDir") && !portable.ContainsKey("Extra")
                && !portable.ContainsKey("TesterKey") && !portable.ContainsKey("CrashReports"), "No paths, keys or telemetry in portable exports.");
            var importedIni = Preferences.Import(portable.Serialize() + "GameDir=unsafe\nExtra=unsafe\nCrashReports=Always\nResolution=invalid\n");
            Assert(!importedIni.ContainsKey("Extra") && !importedIni.ContainsKey("CrashReports") && importedIni["Resolution"] == "1440p", "Portable settings import.");

            VerifyMigration();
            VerifyOldCache();
            VerifyPadPipe();
            var timer = Stopwatch.StartNew();
            var local = await Task.Run(Hardware.Detect);
            Assert(!string.IsNullOrEmpty(local.Cpu) && local.Width > 0 && local.Height > 0, "Hardware probe.");
            Console.WriteLine("Hardware detection " + timer.ElapsedMilliseconds + " ms, VRAM returned: " + (local.Vram > 0) +
                ", memory returned: " + (local.Ram > 0) + ", screen dimensions returned: " + (local.Height > 1));
        }

        // Everything a file, preset or slot from the standard renderer can hold.
        static void VerifyMigration()
        {
            Assert(Preferences.Defaults()["FullRenderer"] == "On" && Preferences.Defaults()["ConversionMode"] == "Direct"
                && Preferences.MigrationNotice("") == null && Preferences.MigrationNotice("FullRenderer=On\nFrameGen=Off") == null,
                "New installs and existing Direct players see no notice.");
            foreach (string renderer in new[] { "", "FullRenderer=Off\n" })
            {
                string text = renderer + "FrameGen=XeSS 3x (OptiScaler)\nUpscaleQuality=Ultra Performance\nFsrVersion=3.1 (FSR 3)\n" +
                    "Window=Borderless (No Signal fix)\nResolution=720p\nGameDir=D:\\Games\\Sample\nRuntimeGlass=Off\nV8Structures=On\nHustlerGI=On\n" +
                    "Compile=Complete\nStreamBudget=2740 MB\nDsTouchpad=Split\nD_texture_detail=full\nMods=On\n" +
                    "Extra=VINT_ALIAS_SHARE=0;VINT_DATA_DIR=elsewhere;VINT_DS_TRIGGER_STRENGTH=45\n";
                string notice = Preferences.MigrationNotice(text);
                Assert(notice != null && notice.Contains("6 GiB") && notice.Contains("XeSS"), "Explain the change, its space and frame generation once.");
                var moved = Preferences.Load(text);
                Assert(moved["FullRenderer"] == "On" && moved["ConversionMode"] == "Direct" && moved["GameDir"] == @"D:\Games\Sample", "Standard players move to Direct.");
                Assert(moved["FrameGen"] == "Off" && moved["UpscaleQuality"] == "Performance" && moved["Window"] == "Borderless" && moved["Resolution"] == "1080p",
                    "Removed choices move to the nearest one, and frame generation is never swapped.");
                Assert(moved["Extra"] == "VINT_DATA_DIR=elsewhere;VINT_DS_TRIGGER_STRENGTH=45", "Keep the save folder and supported switches.");
                string saved = moved.Serialize();
                foreach (string name in new[] { "FsrVersion", "RuntimeGlass", "V8Structures", "HustlerGI", "Compile", "StreamBudget", "DsTouchpad", "D_texture_detail", "Mods" })
                    Assert(Preferences.Retired(name) && !moved.ContainsKey(name), name + " is not written again.");
                Assert(Preferences.MigrationNotice(saved) == null && Preferences.Load(saved).Serialize() == saved, "The notice and the move happen once.");
            }
            Assert(!Preferences.MigrationNotice("Resolution=4K").Contains("XeSS"), "Only mention XeSS when it was in use.");
            foreach (string name in Option.ByKey.Keys.Concat(new[] { "FullRendererFolder", "ConversionMode", "TextureReaders", "CacheDir", "Extra", "CrashReports" }))
                Assert(!Preferences.Retired(name), name + " is still in use.");
            Assert(Preferences.Load("FullRenderer=On")["ConversionMode"] == "Full" && Preferences.Load("FullRenderer=Off")["ConversionMode"] == "Direct"
                && Preferences.Load("FullRenderer=On\nConversionMode=Selective")["ConversionMode"] == "Selective"
                && Preferences.Load("FullRenderer=On\nConversionMode=Direct")["ConversionMode"] == "Direct", "Converted files keep their mode.");
            string preset = "Resolution=936p\nFrameGen=XeSS 4x\nUpscaleQuality=Ultra Performance\nRuntimeShadows=On\nV9Consolidate=On\nFsrVersion=4.1 (FSR 4)\n";
            var imported = Preferences.Import(preset);
            Assert(imported["Resolution"] == "1080p" && imported["FrameGen"] == "Off" && imported["UpscaleQuality"] == "Performance"
                && !imported.ContainsKey("RuntimeShadows") && !imported.ContainsKey("FsrVersion"), "Old presets still import.");
            var target = Preferences.Defaults();
            new Slot { Profile = "Auto", Settings = new Dictionary<string,string>(Values.Parse(preset)) }.Apply(target, true);
            Assert(target["Resolution"] == "1080p" && target["FrameGen"] == "Off" && target["FullRenderer"] == "On" && !target.ContainsKey("RuntimeShadows"),
                "Old profile slots still load.");
            foreach (var mode in new[] { "ANR 2x (OptiScaler)", "FSR 3.1 2x", "FSR 4 2x" })
                foreach (var s in new[] { Preferences.Load("Upscaler=XeSS\nFrameGen=" + mode), Preferences.Import("Upscaler=XeSS\nFrameGen=" + mode) })
                    Assert(s["Upscaler"] == "FSR" && s["FrameGen"] == "FSR 2x", "Migrate " + mode + " from every source.");
            var removed = new[] { "ANR", "DLSS", "NVIDIA", "Reflex", "XeSS", "OptiScaler", "FSR 3" };
            Assert(!Option.All.Any(o => o.Values.Any(v => removed.Any(n => v.IndexOf(n, StringComparison.OrdinalIgnoreCase) >= 0))), "Only supported choices are offered.");
            var damaged = Preferences.Load("Resolution=1440p\nWindow=Full\0\0\0\nOther=\0\n");
            Assert(damaged["Resolution"] == "1440p" && damaged["Window"] == "Borderless" && damaged.Serialize().Length > 0,
                "A damaged line cannot block saving.");
            Assert(Preferences.Load("Console=Profile")["Console"] == "Series X" && Preferences.Load("Console=Series S")["Console"] == "Series S"
                && Preferences.Load("")["Console"] == "PS5 Pro", "New installs start on PS5 Pro and existing pictures do not change.");
            Assert(Preferences.Load("")["FrameRate"] == "60" && Preferences.Load("FrameRate=Profile")["FrameRate"] == "Profile"
                && Preferences.Load("FrameRate=80")["FrameRate"] == "80" && Preferences.Load("FrameRate=30 game, 60 shown")["FrameRate"] == "60",
                "New installs start at 60. Saved caps stay.");
            var quality = Preferences.Defaults();
            quality["GameDir"] = @"D:\Games\Sample";
            quality["ModMenu"] = "On";
            Preferences.IndoorQuality(quality);
            Assert(quality["Resolution"] == "1440p" && quality["UpscaleQuality"] == "Quality" && quality["FrameGen"] == "Off"
                && quality["GameDir"] == @"D:\Games\Sample" && quality["ModMenu"] == "On", "The quality preset leaves folders and mods alone.");
        }

        static void VerifyOldCache()
        {
            var store = new Store(Path.Combine(scratch, "old cache"));
            string shared = Path.Combine(store.Root, "shared"), chosen = Path.Combine(store.Root, "chosen");
            foreach (string cache in new[] { shared, chosen })
                foreach (string part in new[] { "shaders", "images", "dstorage", @"pipelines\blobs\00" })
                {
                    Directory.CreateDirectory(Path.Combine(cache, part));
                    File.WriteAllText(Path.Combine(cache, part, "one"), "1234");
                }
            File.WriteAllText(Path.Combine(shared, "keep.txt"), "player file");
            var s = new Values { ["CacheDir"] = "chosen" };
            Assert(OldCache.Find(store, s, shared).Length == 0, "A folder without the pipeline list is not touched.");
            foreach (string cache in new[] { shared, chosen }) File.WriteAllText(Path.Combine(cache, @"pipelines\created-pipelines.bin"), "list");
            var found = OldCache.Find(store, s, shared);
            Assert(found.Length == 8 && OldCache.Size(found) == 40 && OldCache.Find(store, new Values(), shared).Length == 4,
                "List the shared and the chosen folder with their size.");
            Assert(Path.GetFileName(found[3]) == "pipelines" && Path.GetFileName(found[7]) == "pipelines", "The marked folder is removed last.");
            string marker = Path.Combine(chosen, @"pipelines\created-pipelines.bin");
            File.Move(marker, marker + ".old");
            Fails<IOException>(() => OldCache.Remove(found, 40), "a missing marker in the second cache protects both");
            File.Move(marker + ".old", marker);
            string extra = Path.Combine(chosen, "images", "new");
            File.WriteAllText(extra, "new");
            Fails<IOException>(() => OldCache.Remove(found, 40), "a changed cache size needs fresh confirmation");
            File.Delete(extra);
            string policy = Path.Combine(chosen, ".vint-root");
            File.WriteAllText(policy, "");
            Fails<IOException>(() => OldCache.Remove(found, 40), "preserve a source tree");
            File.Delete(policy);
            Assert(OldCache.Size(found) == 40, "The first cache stays intact on any preflight error.");
            OldCache.Remove(found, 40);
            Assert(File.ReadAllText(Path.Combine(shared, "keep.txt")) == "player file" && !Directory.Exists(Path.Combine(shared, "images"))
                && Directory.Exists(chosen) && OldCache.Find(store, s, shared).Length == 0, "Remove only the old renderer's folders.");
        }

        // .NET can put a byte order mark on the pipe when the console uses UTF-8.
        static void VerifyPadPipe()
        {
            var info = new ProcessStartInfo(Assembly.GetExecutingAssembly().Location, "--launcher-pad-xinput")
            { UseShellExecute = false, CreateNoWindow = true, RedirectStandardInput = true, RedirectStandardOutput = true };
            using var child = Process.Start(info);
            child.StandardInput.BaseStream.Write(new byte[] { 0xEF, 0xBB, 0xBF }, 0, 3);
            child.StandardInput.BaseStream.Flush();
            bool alive = !child.WaitForExit(1000);
            child.StandardInput.Close();
            bool ended = child.WaitForExit(5000);
            if (!ended) child.Kill();
            Assert(alive && ended, "The pad reader stays until its pipe closes.");
        }
    }
}
