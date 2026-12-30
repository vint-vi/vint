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

        static string[] RuntimeSwitches(LaunchPlan plan) => plan.Env.Where(x => x.Value == "1"
            && System.Text.RegularExpressions.Regex.IsMatch(x.Key, "^VINT_V[2-9]_")).Select(x => x.Key.Substring(5)).OrderBy(x => x).ToArray();

        static void VerifyRuntime(Store store, Values auto)
        {
            var combined = Option.All.Where(o => o.Switches != null).ToArray();
            string[] Expected(IEnumerable<Option> options) =>
                options.SelectMany(o => o.Switches).Distinct().OrderBy(x => x).ToArray();
            string[] Sent(Values s) => RuntimeSwitches(new LaunchPlan(store, s, Radeon()));
            var defaults = Preferences.Defaults();
            var none = new Values(auto);
            foreach (var opt in combined) none[opt.Key] = "Off";
            Assert(combined.Length == 21 && Sent(auto).SequenceEqual(Expected(combined)), "Recommended Runtime work is on.");
            Assert(Sent(none).Length == 0, "Runtime work can be turned off.");
            foreach (var opt in combined)
            {
                var one = new Values(none) { [opt.Key] = opt.IsToggle ? "On" : "Lightweight" };
                Assert(Sent(one).SequenceEqual(Expected(new[] { opt })), opt.Key + " sends only its own switches.");
            }
            foreach (var mode in new[] { "Detailed", "Hitch capture" })
                Assert(new LaunchPlan(store, new Values(auto) { ["RuntimeRecording"] = mode }, Radeon()).Env["VINT_V5_MODE"]
                    == (mode == "Detailed" ? "detailed" : "hitch"), "Recording detail " + mode);
            Assert(!new LaunchPlan(store, auto, Radeon()).Env.ContainsKey("VINT_V5_MODE"), "Lightweight recordings by default.");
            foreach (var key in new[] { "V8Structures", "V3Compute", "RuntimeV1" })
                Assert(defaults[key] == "Off", key + " stays opt-in.");
            Assert(new LaunchPlan(store, new Values(none) { ["V8Structures"] = "On" }, Radeon()).Env["VINT_V8_STRUCTURES"] == "1",
                "Structure reuse can be tested alone.");

            // Settings written by builds with separate V2 to V9 switches.
            var older = new Values();
            foreach (var name in combined.SelectMany(o => o.Switches).Concat(new[] {
                "V3_COMPUTE", "V4_PROFILE", "V5_LIGHTING", "V5_STRUCTURES", "V8_CLEANUP", "V8_STRUCTURES", "V9_CONSOLIDATE" }))
                older[name.Replace("_", "")] = "Off";
            older["V5Mode"] = "Lightweight";
            older["RuntimeV1"] = "Off";
            Values Load(Values source) => Preferences.Load(source.Serialize());
            var untouched = Load(older);
            Assert(combined.All(o => untouched[o.Key] == defaults[o.Key]), "An untouched install gets the recommended options.");
            var preset = new Values(older);
            foreach (var name in combined.SelectMany(o => o.Switches)) preset[name.Replace("_", "")] = "On";
            preset["V9Consolidate"] = "On";
            var kept = Load(preset);
            Assert(Sent(kept).SequenceEqual(Expected(combined)) && kept["V8Structures"] == "Off" && kept["V3Compute"] == "Off"
                && kept["RuntimeRecording"] == "Lightweight", "The old V9 preset keeps the same switches.");
            var part = Load(new Values(older) { ["V7Glass"] = "On", ["V8Consolidate"] = "On", ["V3Compute"] = "On" });
            Assert(combined.All(o => part[o.Key] == (o.Key == "RuntimeGlass" ? "On" : "Off")) && part["V3Compute"] == "On",
                "A partial choice stays partial.");
            var hitch = Load(new Values(older) { ["V5Profile"] = "On", ["V5Mode"] = "Hitch capture", ["V4Profile"] = "On" });
            Assert(hitch["RuntimeRecording"] == "Hitch capture", "Recording detail carries over.");
            Assert(Load(new Values(older) { ["V4Profile"] = "On" })["RuntimeRecording"] == "Detailed", "Detailed timing carries over.");
            Assert(Load(new Values(preset) { ["V8Structures"] = "On" })["V8Structures"] == "Off"
                && Load(new Values(older) { ["V8Structures"] = "On" })["V8Structures"] == "On", "Structure reuse follows what used to run.");
            var again = Load(new Values(part) { ["RuntimeGlass"] = "Off", ["RuntimeRays"] = "On" });
            Assert(again["RuntimeGlass"] == "Off" && again["RuntimeRays"] == "On", "Translation happens once.");
            Assert(Preferences.Import(preset.Serialize())["RuntimeShadows"] == "On"
                && !Preferences.Import("Resolution=4K").ContainsKey("RuntimeShadows"), "Imported settings translate too.");
            var target = Preferences.Defaults();
            new Slot { Settings = new Dictionary<string,string>(new Values(older) { ["V6Probes"] = "On" }) }.Apply(target, false);
            Assert(target["RuntimeProbes"] == "On" && target["RuntimeShadows"] == "Off", "Saved profiles translate too.");
            Assert(defaults["Console"] == "PS5 Pro" && Preferences.Load("Console=Profile")["Console"] == "Series X"
                && Preferences.Load("Console=Series S")["Console"] == "Series S" && Preferences.Load("")["Console"] == "PS5 Pro",
                "New installs start on PS5 Pro and existing pictures do not change.");
        }

        static void VerifyPlayStation(Store store)
        {
            var defaults = store.Load();
            var hw = new Hardware { Gpu = "AMD Radeon RX 6600", Vram = 8, Ram = 16, Height = 1440 };
            var pro = new Values(defaults) {
                ["Console"] = "PS5 Pro", ["Prompts"] = "PlayStation", ["UpscaleQuality"] = "Profile",
                ["DsStrength"] = "Weak", ["DsTouchpad"] = "Split", ["DsHaptics"] = "Off"
            };
            var ps = new LaunchPlan(store, pro, hw);
            Assert(ps.Arguments.StartsWith("--console ps5-pro") && ps.Game["upscaler_mode"] == "balanced"
                && ps.Game["directional_shadow_quality"] == "default", "Let the runner apply PS5 Pro defaults.");
            Assert(ps.Env["VINT_PROMPTS"] == "playstation" && ps.Env["VINT_DS_TRIGGER_STRENGTH"] == "weak"
                && ps.Env["VINT_DS_TOUCHPAD"] == "split" && ps.Env["VINT_DS_HAPTICS"] == "0", "DualSense controls.");
            pro["D_directional_shadow_quality"] = "medium";
            pro["UpscaleQuality"] = "Native";
            pro["Prompts"] = "Xbox";
            ps = new LaunchPlan(store, pro, hw);
            Assert(ps.Game["directional_shadow_quality"] == "medium" && ps.Game["upscaler_mode"] == "native"
                && ps.Env["VINT_PROMPTS"] == "xbox", "Graphics and prompts override independently.");
            pro["Prompts"] = "Auto";
            pro["Controls"] = "Controller only";
            pro["DsTouchpad"] = "Map";
            ps = new LaunchPlan(store, pro, hw);
            Assert(!ps.Env.ContainsKey("VINT_PROMPTS") && ps.Env["VINT_DS_TOUCHPAD"] == "map"
                && ps.Env["VINT_MNK"] == "0", "Live prompts and controller-only map navigation.");
            Assert(!ps.Env.ContainsKey("VINT_RAY_RAW") && !ps.Env.ContainsKey("VINT_RAIN_FIX")
                && !ps.Env.ContainsKey("VINT_WEATHER"), "Keep seasonal weather and native reflection defaults.");
            Assert(ps.Env["VINT_OVERLAY_OPACITY"] == "80" && !ps.Env.ContainsKey("VINT_OVERLAY_BLUR"), "Translucent overlay defaults.");
            pro["OverlayOpacity"] = "60%";
            pro["OverlayBlur"] = "On";
            pro["RayRaw"] = pro["RainFix"] = "On";
            Assert(!ps.Env.ContainsKey("VINT_RAY_ROUGH") && !ps.Env.ContainsKey("VINT_FSR_MASKS"), "Temporal experiments default off.");
            Assert(pro["TextureFilter"] == "16x" && pro["TextureBias"] == "Off" && !ps.Env.ContainsKey("VINT_ANISOTROPY")
                && !ps.Env.ContainsKey("VINT_UPSCALER_BIAS"), "Texture filtering follows the runner's defaults.");
            pro["TextureFilter"] = "Game";
            pro["TextureBias"] = "Match output";
            pro["RayRough"] = "On";
            pro["FsrMasks"] = "Both";
            pro["RayResolution"] = "Full";
            pro["Weather"] = "Varied";
            pro["WeatherVariance"] = "Medium";
            ps = new LaunchPlan(store, pro, hw);
            Assert(ps.Env["VINT_OVERLAY_OPACITY"] == "60" && ps.Env["VINT_OVERLAY_BLUR"] == "1"
                && !ps.Env.ContainsKey("VINT_PERF_OVERLAY"), "Panel style is independent of F9 visibility.");
            Assert(ps.Env["VINT_RAY_ROUGH"] == "1" && ps.Env["VINT_FSR_MASKS"] == "both", "Temporal experiments selected.");
            Assert(ps.Env["VINT_ANISOTROPY"] == "game" && ps.Env["VINT_UPSCALER_BIAS"] == "match", "The game's own filtering and matched sharpness.");
            var filtered = new LaunchPlan(store, new Values(pro) { ["TextureFilter"] = "8x", ["TextureBias"] = "Full" }, hw).Env;
            Assert(filtered["VINT_ANISOTROPY"] == "8" && filtered["VINT_UPSCALER_BIAS"] == "1", "A chosen filtering level and the game's sharpness.");
            Assert(ps.Env["VINT_RAY_RAW"] == "1" && ps.Env["VINT_RAY_FULL"] == "1" && !ps.Env.ContainsKey("VINT_RAY_REGENERATION")
                && ps.Env["VINT_RAIN_FIX"] == "1" && ps.Env["VINT_WEATHER"] == "varied"
                && ps.Env["VINT_WEATHER_VARIANCE"] == "medium", "Independent weather and reflection options.");
            pro["Extra"] = "VINT_DS_TRIGGER_STRENGTH=45";
            Assert(new LaunchPlan(store, pro, hw).Env["VINT_DS_TRIGGER_STRENGTH"] == "45", "Numeric trigger override.");
        }

        static async Task VerifyCore()
        {
            var training = ChildProcess.EnvironmentBlock(new Values(), training: true).Split('\0');
            Assert(training.Contains("LLVM_PROFILE_FILE=personal.profraw") && training.Contains("VINT_PGO_CAPTURE=1")
                && !LaunchPlan.Allowed("VINT_PGO_CAPTURE"), "Only the launcher training session enables LLVM recording.");
            var tune = new Store(Path.Combine(scratch, "personal fixture"));
            Directory.CreateDirectory(tune.Bin);
            File.WriteAllText(tune.Engine, "original");
            var candidate = Path.Combine(tune.Root, "new.exe");
            File.WriteAllText(candidate, "optimized");
            Fails<IOException>(() => PersonalBuild.Replace(tune, candidate, "stale"), "concurrent update");
            PersonalBuild.Replace(tune, candidate, PersonalBuild.Hash(tune.Engine));
            Assert(File.ReadAllText(tune.Engine) == "optimized" && File.ReadAllText(PersonalBuild.Backup(tune)) == "original",
                "Install only the new runner and retain the original.");
            PersonalBuild.Replace(tune, PersonalBuild.Backup(tune), PersonalBuild.Hash(tune.Engine));
            Assert(File.ReadAllText(tune.Engine) == "original" && File.ReadAllText(PersonalBuild.Backup(tune)) == "optimized",
                "Restore is reversible.");
            string root = Path.Combine(scratch, "test package");
            Directory.CreateDirectory(root);
            File.WriteAllText(Path.Combine(root, "version.txt"), "test-1");
            var store = new Store(root);
            var defaults = store.Load();
            defaults["Console"] = "Series X"; // leaves every Auto choice to the game or display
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

            var old = new Store(Path.Combine(scratch, "legacy"));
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
            s["Console"] = "Series X";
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
            VerifyPlayStation(store);
            var runtime = new Runtime(store, new Values(s), hw, true);
            var env = runtime.EnvironmentForRun(false);
            var kept = new Values(s) { ["Extra"] = "VINT_COMPUTE_ALL=0" };
            Assert(env["VINT_COMPUTE_ALL"] == "" && runtime.EnvironmentForRun(false, true)["VINT_COMPUTE_ALL"] == "1"
                && new Runtime(store, kept, hw, false).EnvironmentForRun(false, true)["VINT_COMPUTE_ALL"] == "0",
                "Only Compile prepares every listed compute pipeline, and Extra can turn that off.");
            var pipelines = Path.Combine(scratch, @"cache-state\pipelines");
            var stateRoot = Path.GetDirectoryName(pipelines);
            Assert(Runtime.StateOf(stateRoot) == CacheState.Empty, "No cache folder.");
            Directory.CreateDirectory(Path.Combine(pipelines, @"blobs\00"));
            File.WriteAllText(Path.Combine(pipelines, "created-pipelines.bin"), "");
            Assert(Runtime.StateOf(stateRoot) == CacheState.Empty, "An empty list has nothing to compile.");
            File.WriteAllText(Path.Combine(pipelines, "created-pipelines.bin"), "list");
            Assert(Runtime.StateOf(stateRoot) == CacheState.Listed, "Empty blob folders are a clear cache.");
            File.WriteAllText(Path.Combine(pipelines, @"blobs\00\one"), "blob");
            Assert(Runtime.StateOf(stateRoot) == CacheState.Compiled, "Any compiled file counts.");
            var tuned = new LaunchPlan(store, defaults, hw).Env;
            var output = new Values(defaults) { ["Extra"] = "VINT_SWAPCHAIN_OUTPUT=0;VINT_REFRESH_STATS=1;VINT_FSR_SWAPCHAIN=0" };
            var displayTrial = new LaunchPlan(store, output, hw).Env;
            Assert(!tuned.ContainsKey("VINT_SWAPCHAIN_OUTPUT") && !tuned.ContainsKey("VINT_REFRESH_STATS")
                && !tuned.ContainsKey("VINT_FSR_SWAPCHAIN") && displayTrial["VINT_FSR_SWAPCHAIN"] == "0"
                && displayTrial["VINT_SWAPCHAIN_OUTPUT"] == "0" && displayTrial["VINT_REFRESH_STATS"] == "1",
                "Keep the runner display defaults and allow the output and FSR rollbacks and DXGI counters.");
            Assert(tuned["VINT_GRAPHICS_UPLOAD_KIB"] == "16384" && tuned["VINT_LOCAL_UPLOAD_MIB"] == "128"
                && tuned["VINT_SPLIT_RECORDERS"] == "1" && tuned["VINT_PRIMARY_RECORDERS"] == "1"
                && tuned["VINT_COPY_ON_GRAPHICS"] == "0" && tuned["VINT_UPLOAD_SPANS"] == "1",
                "Use local staging, partial uploads and the indoor recorder defaults.");
            Assert(tuned["VINT_DESCRIPTOR_FAST"] == "1" && tuned["VINT_KEPT_MIPS_ADAPTIVE"] == "1",
                "Include the warm-walk texture and descriptor settings.");
            var unpacked = new Values(defaults) { ["Extra"] = "VINT_VRAM_PACK=0" };
            Assert(tuned["VINT_VRAM_PACK"] == "1" && new LaunchPlan(store, unpacked, hw).Env["VINT_VRAM_PACK"] == "0",
                "Heap packing defaults on with a Tools rollback.");
            bool removeTrial;
            string trial, restoredExtra;
            Assert(Preferences.TryLightingTrial("VINT_LOG=info", out removeTrial, out trial) && !removeTrial,
                "Lighting and recording can be selected alongside other switches.");
            var lighting = new LaunchPlan(store, new Values(defaults) { ["Extra"] = trial }, hw).Env;
            Assert(lighting["VINT_SHADER_TUNE"] == Preferences.LightingSelection &&
                lighting["VINT_RT_RECORD_BATCH"] == "1" && lighting["VINT_RECORDER_SIBLINGS"] == "2" && lighting["VINT_TABLE_RECORDS"] == "1" &&
                lighting["VINT_ROOT_SPANS"] == "1" && lighting["VINT_LOG"] == "info" &&
                !tuned.ContainsKey("VINT_RECORDER_SIBLINGS"), "Forward the trial only on request.");
            Assert(Preferences.TryLightingTrial(trial, out removeTrial, out restoredExtra) && removeTrial && restoredExtra == "VINT_LOG=info",
                "Removing the trial preserves unrelated switches.");
            var card16 = hw;
            Assert(new LaunchPlan(store, defaults, card16).Env["VINT_ALIAS_SHARE"] == "1"
                && new LaunchPlan(store, defaults, new Hardware { Vram = 20 }).Env["VINT_ALIAS_SHARE"] == "0"
                && !new LaunchPlan(store, defaults, new Hardware { Vram = 12 }).Env.ContainsKey("VINT_ALIAS_SHARE"),
                "16 GB cards share, larger cards stay separate, smaller cards retain budget detection.");
            var labOnly = new Values(defaults) { ["Extra"] = "VINT_MESH_TRIM=1;VINT_MESH_PACK=1" };
            var normal = new LaunchPlan(store, labOnly, card16).Env;
            Assert(!normal.ContainsKey("VINT_MESH_PACK")
                && !normal.ContainsKey("VINT_MESH_TRIM") && normal["VINT_ALIAS_SHARE"] == "1",
                "Developer packing trials stay out of desktop settings.");
            string separate;
            Assert(Preferences.TrySeparateMemory(trial, out removeTrial, out separate) && !removeTrial &&
                new LaunchPlan(store, new Values(defaults) { ["Extra"] = separate }, card16).Env["VINT_ALIAS_SHARE"] == "0",
                "Memory sharing can be disabled alongside lighting.");
            Assert(Preferences.TrySeparateMemory(separate, out removeTrial, out restoredExtra) && removeTrial && restoredExtra == trial,
                "Restoring sharing preserves lighting and custom switches.");
            foreach (var custom in new[] { "VINT_ALIAS_SHARE=1", "vint_alias_share = 1", separate + ";VINT_ALIAS_SHARE=0" })
                Assert(!Preferences.TrySeparateMemory(custom, out removeTrial, out restoredExtra) && restoredExtra == custom,
                    "Preserve custom and conflicting alias switches.");
            var earlier = trial.Replace("VINT_RT_RECORD_BATCH=1;", "").Replace("SIBLINGS=2", "SIBLINGS=1")
                .Replace("39f0e9aeb156a61c=295698432", "39f0e9aeb156a61c=27262976");
            Assert(Preferences.TryLightingTrial(earlier, out removeTrial, out restoredExtra) && removeTrial && restoredExtra == "VINT_LOG=info",
                "An earlier exact lighting trial is still removable.");
            foreach (var custom in new[] { "VINT_RT_RECORD_BATCH=0", "vint_shader_tune=1234", "VINT_ROOT_SPANS=0", trial + ";VINT_TABLE_RECORDS=0" })
                Assert(!Preferences.TryLightingTrial(custom, out removeTrial, out restoredExtra) && restoredExtra == custom,
                    "Keep existing custom shader and recording switches.");
            var revert = new Values(defaults) { ["Extra"] = "VINT_SPLIT_RECORDERS=0;VINT_PRIMARY_RECORDERS=0;VINT_GRAPHICS_UPLOAD_KIB=0;VINT_LOCAL_UPLOAD_MIB=0;VINT_UPLOAD_SPANS=0" };
            var untuned = new LaunchPlan(store, revert, hw).Env;
            Assert(new[] { "VINT_GRAPHICS_UPLOAD_KIB", "VINT_LOCAL_UPLOAD_MIB", "VINT_SPLIT_RECORDERS", "VINT_PRIMARY_RECORDERS", "VINT_UPLOAD_SPANS" }
                .All(key => untuned[key] == "0"), "Explicit performance overrides win.");
            Assert(env["VINT_THEME_ACCENT"] == "#FFD3FF" && env["VINT_THEME_BG"] == "#26263D", "Dusk accents over the VINT overlay background.");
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
            Assert(runtime.SetupIssue() != null, "Missing D3D12 explained before launch.");
            Directory.CreateDirectory(Path.Combine(store.Bin,"D3D12"));
            File.WriteAllText(Path.Combine(store.Bin,@"D3D12\D3D12Core.dll"),"inert placeholder");
            Assert(runtime.SetupIssue() == null, "Native play without fallback.");
            var failover = new Values(s) { ["ModMenu"]="On" };
            Assert(new Runtime(store, failover, hw, false).SetupIssue().Contains("VISE"), "Existing menu setting preserved.");
            Directory.CreateDirectory(Path.Combine(store.Root, "addons"));
            var bundle = Path.Combine(store.Root, @"addons\VISE-1.2.2.zip");
            File.WriteAllText(bundle, "bad zip");
            Assert(new Runtime(store, failover, hw, false).SetupIssue() == null, "Bundled VISE uses desktop setup.");
            Fails<InvalidDataException>(() => Vise.Configure(store.Root, true), "invalid VISE digest");
            Assert(!File.Exists(Path.Combine(store.Bin, "xinput1_4.dll")), "No activation on verification failure.");
            File.Delete(bundle);
            var quality = new Values(defaults) { ["GameDir"] = folder, ["ModMenu"] = "On", ["Extra"] = "VINT_LOCAL_UPLOAD_MIB=0" };
            Preferences.IndoorQuality(quality);
            var indoor = new LaunchPlan(store, quality, hw);
            Assert(indoor.Resolution == "1440p" && indoor.Generation == "Off" && indoor.Preset == "Quality"
                && indoor.Game["motion_blur"] == "off" && indoor.Game["upscaler_sharpening"] == "0.2"
                && indoor.Env["VINT_LOCAL_UPLOAD_MIB"] == "0" && quality["ModMenu"] == "On", "Quality preset preserves add-ons and overrides.");
            quality["D_reflection_quality"] = "low";
            Preferences.IndoorNative(quality);
            var nativeWalk = new LaunchPlan(store, quality, hw);
            Assert(nativeWalk.Arguments.StartsWith("--console ps5-pro") && nativeWalk.Game["reflection_quality"] == "default"
                && nativeWalk.Resolution == "4K" && nativeWalk.Generation == "Off" && nativeWalk.Preset == "Native"
                && nativeWalk.Game["upscaler_mode"] == "native" && nativeWalk.Game["frame_pacing"] == "smooth"
                && nativeWalk.Env["VINT_FG_SCHEDULER"] == "smooth" && nativeWalk.Env["VINT_PERF_OVERLAY"] == "2"
                && nativeWalk.Env["VINT_LOCAL_UPLOAD_MIB"] == "0", "Native AA uses Smooth pacing and expanded F9.");
            void VerifyNativeOption(string key, string variable, string value = "On", string code = "1")
            {
                var option = Option.ByKey[key];
                Assert(option.Page == Section.Experiments && option.Group == (key.StartsWith("Tree", StringComparison.Ordinal) ? "Foliage" : key.StartsWith("Hustler", StringComparison.Ordinal) ? "Hustler-AMD" : "Hybrid native renderer")
                    && defaults[key] == "Off" && !nativeWalk.Env.ContainsKey(variable), key + " stays off with Native AA.");
                var enabled = new Values(quality) { [key] = value };
                var restored = new Values(quality);
                Slot.From(enabled, true).Apply(restored, true);
                var plan = new LaunchPlan(store, restored, hw);
                var expected = new Values(nativeWalk.Env) { [variable] = code };
                Assert(ChildProcess.EnvironmentBlock(plan.Env) == ChildProcess.EnvironmentBlock(expected)
                    && plan.Game.Serialize() == nativeWalk.Game.Serialize() && plan.Arguments == nativeWalk.Arguments,
                    key + " changes only its own runner switch after profile reload.");
            }
            var wider = new Values(quality) { ["NativeWide"] = "On" };
            var widerRestored = new Values(quality);
            Slot.From(wider, true).Apply(widerRestored, true);
            var widePlan = new LaunchPlan(store, widerRestored, hw);
            var wideEnv = new Values(nativeWalk.Env) {
                ["VINT_RT_RECORD_BATCH"] = "1", ["VINT_RECORDER_SIBLINGS"] = "2",
                ["VINT_TABLE_RECORDS"] = "1", ["VINT_ROOT_SPANS"] = "1",
                ["VINT_SHADER_TUNE"] = Preferences.WideLightingSelection
            };
            var core = new Values(quality) { ["NativeOwner"] = "On", ["NativeMarch"] = "Scalar loads" };
            foreach (var p in Preferences.HybridCore()) core[p.Key] = p.Value;
            var corePlan = new LaunchPlan(store, core, hw);
            var coreEnv = new Values(wideEnv) {
                ["VINT_NATIVE_GATHER"] = "5", ["VINT_NATIVE_BLUR"] = "3",
                ["VINT_NATIVE_MARCH"] = "6", ["VINT_NATIVE_MESH_ALLOCATION"] = "4",
                ["VINT_NATIVE_LIGHT_ROWS"] = "1", ["VINT_PIECES_SHARED_GRAPHICS"] = "1"
            };
            foreach (var key in new[] { "PLACEMENT", "CONSTANTS", "TEMPORAL", "MASKS", "LUMINANCE",
                                        "TILED", "DISOCCLUSION", "RADIANCE", "COMPACT", "RECONSTRUCTION", "RESOLVED" })
                coreEnv["VINT_NATIVE_" + key] = "1";
            Assert(ChildProcess.EnvironmentBlock(coreEnv) == ChildProcess.EnvironmentBlock(corePlan.Env)
                && corePlan.Game.Serialize() == nativeWalk.Game.Serialize() && corePlan.Arguments == nativeWalk.Arguments,
                "4K core replaces only the visible hybrid settings with the measured selection.");
            core["Extra"] += ";VINT_NATIVE_TEMPORAL=0";
            Assert(new LaunchPlan(store, core, hw).Env["VINT_NATIVE_TEMPORAL"] == "0", "Core permits advanced overrides.");
            var selections = Preferences.WideLightingSelection.Split(',');
            Assert(defaults["NativeWide"] == "Off" && !nativeWalk.Env.ContainsKey("VINT_SHADER_TUNE")
                && selections.Length == 16 && selections.Select(t => t.Split('=')[0]).Distinct().Count() == 16
                && selections.Contains("39f0e9aeb156a61c=2443182080") && selections.Contains("34fb51b8a0312e82=1117782016")
                && selections.Contains("f0c91b4d2578f5bf=1117782016")
                && ChildProcess.EnvironmentBlock(widePlan.Env) == ChildProcess.EnvironmentBlock(wideEnv)
                && widePlan.Game.Serialize() == nativeWalk.Game.Serialize() && widePlan.Arguments == nativeWalk.Arguments,
                "The extended lighting experiment changes just the five measured switches after reload.");
            wider["Extra"] += ";VINT_SHADER_TUNE=39f0e9aeb156a61c=1048576;VINT_TABLE_RECORDS=0";
            var customWide = new LaunchPlan(store, wider, hw);
            Assert(customWide.Env["VINT_SHADER_TUNE"] == "39f0e9aeb156a61c=1048576" && customWide.Env["VINT_TABLE_RECORDS"] == "0"
                && customWide.Env["VINT_RECORDER_SIBLINGS"] == "2", "Explicit shader and recording switches take precedence.");
            VerifyNativeOption("NativeBind", "VINT_NATIVE_BIND");
            VerifyNativeOption("NativeDepthTiles", "VINT_NATIVE_DEPTH_TILES");
            VerifyNativeOption("NativeLighting", "VINT_NATIVE_LIGHTING");
            VerifyNativeOption("NativeGather", "VINT_NATIVE_GATHER");
            VerifyNativeOption("NativeGather", "VINT_NATIVE_GATHER", "Shader only", "2");
            VerifyNativeOption("NativeGather", "VINT_NATIVE_GATHER", "Batch only", "3");
            VerifyNativeOption("NativeGather", "VINT_NATIVE_GATHER", "Handwritten", "5");
            VerifyNativeOption("NativeGather", "VINT_NATIVE_GATHER", "Prefetch", "6");
            VerifyNativeOption("NativeTemporal", "VINT_NATIVE_TEMPORAL");
            VerifyNativeOption("NativeMasks", "VINT_NATIVE_MASKS");
            VerifyNativeOption("NativeMarch", "VINT_NATIVE_MARCH");
            VerifyNativeOption("NativeMarch", "VINT_NATIVE_MARCH", "Scalar loads", "2");
            VerifyNativeOption("NativeMarch", "VINT_NATIVE_MARCH", "Guarded rows", "3");
            VerifyNativeOption("NativeMarch", "VINT_NATIVE_MARCH", "Grouped constants", "4");
            VerifyNativeOption("NativeMarch", "VINT_NATIVE_MARCH", "Shared depth", "5");
            VerifyNativeOption("NativeMarch", "VINT_NATIVE_MARCH", "Shared depth + slices", "6");
            VerifyNativeOption("NativeDisocclusion", "VINT_NATIVE_DISOCCLUSION");
            VerifyNativeOption("NativeMeshRows", "VINT_NATIVE_MESH_ROWS");
            VerifyNativeOption("NativeMeshAllocation", "VINT_NATIVE_MESH_ALLOCATION");
            VerifyNativeOption("NativeMeshAllocation", "VINT_NATIVE_MESH_ALLOCATION", "Early exports", "2");
            VerifyNativeOption("NativeMeshAllocation", "VINT_NATIVE_MESH_ALLOCATION", "More shaders", "3");
            VerifyNativeOption("NativeMeshAllocation", "VINT_NATIVE_MESH_ALLOCATION", "Merged indices", "4");
            VerifyNativeOption("NativeMeshAllocation", "VINT_NATIVE_MESH_ALLOCATION", "Grouped counts", "5");
            VerifyNativeOption("NativeLuminance", "VINT_NATIVE_LUMINANCE");
            VerifyNativeOption("NativeBlur", "VINT_NATIVE_BLUR");
            VerifyNativeOption("NativeBlur", "VINT_NATIVE_BLUR", "Wave rounding", "3");
            VerifyNativeOption("NativeRadiance", "VINT_NATIVE_RADIANCE");
            VerifyNativeOption("NativeReconstruction", "VINT_NATIVE_RECONSTRUCTION");
            VerifyNativeOption("NativeShadows", "VINT_NATIVE_SHADOWS");
            VerifyNativeOption("NativeTiled", "VINT_NATIVE_TILED");
            VerifyNativeOption("NativePlacement", "VINT_NATIVE_PLACEMENT");
            var retired = Preferences.Load("NativeLightRecords=On\nNativeBentAO=On");
            Assert(retired["NativeLightRecords"] == "Off"
                && !new LaunchPlan(store, retired, card16).Env.Keys.Any(k => k is "VINT_NATIVE_LIGHT_ROWS" or "VINT_NATIVE_BENT_AO"),
                "Retired shader passes stay off in saved settings.");
            VerifyNativeOption("NativeLightRecords", "VINT_NATIVE_LIGHT_ROWS", "Grouped reads", "1");
            VerifyNativeOption("NativeLightRecords", "VINT_NATIVE_LIGHT_ROWS", "Include planes", "3");
            VerifyNativeOption("NativeResolved", "VINT_NATIVE_RESOLVED");
            VerifyNativeOption("NativeResolved", "VINT_NATIVE_RESOLVED", "Constant offsets", "3");
            VerifyNativeOption("NativeResolved", "VINT_NATIVE_RESOLVED", "Constant buffer", "5");
            VerifyNativeOption("NativeResolved", "VINT_NATIVE_RESOLVED", "Direct reads", "7");
            VerifyNativeOption("NativeCompact", "VINT_NATIVE_COMPACT");
            VerifyNativeOption("NativeConstants", "VINT_NATIVE_CONSTANTS");
            VerifyNativeOption("NativeDeferred", "VINT_NATIVE_DEFERRED");
            VerifyNativeOption("NativeMeshConstants", "VINT_NATIVE_MESH_CONSTANTS");
            VerifyNativeOption("NativeMeshConstants", "VINT_NATIVE_MESH_CONSTANTS", "Retain pipeline", "2");
            VerifyNativeOption("NativePanelSource", "VINT_NATIVE_PANEL_SOURCE");
            VerifyNativeOption("NativeZeroTests", "VINT_NATIVE_ZERO_TESTS");
            VerifyNativeOption("NativeZeroTests", "VINT_NATIVE_ZERO_TESTS", "Chains", "2");
            VerifyNativeOption("NativePlanePair", "VINT_NATIVE_PLANE_PAIR");
            VerifyNativeOption("NativeTileOrder", "VINT_NATIVE_TILE_ORDER");
            VerifyNativeOption("NativeRayClasses", "VINT_NATIVE_RAY_CLASSES");
            VerifyNativeOption("NativePanelUpload", "VINT_NATIVE_PANEL_UPLOAD");
            VerifyNativeOption("NativeRayRoutes", "VINT_NATIVE_RAY_ROUTES");
            VerifyNativeOption("TreeEdges", "VINT_TREE_EDGES");
            VerifyNativeOption("TreeHold", "VINT_TREE_HOLD");
            VerifyNativeOption("HustlerProfiles", "VINT_HUSTLER_PROFILES");
            VerifyNativeOption("HustlerProbe", "VINT_HUSTLER_PROBE");
            VerifyNativeOption("HustlerConstants", "VINT_HUSTLER_CONSTANTS");
            VerifyNativeOption("HustlerCounters", "VINT_HUSTLER_COUNTERS");
            VerifyNativeOption("HustlerGI", "VINT_HUSTLER_GI");
            VerifyNativeOption("HustlerReflections", "VINT_HUSTLER_REFLECTIONS");
            VerifyNativeOption("NativeProducts", "VINT_NATIVE_PRODUCTS");
            VerifyNativeOption("NativeSharedGeometry", "VINT_PIECES_SHARED_GRAPHICS");
            VerifyNativeOption("NativeOwner", "VINT_NATIVE_OWNER");
            VerifyNativeOption("NativeAudit", "VINT_NATIVE_AUDIT");
            var combined = new Values(defaults)
            {
                ["NativeBind"] = "On", ["NativeDepthTiles"] = "On", ["NativeLighting"] = "On",
                ["NativeTemporal"] = "On", ["NativeMasks"] = "On",
                ["NativeCompact"] = "On", ["NativeBlur"] = "On", ["NativeRadiance"] = "On",
                ["NativeLightRecords"] = "Grouped reads", ["NativeResolved"] = "On",
                ["NativeReconstruction"] = "On", ["NativeDisocclusion"] = "On", ["NativeMeshRows"] = "On", ["NativeMeshAllocation"] = "On",
                ["NativeMarch"] = "On", ["NativeLuminance"] = "On", ["NativeShadows"] = "On", ["NativeTiled"] = "On",
                ["NativeGather"] = "On", ["NativeAudit"] = "On", ["Extra"] = trial
            };
            var combinedEnv = new Values(lighting)
            {
                ["VINT_NATIVE_BIND"] = "1", ["VINT_NATIVE_DEPTH_TILES"] = "1", ["VINT_NATIVE_LIGHTING"] = "1",
                ["VINT_NATIVE_TEMPORAL"] = "1", ["VINT_NATIVE_MASKS"] = "1",
                ["VINT_NATIVE_COMPACT"] = "1", ["VINT_NATIVE_BLUR"] = "1", ["VINT_NATIVE_RADIANCE"] = "1",
                ["VINT_NATIVE_LIGHT_ROWS"] = "1", ["VINT_NATIVE_RESOLVED"] = "1",
                ["VINT_NATIVE_RECONSTRUCTION"] = "1", ["VINT_NATIVE_DISOCCLUSION"] = "1", ["VINT_NATIVE_MESH_ROWS"] = "1", ["VINT_NATIVE_MESH_ALLOCATION"] = "1",
                ["VINT_NATIVE_MARCH"] = "1", ["VINT_NATIVE_LUMINANCE"] = "1", ["VINT_NATIVE_SHADOWS"] = "1", ["VINT_NATIVE_TILED"] = "1",
                ["VINT_NATIVE_GATHER"] = "1", ["VINT_NATIVE_AUDIT"] = "1"
            };
            Assert(ChildProcess.EnvironmentBlock(new LaunchPlan(store, combined, hw).Env) == ChildProcess.EnvironmentBlock(combinedEnv),
                "Native passes can run together and preserve explicit shader tuning.");
            combined["Extra"] += ";VINT_NATIVE_LIGHTING=0;VINT_NATIVE_GATHER=0";
            combinedEnv["VINT_NATIVE_LIGHTING"] = combinedEnv["VINT_NATIVE_GATHER"] = "0";
            Assert(ChildProcess.EnvironmentBlock(new LaunchPlan(store, combined, hw).Env) == ChildProcess.EnvironmentBlock(combinedEnv),
                "Advanced switches can turn off both specialisations independently of binding and diagnostics.");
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
                Assert(plan.Env["VINT_FG_SCHEDULER"] == "smooth" && plan.Game["frame_pacing"] == "smooth", "Smooth scheduler by default.");
                selected["FgScheduler"] = "Immediate";
                var immediate = new LaunchPlan(store, selected, Radeon());
                Assert(immediate.Env["VINT_FG_SCHEDULER"] == "immediate" && immediate.Game["frame_pacing"] == "immediate", "Immediate reaches the runner and F10.");
                selected["FgScheduler"] = "Smooth+";
                var plus = new LaunchPlan(store, selected, Radeon());
                Assert(plus.Env["VINT_FG_SCHEDULER"] == "smooth+" && plus.Game["frame_pacing"] == "smooth+", "Smooth+ reaches the runner and F10.");
                Assert(plan.Game["frame_gen"] == generation.ToLowerInvariant() && plan.Env["VINT_FSR_FG_VERSION"] == "" &&
                    plan.Env["VINT_FRAME_GENERATOR"] == "fsr" && plan.Env["VINT_FRAME_GENERATION"] == "2x" &&
                    plan.Game["fsr_version"] == (superResolution.StartsWith("3.") ? "3.1" : "4.1") &&
                    plan.Env["VINT_ANTILAG2"] == "1" && plan.Env["VINT_EVEN_PACING"] == "1",
                    "Independent generation and upscaling choices " + generation + " " + superResolution);
            }
            var auto = new Values(defaults) { ["FrameGen"] = "FSR 2x", ["FsrVersion"] = "4.1 (FSR 4)" };
            Assert(defaults["FgReserve"] == "Off" && Option.ByKey["FgReserve"].Page == Section.Experiments,
                "The FSR pacing experiment starts off in Experiments.");
            var control = new LaunchPlan(store, auto, Radeon());
            foreach (var opt in Option.All.Where(o => o.Group == "Hustler-AMD"))
            {
                string key = "VINT_HUSTLER_" + opt.Key.Substring(7).ToUpperInvariant();
                var selected = new LaunchPlan(store, new Values(auto) { [opt.Key] = "On" }, Radeon());
                Assert(defaults[opt.Key] == "Off" && !control.Env.ContainsKey(key) && selected.Env[key] == "1"
                    && selected.Env.Keys.Count(k => k.StartsWith("VINT_HUSTLER_", StringComparison.Ordinal)) == 1,
                    opt.Key + " is independent.");
            }
            VerifyRuntime(store, auto);
            var compute = new LaunchPlan(store, new Values(auto) { ["V3Compute"] = "On" }, Radeon());
            Assert(compute.Env["VINT_ASYNC_COMPUTE"] == "1" && compute.Env["VINT_ONE_QUEUE"] == "0"
                && compute.Env["VINT_SUBRENDER_WORKERS"] == "5", "V3 compute overrides the Radeon preset.");
            Assert(defaults["RuntimeV1"] == "Off" && !control.Env.ContainsKey("VINT_RUNTIME_V1")
                && new LaunchPlan(store, new Values(auto) { ["RuntimeV1"] = "On" }, Radeon()).Env["VINT_RUNTIME_V1"] == "1",
                "Runtime V1 requires explicit opt-in.");
            Assert(!control.Env.ContainsKey("VINT_FG_RESERVE") && control.Game["fg_reserve"] == "off",
                "Existing configurations never opt in.");
            var reserve = new LaunchPlan(store, new Values(auto) { ["FgReserve"] = "On", ["FgScheduler"] = "Smooth" }, Radeon());
            Assert(reserve.Env["VINT_FG_RESERVE"] == "1" && reserve.Game["fg_reserve"] == "on"
                && reserve.Game["frame_pacing"] == "smooth", "Share the pacing experiment with F10.");
            Assert(new LaunchPlan(store, auto, new Hardware { Gpu = "AMD Radeon RX 7900 XTX" }).Env["VINT_FSR_FG_VERSION"] == "3.1",
                "FSR Auto retains the compatibility provider on older cards.");
            var pinned = new LaunchPlan(store, new Values(auto) { ["FrameGen"] = "FSR 4 2x", ["Extra"] = "VINT_FSR_FG_VERSION=3.1.6" }, hw);
            Assert(pinned.Game["frame_gen"] == "fsr 2x" && pinned.Env["VINT_FSR_FG_VERSION"] == "3.1.6", "Advanced provider pin survives F10 startup.");
            foreach (var key in new[] { "ray_regeneration", "rain_fix", "dof", "vignette", "taa" })
                Assert(planOff.Game[key] == "default", "Reset session-only F10 setting " + key);
            foreach (var key in new[] { "temporal_aa", "heat_haze" })
                Assert(!planOff.Game.ContainsKey(key), "Leave F10 setting untouched " + key);

            var displayModes = new byte[128];
            displayModes[0] = displayModes[64] = 1;
            displayModes[28] = 1;
            Assert(Hardware.PrimarySource(displayModes, 2, 1) && !Hardware.PrimarySource(displayModes, 2, 0)
                && !Hardware.PrimarySource(displayModes, 2, uint.MaxValue), "Use the primary source for the display summary.");
            foreach (var mapper in Option.ByKey["HdrMapper"].Values)
            {
                var hdr = new LaunchPlan(store, new Values(defaults) { ["HdrMapper"] = mapper, ["HdrPeak"] = "600" }, hw);
                Assert(hdr.Env["VINT_HDR"] == "auto" && hdr.Game["hdr_tonemap"] == GameLink.ToGame("HdrMapper", mapper)
                    && hdr.Env["VINT_HDR_MAX_NITS"] == "600" && hdr.Game["hdr_game_white"] == "203"
                    && hdr.Game["hdr_ui_white"] == "203", "HDR values " + mapper);
            }
            foreach (var (saved, token) in new[] { ("RenoDX", "photopic"), ("RenoDRT", "photopic"), ("ACES", "vanilla plus") })
                Assert(GameLink.ToGame("HdrMapper", Option.ByKey["HdrMapper"].Read(saved)) == token, "Saved tone mapper " + saved);
            var calibration = new LaunchPlan(store, new Values(defaults) { ["Extra"] = "VINT_HDR_MAX_NITS=742" }, hw);
            Assert(calibration.Env["VINT_HDR_MAX_NITS"] == "742" && calibration.Game["hdr_peak"] == "default", "Custom HDR peak.");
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
                .Replace("frame_rate = 60", "frame_rate = 117")
                .Replace("frame_gen = off", "frame_gen = fsr 4 2x")
                .Replace("hdr_tonemap = game", "hdr_tonemap = psychov")
                .Replace("hdr_peak = auto", "hdr_peak = 800")
                .Replace("frame_pacing = smooth", "frame_pacing = immediate")
                .Replace("fg_reserve = off", "fg_reserve = on")
                .Replace("motion_blur = default", "motion_blur = off").Replace("upscaler_mode = native","upscaler_mode = quality"));
            game = new GameSettings(store.Data, title);
            var imported = new Values(s) { ["Resolution"]="720p" };
            Assert(game.Sync(imported, new LaunchPlan(store, imported, hw).Game), "Import F10 changes.");
            Assert(imported["FrameRate"] == "117" && new LaunchPlan(store, imported, hw).Game["frame_rate"] == "117",
                "Preserve a custom output cap with a simultaneous generation change.");
            Assert(imported["HdrMapper"] == "PsychoV" && imported["HdrPeak"] == "800", "Import live HDR preferences.");
            Assert(imported["FgScheduler"] == "Immediate", "Import live frame pacing.");
            Assert(imported["FgReserve"] == "On", "Import an F10 pacing experiment change.");
            var originals = new LaunchPlan(store, new Values(imported) { ["FrameGen"] = "Off", ["FgScheduler"] = "Smooth" }, hw);
            Assert(originals.Game["frame_pacing"] == "smooth" && originals.Env["VINT_FG_SCHEDULER"] == "smooth", "Smooth without generation.");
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

            Fails<IOException>(() => Benchmark.Prepare(store, s, hw), "missing benchmark seed");
            Directory.CreateDirectory(Path.Combine(root,@"bench\save"));
            File.WriteAllText(Path.Combine(root,"bench-watch.ps1"), "# Inert test script");
            Fails<IOException>(() => Benchmark.Prepare(store, s, hw), "empty benchmark seed");
            var seed = Path.Combine(root,@"bench\save\dummy");
            File.WriteAllText(seed, "seed");
            var before = s.Serialize();
            var bench = Benchmark.Prepare(store, s, hw);
            File.WriteAllText(Path.Combine(bench.Data, title.Id, "saves", "dummy"), "changed");
            var again = Benchmark.Prepare(store, s, hw);
            Assert(bench.Data != again.Data && bench.Data != store.Data && File.ReadAllText(seed) == "seed"
                && File.ReadAllText(Path.Combine(again.Data, title.Id, "saves", "dummy")) == "seed"
                && File.ReadAllText(Path.Combine(again.Data, title.Id, "settings.ini")) == File.ReadAllText(settingsFile)
                && s.Serialize() == before && again.EnvironmentForRun(false)["VINT_DATA_DIR"] == again.Data,
                "Independent benchmark copies leave player settings and seed alone.");
            Assert(bench.Plan.Game["frame_rate"] == "60" && bench.Plan.Game["frame_gen"] == "off"
                && bench.Plan.Resolution == "1440p" && bench.Plan.Preset == "Native" && bench.Plan.Env["VINT_NO_MODS"] == "1",
                "Isolated fixed benchmark preset.");
            Assert(!LaunchPlan.Allowed("VINT_DESKTOP_RESTART") &&
                !ChildProcess.EnvironmentBlock(new Values(), training:true).Contains("VINT_DESKTOP_RESTART="),
                "Restart handshake is private to desktop Play.");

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

            var restartLog = Path.Combine(scratch, "restart.log");
            code = await ChildProcess.Start(Assembly.GetExecutingAssembly().Location, "run --restart-probe", root,
                new Values(), restartLog);
            using var parent = Process.GetCurrentProcess();
            Assert(code == 0x56494E54 && File.ReadAllText(restartLog).Trim() == parent.Id.ToString(),
                "Desktop Play carries the restart process ID and preserves the runner restart code.");
            var priorityLog = Path.Combine(scratch, "priority.log");
            code = await ChildProcess.Start(Assembly.GetExecutingAssembly().Location, "--priority", root,
                new Values(), priorityLog, highPriority: true);
            Assert(code == 0 && File.ReadAllText(priorityLog).Trim() == "High", "Game child has High priority.");
            VerifyPlans(store);
            VerifyRemovedProviders(store, title);
            VerifyPadPipe();
            var timer = Stopwatch.StartNew();
            var local = await Task.Run(Hardware.Detect);
            Assert(!string.IsNullOrEmpty(local.Cpu) && local.Width > 0 && local.Height > 0, "Hardware probe.");
            Console.WriteLine("Hardware detection " + timer.ElapsedMilliseconds + " ms, VRAM returned: " + (local.Vram > 0) +
                ", memory returned: " + (local.Ram > 0) + ", screen dimensions returned: " + (local.Height > 1));
        }

        // Settings saved while DLSS, ANR and XeSS upscaling were offered.
        static void VerifyRemovedProviders(Store store, Title title)
        {
            var removed = new[] { "ANR", "DLSS", "NVIDIA", "Reflex", "NIS", "Aftermath" };
            Assert(!Option.All.Any(o => o.Values.Any(v => removed.Any(n => v.IndexOf(n, StringComparison.OrdinalIgnoreCase) >= 0)))
                && !Option.ByKey["Upscaler"].Values.Contains("XeSS"), "Only AMD and shared choices are offered.");
            foreach (var name in new[] { "VINT_DLSS_PATH", "VINT_DLSS_PRESET", "VINT_REFLEX", "VINT_AFTERMATH", "VINT_FG_LABEL" })
                Assert(!LaunchPlan.Allowed(name), "Removed runtime variable " + name);
            foreach (var mode in new[] { "ANR 2x (OptiScaler)", "ANR 3x (OptiScaler)", "ANR 4x (OptiScaler)" })
            {
                string text = "Upscaler=XeSS\nFrameGen=" + mode + "\nResolution=1440p\n" +
                    "Extra=VINT_DLSS_PRESET=k;VINT_REFLEX=on;VINT_UPSCALER=dlss;VINT_FRAME_GENERATOR=dlss;VINT_CORES=6\n";
                var slot = new Slot { Profile = "Auto", Settings = new Dictionary<string,string> { ["Upscaler"] = "XeSS", ["FrameGen"] = mode } };
                var loaded = Preferences.Defaults();
                slot.Apply(loaded, true);
                foreach (var s in new[] { Preferences.Load(text), new Values(loaded), Preferences.Import(text) })
                    Assert(s["Upscaler"] == "FSR" && s["FrameGen"] == "FSR 2x", "Migrate " + mode + " from every source.");
                var plan = new LaunchPlan(store, Preferences.Load(text), Radeon());
                Assert(plan.Resolution == "1440p" && plan.Env["VINT_UPSCALER"] == "fsr" && plan.Env["VINT_FRAME_GENERATOR"] == "fsr"
                    && plan.Env["VINT_CORES"] == "6" && !plan.Env.ContainsKey("VINT_REFLEX") && !plan.Env.ContainsKey("VINT_DLSS_PRESET")
                    && !plan.UseOpti && plan.Game["fsr_version"] == "4.1", "Migrated setup starts with FSR.");
            }
            foreach (var mode in Option.ByKey["FrameGen"].Values.Where(v => v.StartsWith("XeSS")))
            foreach (var upscaler in Option.ByKey["Upscaler"].Values)
            {
                var plan = new LaunchPlan(store, Preferences.Load("FrameGen=" + mode + "\nUpscaler=" + upscaler), Radeon());
                Assert(plan.Env["VINT_UPSCALER"] == "fsr" && plan.Env["VINT_XESS_FG"] == mode.Substring(5, 1)
                    && plan.UseOpti == (plan.Env["VINT_XESS_FG_UNCAPPED"] == "1") && plan.Game["frame_generation"] == "off",
                    mode + " runs with FSR upscaling.");
            }
            var file = Path.Combine(store.Root, "old data", title.Id, "settings.ini");
            Directory.CreateDirectory(Path.GetDirectoryName(file));
            File.WriteAllText(file, "[untested]\r\nupscaler = xess\r\nframe_generator = dlss\r\nheat_haze = off\r\n");
            new GameSettings(Path.Combine(store.Root, "old data"), title).Write(new LaunchPlan(store, Preferences.Defaults(), Radeon()).Game);
            var game = Values.Parse(File.ReadAllText(file));
            Assert(game["upscaler"] == "fsr" && game["frame_generator"] == "fsr" && game["heat_haze"] == "off",
                "Replace removed providers in the game settings.");
            var damaged = Preferences.Load("Resolution=1440p\nWindow=Full\0\0\0\nOther=\0\n");
            Assert(damaged["Resolution"] == "1440p" && damaged["Window"] == "Borderless" && damaged.Serialize().Length > 0,
                "A damaged line cannot block saving.");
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

        static void VerifyPlans(Store store)
        {
            void Add(string name, Values s, Hardware hw)
            {
                var plan = new LaunchPlan(store, s, hw);
                Assert(plan.Env.Keys.All(LaunchPlan.Allowed) && plan.Game["frame_rate"] != "default"
                    && plan.Arguments.StartsWith("--console "), "Valid desktop plan " + name);
            }
            var machines = new[] { Radeon(),
                new Hardware { Gpu="AMD Radeon RX 6700 XT", Vram=12, Ram=16, Threads=12, Width=3840, Height=2160 },
                new Hardware { Gpu="AMD Radeon RX 7600M", Vram=8, Ram=12, Threads=8, Width=1920, Height=1080 },
                new Hardware { Gpu="Intel Arc test", Vram=24, Ram=64, Threads=24, Width=3440, Height=1440 },
                new Hardware { Gpu="AMD Radeon 890M", Vram=8, Ram=24, Threads=16, Width=1920, Height=1200 }
            };
            int sequence = 0;
            foreach (var hw in machines) Add(hw.Generation, Preferences.Defaults(), hw);
            Add("16 GB separate", new Values(Preferences.Defaults()) { ["Extra"] = "VINT_ALIAS_SHARE=0" }, machines[0]);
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
            foreach (var mode in Option.ByKey["FrameGen"].Values)
            {
                var cfg = Preferences.Load("FrameRate=75\nFrameGen=" + mode);
                var plan = new LaunchPlan(store, cfg, machines[0]);
                Assert(plan.Game["frame_rate"] == "75" && plan.Timing().StartsWith("75 FPS"), mode + " uses displayed FPS.");
                Assert(Preferences.Import(Preferences.Export(cfg).Serialize())["FrameRate"] == "75", "Portable cap.");
                if (mode.Contains("3x")) Assert(plan.Timing().Contains("25 rendered + 50 generated"), "3x split.");
            }
            Assert(Preferences.Load("")["FrameRate"] == "60" && Preferences.Load("FrameRate=Profile")["FrameRate"] == "Profile"
                && Preferences.Load("FrameRate=80")["FrameRate"] == "80", "New installs start at 60. Saved caps stay.");
            Assert(Preferences.Load("FrameRate=30 game, 60 shown")["FrameRate"] == "60", "Migrate old display preset.");
            var forced = new LaunchPlan(store, Preferences.Load("FrameRate=90\nFrameGen=FSR 2x\nExtra=VINT_FRAME_RATE=60"), machines[0]);
            Assert(forced.Timing().Contains("60 FPS · 30 rendered + 30 generated")
                && forced.Timing().Contains((1000.0 / 60).ToString("0.00") + " ms")
                && forced.Game["frame_rate"] == "90", "Preview effective cap without replacing the preference.");
            var free = new LaunchPlan(store, Preferences.Load("FrameRate=0\nFrameGen=XeSS 4x"), machines[0]);
            Assert(free.Game["frame_rate"] == "0" && free.Timing() == "Uncapped", "Uncapped with generation.");
            var customRate = Preferences.Load("FrameRate=143\nFrameGen=XeSS 4x");
            var slot = Slot.From(customRate, true);
            var restored = Preferences.Defaults();
            slot.Apply(restored, true);
            Assert(restored["FrameRate"] == "143" && new LaunchPlan(store, restored, machines[0]).Timing()
                .Contains((143 / 4.0).ToString("0.##") + " rendered"), "Fractional 4x survives slot load.");
            var advanced = new LaunchPlan(store, Preferences.Load("Extra=VINT_PICK_DELTAS=1;VINT_WAIT_SPIN_STARTUP_ONLY=1;VINT_UPLOAD_SPANS=1"), machines[0]);
            Assert(advanced.Env["VINT_PICK_DELTAS"] == "1" && advanced.Env["VINT_WAIT_SPIN_STARTUP_ONLY"] == "1"
                && advanced.Env["VINT_UPLOAD_SPANS"] == "1", "Recording and upload switches reach Play.");
            var managed = new LaunchPlan(store, Preferences.Load("FrameGen=XeSS 3x (OptiScaler)"), machines[0]);
            var source = Directory.CreateDirectory(Path.Combine(store.Root, "optiscaler")).FullName;
            File.WriteAllText(Path.Combine(source, "OptiScaler.dll"), "inert");
            File.WriteAllText(Path.Combine(source, "OptiScaler.ini"), "[FrameGen]\nEnabled=false\nFGInput=auto\n[XeFG]\nInterpolationCount=auto\n" +
                "[Spoofing]\nDxgi=auto\n[Inputs]\nEnableDlssInputs=auto\n");
            var ini = Path.Combine(store.Bin, "OptiScaler.ini");
            Directory.CreateDirectory(Path.Combine(source, "plugins"));
            File.WriteAllText(Path.Combine(source, @"plugins\MFGUnlocker.asi"), "inert");
            Directory.CreateDirectory(Path.Combine(store.Bin, "xess"));
            foreach (string lib in new[] { "libxess_fg.dll", "libxell.dll" })
                File.WriteAllText(Path.Combine(store.Bin, "xess", lib), "inert");
            OptiScaler.Configure(store, managed);
            Assert(File.ReadAllText(ini).Contains("InterpolationCount=2") && File.ReadAllText(ini).Contains("Dxgi=false")
                && File.ReadAllText(ini).Contains("EnableDlssInputs=false")
                && File.Exists(Path.Combine(store.Bin, @"OptiScaler\plugins\MFGUnlocker.asi")), "Managed XeSS 3x with the unlocker.");
            OptiScaler.Configure(store, new LaunchPlan(store, Preferences.Load("FrameGen=XeSS 4x (OptiScaler)"), machines[0]));
            Assert(File.ReadAllText(ini).Contains("InterpolationCount=3") && File.ReadAllText(ini).Contains("FGInput=xefg"),
                "Switch to XeSS 4x, three generated frames per original.");
            OptiScaler.Configure(store, null);
            Assert(!File.Exists(ini) && !File.Exists(Path.Combine(store.Bin, "winmm.dll")), "Managed files deactivated.");
            File.WriteAllText(ini, "user");
            Fails<IOException>(() => OptiScaler.Configure(store, managed), "OptiScaler collision");
            Assert(File.ReadAllText(ini) == "user", "Player configuration preserved.");
        }
    }
}
