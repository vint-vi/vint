using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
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
            Assert(!File.Exists(store.Ini), "Read-only startup.");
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

            var old = new Store(Path.Combine(scratch, "classic"));
            Directory.CreateDirectory(old.Root);
            var oldName = Path.Combine(old.Root, "vint.ini");
            File.WriteAllText(oldName, "Language=Deutsch (German)\nUnknown=survives\nD_texture_detail=★ full\nD_particle_quality=ultra\n" +
                "SmoothOnce=6\nUpscaleQuality=Native\nResolution=1440p\nModMenu=On\nExtra=VINT_INPUT_SCRIPT=unsafe;VINT_LOG=a,b=c\n");
            old = new Store(old.Root);
            Assert(old.Ini == oldName, "Read the VINT settings file.");
            var read = old.Load();
            Assert(read["Language"] == "Deutsch" && read["D_texture_detail"] == "full" && read["D_particle_quality"] == "high", "Legacy migration.");
            Assert(read["Extra"] == "VINT_LOG=a,b=c" && read["ModMenu"] == "On", "Preserve existing choices and filter input automation.");
            old.Save(read);
            Assert(old.Load()["Resolution"] == "1440p" && old.Load()["UpscaleQuality"] == "Native", "No recurring migration.");
            Assert(old.Load()["Unknown"] == "survives", "Unknown INI fields survive.");
            File.AppendAllText(oldName,"OtherWindow=changed\n");
            Fails<IOException>(() => old.Save(read), "concurrent write");
            read["Extra"] = "x\r\nPath=evil";
            Fails<InvalidDataException>(() => read.Serialize(), "multiline values");
            File.WriteAllText(Path.Combine(old.Root, "vint.ini"), "GameDir=independent");
            Assert(new Store(old.Root).Ini.EndsWith("vint.ini"), "Prefer the VINT path.");

            var policy = Path.Combine(scratch, "mock-source");
            Directory.CreateDirectory(policy);
            File.WriteAllText(Path.Combine(policy, ".vint-root"), "");
            Fails<IOException>(() => Paths.CheckOutput(Path.Combine(policy, "new", "sub", "file.txt")), "source marker");
            Fails<IOException>(() => Store.Write(Path.Combine(policy, "new", "output.ini"), "test"), "source write refused");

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
            s["GameDir"] = folder;
            s["CacheDir"] = Path.Combine(scratch,"custom cache");
            s["TesterKey"] = "Private";
            s["Resolution"] = "1440p";
            s["Upscaler"] = "FSR";
            s["UpscaleQuality"] = "Native";
            s["RayRegeneration"] = "On";
            s["RayScope"] = "Water";
            s["Extra"] = "VINT_LOG=vint=debug;VINT_GRAPHICS_UPLOAD_KIB=16384;PATH=evil;VINT_HOUSE_WALK=1;VINT_COOP=1;VINT_INPUT_SCRIPT=unsafe;VINT_CARD_BUDGET_MB=2048";
            var hw = Radeon();
            Assert(!defaults.ContainsKey("Multiplayer") && !Option.ByKey.ContainsKey("Multiplayer")
                && !LaunchPlan.Allowed("VINT_COOP") && !LaunchPlan.Allowed("VINT_COOP_DLL")
                && !LaunchPlan.Allowed("VINT_COOP_PORT"), "Removed multiplayer options remain unavailable.");
            Assert(defaults["RayScope"] == "Auto" && !new LaunchPlan(store, defaults, hw).Env.ContainsKey("VINT_RAY_SCOPE"),
                "Automatic scope leaves the runtime's opaque-and-glass policy intact.");
            Assert(new LaunchPlan(store, new Values(defaults) { ["RayScope"] = "All" }, hw).Env["VINT_RAY_SCOPE"] == "all",
                "Only explicit All includes experimental water with other surfaces.");
            var runtime = new Runtime(store, new Values(s), hw, true);
            var env = runtime.EnvironmentForRun(false);
            var tuned = new LaunchPlan(store, defaults, hw).Env;
            Assert(tuned["VINT_GRAPHICS_UPLOAD_KIB"] == "16384" && tuned["VINT_LOCAL_UPLOAD_MIB"] == "128"
                && tuned["VINT_SPLIT_RECORDERS"] == "1" && tuned["VINT_PRIMARY_RECORDERS"] == "1"
                && tuned["VINT_COPY_ON_GRAPHICS"] == "0", "Use all four promoted indoor policies by default.");
            Assert(tuned["VINT_DESCRIPTOR_FAST"] == "1" && tuned["VINT_KEPT_MIPS_ADAPTIVE"] == "1",
                "Include the warm-walk texture and descriptor settings.");
            var revert = new Values(defaults) { ["Extra"] = "VINT_SPLIT_RECORDERS=0;VINT_PRIMARY_RECORDERS=0;VINT_GRAPHICS_UPLOAD_KIB=0;VINT_LOCAL_UPLOAD_MIB=0" };
            var untuned = new LaunchPlan(store, revert, hw).Env;
            Assert(new[] { "VINT_GRAPHICS_UPLOAD_KIB", "VINT_LOCAL_UPLOAD_MIB", "VINT_SPLIT_RECORDERS", "VINT_PRIMARY_RECORDERS" }
                .All(key => untuned[key] == "0"), "Explicit performance overrides win.");
            Assert(env["VINT_THEME_ACCENT"] == "#CBA6F7" && env["VINT_THEME_BG"] == "#151515", "Mocha accents over the VINT overlay background.");
            var red = new LaunchPlan(store, new Values(s) { ["Theme"] = "Red" }, hw);
            Assert(red.Env["VINT_THEME_ACCENT"] == "#ED1C24" && red.Env["VINT_THEME_BG"] == "#161619", "Respect an explicit overlay palette.");
            Assert(env["VINT_RAY_REGENERATION"] == "1" && env["VINT_RAY_SCOPE"] == "water", "Ray scope and switch.");
            Assert(LaunchPlan.Allowed("VINT_HEAT_HAZE") && LaunchPlan.Allowed("VINT_TEMPORAL_AA")
                && !LaunchPlan.Allowed("VINT_HEAT_HAZE_OTHER"), "F10 startup variables are allowlisted precisely.");
            Assert(!env.ContainsKey("VINT_SHADER_REPLACE") && Path.GetDirectoryName(store.Engine) == store.Bin,
                "Runtime resolves stock variants beside bin/vint.exe.");
            Assert(!env.ContainsKey("PATH") && !env.ContainsKey("VINT_COOP") && !env.ContainsKey("VINT_HOUSE_WALK") && !env.ContainsKey("VINT_INPUT_SCRIPT"), "Disallowed flags.");
            Assert(env["VINT_LOG"] == "vint=debug" && env["VINT_GRAPHICS_UPLOAD_KIB"] == "16384", "Allowed overrides.");
            Assert(env["VINT_DATA_DIR"] == store.Data && env["VINT_CACHE_DIR"] == s["CacheDir"] && env["VINT_FSR_PATH"] == Path.Combine(store.Bin,"fsr"), "Runtime roots.");
            Assert(!env.ContainsKey("VINT_FRAME_GENERATION") && env["VINT_UPSCALER"] == "fsr", "Independent upscaling and frame generation.");
            Assert(runtime.EnvironmentForRun(true)["VINT_SDL_PATH"] == Path.Combine(store.Bin,"no-sdl"), "DualSense HID routing.");
            Assert(runtime.Command(false) == "run \"" + title.Executable + "\" --execute --console series-x --card-budget 2048 -- -skipToIIS", "Play command.");
            Assert(runtime.Command(true) == "precompile", "Shader command.");
            Assert(runtime.NeedsClassic() != null, "Missing D3D12 offers explicit Classic fallback.");
            Directory.CreateDirectory(Path.Combine(store.Bin,"D3D12"));
            File.WriteAllText(Path.Combine(store.Bin,@"D3D12\D3D12Core.dll"),"inert placeholder");
            Assert(runtime.NeedsClassic() == null, "Native play without fallback.");
            var failover = new Values(s) { ["ModMenu"]="On" };
            Assert(new Runtime(store, failover, hw, false).NeedsClassic().Contains("VISE"), "Existing menu setting preserved.");
            Directory.CreateDirectory(Path.Combine(store.Root, "addons"));
            var bundle = Path.Combine(store.Root, @"addons\VISE-0.5.0.zip");
            File.WriteAllText(bundle, "bad zip");
            Assert(new Runtime(store, failover, hw, false).NeedsClassic() == null, "Bundled VISE uses desktop setup.");
            Fails<InvalidDataException>(() => Vise.Configure(store.Root, true), "invalid VISE digest");
            Assert(!File.Exists(Path.Combine(store.Bin, "xinput1_4.dll")), "No activation on verification failure.");
            File.Delete(bundle);
            var quality = new Values(defaults) { ["GameDir"] = folder, ["ModMenu"] = "On", ["Extra"] = "VINT_LOCAL_UPLOAD_MIB=0" };
            Preferences.IndoorQuality(quality);
            var indoor = new LaunchPlan(store, quality, hw);
            Assert(indoor.Resolution == "1440p" && indoor.Generation == "Off" && indoor.Preset == "Quality"
                && indoor.Game["motion_blur"] == "off" && indoor.Game["upscaler_sharpening"] == "0.2"
                && indoor.Env["VINT_LOCAL_UPLOAD_MIB"] == "0" && quality["ModMenu"] == "On", "Quality preset preserves add-ons and overrides.");
            var preset = Option.ByKey["UpscaleQuality"];
            var smooth = new LaunchPlan(store, defaults, hw);
            Assert(defaults["Compile"] == "Smooth" && smooth.Env["VINT_PIPELINE_SMOOTH"] == "1"
                && smooth.Env["VINT_PREWARM_SEEN_QUADS"] == "" && smooth.Env["VINT_COMPUTE_ALL"] == "",
                "Smooth uses the runner's learning policy without speculative compilation.");
            var compileSettings = Preferences.Load("Compile=Complete\n");
            var complete = new LaunchPlan(store, compileSettings, hw);
            Assert(complete.Env["VINT_PIPELINE_SMOOTH"] == "" && complete.Env["VINT_PREWARM_SEEN_QUADS"] == "",
                "An explicit Complete choice survives migration, with the same learned startup policy.");
            Preferences.Recommend(compileSettings, hw);
            Assert(compileSettings["Compile"] == "Smooth", "Hardware recommendations use Smooth.");
            compileSettings["Extra"] = "VINT_PREWARM_SEEN_QUADS=0";
            Assert(new LaunchPlan(store, compileSettings, hw).Env["VINT_PREWARM_SEEN_QUADS"] == "0",
                "Recorded-variant prewarming respects an explicit override.");
            Assert(preset.Label == "FSR preset" && preset.Values.Select(preset.Caption).SequenceEqual(
                new[] { "Auto", "Native AA", "Quality", "Balanced", "Performance", "Ultra Performance" }),
                "Only the named FSR presets and Auto are offered.");
            Assert(preset.Read("Ultra Quality") == "Native", "Retired custom ratio upgrades to Native AA.");
            foreach (var choice in preset.Values)
            {
                var settings = new Values(defaults) { ["UpscaleQuality"] = choice, ["Upscaler"] = "FSR",
                    ["Extra"] = "VINT_UPSCALER_SCALE=0.5;VINT_MATCH_MONITOR=1" };
                var planned = new LaunchPlan(store, settings, hw);
                Assert(planned.Game["upscaler_mode"] == (choice == "Profile" ? "default" : choice.ToLowerInvariant())
                    && planned.Game["scaling_mode"] == "default" && !planned.Env.ContainsKey("VINT_UPSCALER_SCALE")
                    && !planned.Env.ContainsKey("VINT_MATCH_MONITOR"), "One render preset per launch " + choice);
            }
            var planOff = new LaunchPlan(store, new Values(s) { ["RayRegeneration"]="Off", ["Upscaler"]="Off", ["DepthOfField"]="Off" }, hw);
            Assert(!planOff.Env.ContainsKey("VINT_RAY_REGENERATION") && planOff.Env["VINT_RAY_SCOPE"] == "water" && planOff.Env["VINT_DOF"] == "off", "Live F10 scope and DOF.");
            Assert(planOff.Env["VINT_UPSCALER"] == "off" && planOff.Game["fsr_version"] == "off", "No forced FSR.");
            foreach (string superResolution in new[] { "Auto", "3.1 (FSR 3)", "4.1 (FSR 4)" })
            foreach (string generation in new[] { "FSR 2x", "FSR 4 2x", "FSR 3.1 2x" })
            {
                var selected = new Values(defaults) { ["FsrVersion"] = superResolution, ["FrameGen"] = generation };
                var plan = new LaunchPlan(store, selected, Radeon());
                Assert(plan.Game["frame_gen"] == generation.ToLowerInvariant() && plan.Env["VINT_FSR_FG_VERSION"] == "" &&
                    plan.Env["VINT_FRAME_GENERATOR"] == "fsr" && plan.Env["VINT_FRAME_GENERATION"] == "2x" &&
                    plan.Game["fsr_version"] == (superResolution.StartsWith("3.") ? "3.1" : "4.1") &&
                    plan.Env["VINT_ANTILAG2"] == "1" && plan.Env["VINT_EVEN_PACING"] == "1",
                    "Independent generation and upscaling choices " + generation + " " + superResolution);
            }
            var auto = new Values(defaults) { ["FrameGen"] = "FSR 2x", ["FsrVersion"] = "4.1 (FSR 4)" };
            Assert(new LaunchPlan(store, auto, new Hardware { Gpu = "AMD Radeon RX 7900 XTX" }).Env["VINT_FSR_FG_VERSION"] == "3.1",
                "FSR Auto retains the compatibility provider on older cards.");
            var pinned = new LaunchPlan(store, new Values(auto) { ["FrameGen"] = "FSR 4 2x", ["Extra"] = "VINT_FSR_FG_VERSION=3.1.6" }, hw);
            Assert(pinned.Game["frame_gen"] == "fsr 2x" && pinned.Env["VINT_FSR_FG_VERSION"] == "3.1.6", "Advanced provider pin survives F10 startup.");
            foreach (var key in new[] { "ray_regeneration", "dof", "vignette", "taa" })
                Assert(planOff.Game[key] == "default", "Reset session-only F10 setting " + key);
            foreach (var key in new[] { "temporal_aa", "heat_haze" })
                Assert(!planOff.Game.ContainsKey(key), "Leave F10 setting untouched " + key);

            var dir = Path.Combine(store.Data, title.Id);
            Directory.CreateDirectory(dir);
            var settingsFile = Path.Combine(dir,"settings.ini");
            File.WriteAllText(settingsFile, "[untested]\r\nunknown = keep\r\nheat_haze = off\r\ntemporal_aa = on\r\nray_regeneration = on\r\n");
            var game = new GameSettings(store.Data, title);
            game.Write(runtime.Plan.Game);
            var contents = File.ReadAllText(settingsFile);
            Assert(contents.Contains("unknown = keep") && contents.Contains("heat_haze = off") && contents.Contains("temporal_aa = on")
                && contents.Contains("ray_regeneration = default"), "Preserve unrelated settings.");
            File.WriteAllText(settingsFile, contents.Replace("resolution = 2560x1440","resolution = 1920x1080")
                .Replace("frame_gen = off", "frame_gen = fsr 4 2x")
                .Replace("motion_blur = default", "motion_blur = off").Replace("upscaler_mode = native","upscaler_mode = quality"));
            game = new GameSettings(store.Data, title);
            var imported = new Values(s) { ["Resolution"]="720p" };
            Assert(game.Sync(imported, new LaunchPlan(store, imported, hw).Game), "Import F10 changes.");
            Assert(imported["FrameGen"] == "FSR 4 2x" && new LaunchPlan(store, imported, hw).Game["frame_gen"] == "fsr 4 2x", "F10 FSR 4 choice reaches the next launch.");
            Assert(imported["Resolution"] == "720p" && imported["UpscaleQuality"] == "Quality" && imported["D_motion_blur"] == "off", "Per-setting launcher precedence.");
            var reverted = new Values(s);
            game.Sync(reverted, runtime.Plan.Game, new HashSet<string> { "UpscaleQuality" });
            Assert(reverted["UpscaleQuality"] == "Native", "Reverting to the original value in the launcher wins over F10.");
            foreach (var name in preset.Values.Where(x => x != "Native"))
            {
                var wire = GameLink.ToGame("UpscaleQuality", name);
                File.WriteAllText(settingsFile, contents.Replace("upscaler_mode = native", "upscaler_mode = " + wire));
                var fromGame = new Values(s);
                Assert(new GameSettings(store.Data, title).Sync(fromGame, runtime.Plan.Game)
                    && fromGame["UpscaleQuality"] == name && new LaunchPlan(store, fromGame, hw).Game["upscaler_mode"] == wire,
                    "F10 preset survives a relaunch " + name);
            }
            File.AppendAllText(settingsFile,"OtherEdit = changed\n");
            Fails<IOException>(() => game.Write(runtime.Plan.Game), "stale game settings write");
            game = new GameSettings(store.Data, title);
            game.Write(new Values(runtime.Plan.Game) { ["exposure"] = "0.5" });
            new GameSettings(store.Data, title).Write(new Values(runtime.Plan.Game));
            Assert(Values.Parse(File.ReadAllText(settingsFile))["exposure"] == "default", "Reset launcher exposure to Auto.");

            var saves = Path.Combine(dir, "saves");
            Directory.CreateDirectory(Path.Combine(saves,"nested"));
            var original = Path.Combine(saves,"nested","test.dat");
            File.WriteAllText(original,"synthetic");
            Runtime.Backup(dir);
            var archive = Directory.GetFiles(Path.Combine(dir,"auto-backups"),"*.zip").Single();
            using (var zip = ZipFile.OpenRead(archive))
                Assert(zip.Entries.Single().FullName == "nested/test.dat" && File.ReadAllText(original) == "synthetic", "Separate intact save backup.");

            File.WriteAllText(store.Classic, "# Inert test script");
            Fails<IOException>(() => Runtime.ClassicInfo(store,ActionKind.Benchmark), "missing benchmark seed");
            Directory.CreateDirectory(Path.Combine(root,@"bench\save"));
            File.WriteAllText(Path.Combine(root,"bench-watch.ps1"), "# Inert test script");
            File.WriteAllText(Path.Combine(root,@"bench\save\dummy"), "seed");
            var start = Runtime.ClassicInfo(store, ActionKind.Benchmark);
            Assert(start.Arguments.EndsWith(" -NoGui -Benchmark") && !start.UseShellExecute && !start.Arguments.Contains("Bypass"), "Guarded isolated benchmark command.");
            Assert(!Directory.Exists(Path.Combine(root, "bench-data")), "Command preview starts no benchmark.");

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

            // Exercise only this test assembly in child mode. The placeholder
            // game executable, runtime and PowerShell helpers are never started.
            var stdout = Path.Combine(scratch,"child.log");
            int code = await ChildProcess.Start(Assembly.GetExecutingAssembly().Location, "--probe", root,
                new Values { ["VINT_UPSCALER"]="fsr", ["VINT_RAY_SCOPE"]="glass" }, stdout);
            Assert(code == 7 && File.ReadAllText(stdout).Trim() == "fsr" && File.ReadAllText(stdout + ".err").Trim() == "glass",
                "Native child exit status, environment and direct log handles.");

            WriteParityCases(store);
            var timer = Stopwatch.StartNew();
            var local = await Task.Run(Hardware.Detect);
            Assert(!string.IsNullOrEmpty(local.Cpu) && local.Width > 0 && local.Height > 0, "Hardware probe.");
            Console.WriteLine("Hardware detection " + timer.ElapsedMilliseconds + " ms, VRAM returned: " + (local.Vram > 0) +
                ", memory returned: " + (local.Ram > 0) + ", screen dimensions returned: " + (local.Height > 1));
        }

        static void WriteParityCases(Store store)
        {
            var cases = new List<object>();
            void Add(string name, Values s, Hardware hw)
            {
                var plan = new LaunchPlan(store, s, hw);
                cases.Add(new
                {
                    name, settings = s, hw = new { hw.Gpu, Gen = hw.Generation, IsAMD = hw.Amd, VramGB = hw.Vram,
                        RamGB = hw.Ram, hw.Threads, hw.Width, hw.Height }, env = plan.Env, game = plan.Game, args = plan.Arguments
                });
            }
            var machines = new[] { Radeon(),
                new Hardware { Gpu="AMD Radeon RX 6700 XT", Vram=12, Ram=16, Threads=12, Width=3840, Height=2160 },
                new Hardware { Gpu="AMD Radeon RX 7600M", Vram=8, Ram=12, Threads=8, Width=1920, Height=1080 },
                new Hardware { Gpu="NVIDIA GeForce test", Vram=24, Ram=64, Threads=24, Width=3440, Height=1440 },
                new Hardware { Gpu="AMD Radeon 890M", Vram=8, Ram=24, Threads=16, Width=1920, Height=1200 }
            };
            int sequence = 0;
            foreach (var hw in machines) Add(hw.Generation, Preferences.Defaults(), hw);
            foreach (var opt in Option.All)
                foreach (var value in opt.Values)
                {
                    var settings = Preferences.Defaults();
                    settings[opt.Key] = value;
                    Add(opt.Key + "=" + value, settings, machines[sequence++ % machines.Length]);
                }
            foreach (var hw in machines)
            {
                var custom = Preferences.Defaults();
                custom["Extra"] = "VINT_LOG=vint=debug;VINT_CARD_BUDGET_MB=1536;VINT_LOCAL_UPLOAD_MIB=256;VINT_RAY_SCOPE=water";
                custom["FrameGen"] = "FSR 2x"; custom["Upscaler"] = "Off"; custom["FsrVersion"] = "3.1 (FSR 3)";
                custom["StreamBudget"] = "2740 MB"; custom["Console"] = "Series S"; custom["RayRegeneration"] = "On";
                Add("Mixed " + hw.Generation, custom, hw);
                foreach (string kind in new[] { "FSR 2x", "FSR 4 2x", "FSR 3.1 2x" })
                    Add(kind + " " + hw.Generation, new Values(custom) { ["FrameGen"] = kind, ["FsrVersion"] = "4.1 (FSR 4)" }, hw);
                Add("Forced FG 3.1.6 " + hw.Generation, new Values(custom) { ["FrameGen"] = "FSR 4 2x", ["Extra"] = "VINT_FSR_FG_VERSION=3.1.6" }, hw);
            }
            var serializer = new JavaScriptSerializer { MaxJsonLength = 16 * 1024 * 1024 };
            File.WriteAllText(Path.Combine(scratch, "plans.json"), serializer.Serialize(new
                { root = store.Root, defaults = Preferences.Defaults(), cases }), new UTF8Encoding(true));
        }
    }
}
