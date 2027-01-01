using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Web.Script.Serialization;

namespace Vint.Launcher.Tests
{
    static partial class FullRendererChecks
    {
        static void Check(bool condition, string name)
        {
            if (!condition) throw new InvalidOperationException("Full renderer: " + name);
        }

        static void Refuses(Action operation)
        {
            try { operation(); }
            catch (IOException) { return; }
            throw new InvalidOperationException("Expected renderer refusal.");
        }

        // A real redirected child exercises .NET pipe handling and the boundary
        // between the temporary profile and the destination. No native SDK needed.
        const string Profile = @"7952987A\saves\0009000000000001\00000000-0000-0000-0000-00007952987a";
        const string Story = "SARC0001~1234567890abcdef";

        internal static int ImportFixture(string[] args)
        {
            string home = Environment.GetEnvironmentVariable("ENGINEHOOK_HOME");
            if (args.Length != 4 || args[3] != "SARC0001" || home == null ||
                Path.GetFileName(Path.GetDirectoryName(home)) != "7952987A" ||
                Path.Combine(home, "input") != args[2]) return 1;
            string source = Path.Combine(args[2], Story, "v3", "0");
            if (!File.Exists(source) || File.ReadAllText(source) != "story") return 2;
            var slot = Directory.CreateDirectory(Path.Combine(home, "saves", Profile, Story, "v1"));
            File.Copy(source, Path.Combine(slot.FullName, "0"));
            Console.Error.WriteLine("Fixture import complete.");
            return 0;
        }

        internal static int StatusFixture(string[] args)
        {
            string home = Environment.GetEnvironmentVariable("ENGINEHOOK_HOME");
            if (home == null || Path.GetFileName(home) != "native-data" || !File.Exists(args[1])) return 2;
            if (args[0] == "status" && IsQuietFixture(home)) return QuietFixture(args, home);
            if (Environment.GetEnvironmentVariable("ENGINEHOOK_CACHE_DIR") != Path.Combine(Path.GetDirectoryName(home), "resumable") ||
                Environment.GetEnvironmentVariable("ENGINEHOOK_GAME_DIR") != Path.GetDirectoryName(args[1])) return 14;
            string partial = Path.Combine(home, "partial"), complete = Path.Combine(home, "complete");
            if (args[0] == "benchmark") return BenchmarkFixture(home, args);
            if (args[0] == "play")
            {
                if (Environment.GetEnvironmentVariable("VINT_OWNED_ADDONS") != "vintage") return 15;
                if (Environment.GetEnvironmentVariable("ENGINEHOOK_CONTROLS") != "gamepad" ||
                    Environment.GetEnvironmentVariable("ENGINEHOOK_MNK") != "0" ||
                    Environment.GetEnvironmentVariable("ENGINEHOOK_PROMPTS") != "auto") return 13;
                int offset = Array.IndexOf(args, "--vint-saves");
                if (offset < 3 || offset + 1 >= args.Length) return 10;
                string root = args[offset + 1];
                string profile = Path.Combine(root, Profile.Substring(@"7952987A\saves\".Length));
                foreach (var slot in new[] { Story, "Player~333dc56ddffd8ea0", "SettingsProfileSettings~0b4e25fca06268d0" })
                    if (File.ReadAllText(Path.Combine(profile, slot, "v3", "0")) != slot) return 11;
                if (!Directory.EnumerateFiles(Path.Combine(Path.GetDirectoryName(root), "auto-backups"), "*.zip").Any()) return 12;
                File.WriteAllText(Path.Combine(profile, Story, "v3", "0"), "saved in full renderer");
                Console.WriteLine("{\"type\":\"started\",\"pid\":1}");
                return 0;
            }
            if (args[0] == "check-game-files")
            {
                Console.WriteLine("{\"type\":\"verified\",\"message\":\"Checked game files\"}");
                return 0;
            }
            if (args[0] == "status")
            {
                Console.WriteLine(File.Exists(complete)
                    ? "{\"type\":\"status\",\"ready\":true}"
                    : "{\"type\":\"status\",\"ready\":false,\"remaining_bytes\":1}");
                return 0;
            }
            if (args[0] != "prewarm") return 3;
            if (File.Exists(partial))
            {
                File.WriteAllText(complete, "");
                Console.WriteLine("{\"type\":\"ready\",\"ready\":true}");
                return 0;
            }
            Console.WriteLine("{\"type\":\"progress\",\"done\":1,\"total\":3}");
            var input = Console.In.ReadLineAsync();
            if (!input.Wait(5000) || input.Result != "stop") return 4;
            File.WriteAllText(partial, "");
            Console.WriteLine("{\"type\":\"stopped\"}");
            return 0;
        }

        sealed class StopOnProgress : IProgress<FullRendererStatus>
        {
            readonly FullRenderer renderer;
            internal StopOnProgress(FullRenderer renderer) => this.renderer = renderer;
            public void Report(FullRendererStatus state)
            {
                if (state.Type == "progress" && state.Done == 1 && state.Total == 3 && state.UsedBytes > 0)
                    renderer.Stop();
            }
        }

        static void VerifyTransfer(Values s, Store store, FullRenderer native, Hardware hw)
        {
            try { FullRenderer.CheckProcessor(); } catch (IOException) { return; }
            string programs = Directory.CreateDirectory(Path.Combine(store.Bin, "native")).FullName;
            File.Copy(typeof(Program).Assembly.Location, Path.Combine(programs, "vint-native.exe"));
            string folder = Path.Combine(store.Root, "resumable");
            var resume = new FullRenderer(store, folder);
            var pieces = Directory.CreateDirectory(Path.Combine(folder, "enginehook", "pieces")).FullName;
            File.WriteAllText(Path.Combine(pieces, "cache.toml"),
                "image_hash = \"\"\nproducer = \"enginehook-rpf9-pieces\"\nproducer_version = \"rpf9-pieces-2\"\n");
            File.WriteAllText(Path.Combine(pieces, "store.tmp"), "partial");
            // The optional integrity check must not run the normal settings,
            // logging, backup or conversion path, even when no setup exists.
            string[] Files() => Directory.GetFiles(store.Root, "*", SearchOption.AllDirectories)
                .Select(path => path + "|" + File.GetLastWriteTimeUtc(path).Ticks).OrderBy(x => x).ToArray();
            var beforeCheck = Files();
            var verified = resume.VerifyFiles(s, hw, null).GetAwaiter().GetResult();
            Check(verified.Type == "verified" && resume.LogPath == null && beforeCheck.SequenceEqual(Files()),
                "checking game files creates or updates no launcher files");
            var stopped = resume.Prepare(s, hw, new StopOnProgress(resume)).GetAwaiter().GetResult();
            Check(stopped.Type == "stopped" && !stopped.Ready, "request stop via standard input");
            var ready = resume.Prepare(s, hw, null).GetAwaiter().GetResult();
            Check(ready.Type == "status" && ready.Ready, "verify stores again after resuming");
            // Losing the prepared store after the launcher has shown Play must
            // fail at the foreground status check, before the fake game child.
            resume.RememberAsync(s, hw, ready).GetAwaiter().GetResult();
            string complete = Path.Combine(store.Root, "native-data", "complete");
            File.Delete(complete);
            Check(resume.RecallAsync(s, hw).GetAwaiter().GetResult().State?.Ready == true, "receipt alone cannot see removed cache");
            Refuses(() => System.Threading.Tasks.Task.Run(() => resume.Play(s, hw)).GetAwaiter().GetResult());
            Check(resume.LastCheck?.Ready == false, "Play performs a fresh check and exposes the setup reason");
            resume.RememberAsync(s, hw, resume.LastCheck).GetAwaiter().GetResult();
            Check(resume.RecallAsync(s, hw).GetAwaiter().GetResult().State == null, "failed preflight removes stale receipt");
            File.WriteAllText(complete, "");
            string shared = Path.Combine(store.Data, Profile);
            string oldRoot = Path.Combine(store.Root, "native-data", "saves", Profile);
            string input = Directory.CreateDirectory(Path.Combine(oldRoot, Story, "v3")).FullName;
            foreach (string slot in new[] { Story, "Player~333dc56ddffd8ea0", "SettingsProfileSettings~0b4e25fca06268d0" })
            {
                string path = Directory.CreateDirectory(Path.Combine(shared, slot, "v3")).FullName;
                foreach (string name in new[] { "manifest", "0", "1" })
                    File.WriteAllText(Path.Combine(path, name), slot);
            }
            string dest = Path.Combine(shared, Story, "v3");
            foreach (string name in new[] { "manifest", "0", "1" })
                File.Copy(Path.Combine(dest, name), Path.Combine(input, name));
            File.WriteAllText(Path.Combine(input, "check"), "sidecar");
            Check(!native.HasLegacyProgress(s), "a duplicate .5 import without player data needs no migration");
            using (Runtime.LockSaves(Path.Combine(store.Data, "7952987A")))
                Refuses(() => native.PrepareSharedSaves(s));
            Check(!native.ReviewedLegacy(s), "a conflicting writer prevents setup");
            var clean = new Values(s) { ["ModMenu"] = "Off", ["Intro"] = "Skip",
                ["Ultimate"] = "Off", ["VintageViceCity"] = "On",
                ["Controls"] = "Controller only", ["Prompts"] = "Auto" };
            Check(System.Threading.Tasks.Task.Run(() => resume.Play(clean, hw)).GetAwaiter().GetResult() == 0 && native.ReviewedLegacy(s),
                "the child sees story, Player and setup data, after the backup");
            Check(File.ReadAllText(Path.Combine(dest, "0")) == "saved in full renderer" &&
                File.ReadAllText(Path.Combine(input, "0")) == Story && native.HasLegacyProgress(s),
                "native writes appear immediately in VINT and never change the old import");
            var alternate = new Values(s) { ["Extra"] = "VINT_DATA_DIR=custom data" };
            Check(native.PrepareSharedSaves(alternate) ==
                Path.Combine(store.Root, "custom data", "7952987A", "saves"),
                "saves honor the data override");
            string version = Path.Combine(Path.GetDirectoryName(dest), "v4", "0");
            Refuses(() => native.RecoverLegacySaves(s).GetAwaiter().GetResult());
            Check(!File.Exists(version), "invalid legacy slot refused before destination changes");
            File.WriteAllText(Path.Combine(input, "0"), "story");
            native.RecoverLegacySaves(s).GetAwaiter().GetResult();
            Check(File.ReadAllText(version) == "story" && File.ReadAllText(Path.Combine(dest, "0")) == "saved in full renderer" &&
                File.ReadAllText(Path.Combine(input, "0")) == "story", "explicit recovery preserves both originals");
            var backups = Path.Combine(store.Data, "7952987A", "auto-backups");
            Check(Directory.GetFiles(backups, "*.zip").Length == 2, "backup before play and recovery only");

            // The status fixture requires the selected roots even after a
            // different launcher window has changed the shared TOML paths.
            string home = Path.Combine(store.Root, "native-data");
            var direct = new Values(s) { ["ConversionMode"] = "Direct", ["FullRendererFolder"] = folder };
            VerifyCityBenchmark(resume, direct, hw, home, backups, dest);
            string source = Directory.CreateDirectory(Path.Combine(folder, "enginehook", "direct")).FullName;
            File.WriteAllText(Path.Combine(source, "cache.toml"), "image_hash = \"\"\nproducer = \"vint-direct\"\nproducer_version = \"direct-facts-1\"\n");
            string stamp = Path.Combine(source, "complete.stamp");
            File.WriteAllText(stamp, "played");
            resume.RememberStart(resume.StartMarker());
            long expected = resume.OfferedLegacyBytes();
            Check(expected > 0, "recognized old files in the confirmed session folder");
            File.WriteAllText(Path.Combine(home, "enginehook.toml"), "[paths]\ngame_dir = 'other'\ncache_dir = 'another'");
            File.WriteAllText(Path.Combine(home, "enginehook-settings.ini"), "storage_mode = direct\n");
            Refuses(() => resume.RemoveLegacy(direct, expected + 1).GetAwaiter().GetResult());
            Check(resume.OfferedLegacyBytes() == expected, "an unconfirmed size touches neither store");
            resume.RemoveLegacy(direct, expected).GetAwaiter().GetResult();
            Check(!File.Exists(Path.Combine(pieces, "store.tmp")) && File.Exists(stamp), "cleanup rechecks the selected roots and preserves Direct");
        }

        internal static void CheckDisplayAndMenus(string scratch)
        {
            var parallel = Preferences.Load("TextureReaders=4");
            Check(FullRenderer.NativeOptions(Preferences.Load(parallel.Serialize()), new Hardware())["texture_readers"] == "4" &&
                !Preferences.Export(parallel).ContainsKey("TextureReaders") && Preferences.Load("TextureReaders=32")["TextureReaders"] == "1" &&
                FullRenderer.NativeOptions(Preferences.Defaults(), new Hardware())["texture_readers"] == "1", "bounded local texture read concurrency");
            var compact = Preferences.Load("ConversionMode=Selective");
            Check(Preferences.Load(compact.Serialize())["ConversionMode"] == "Selective" &&
                Preferences.Load("ConversionMode=unknown")["ConversionMode"] == "Direct", "conversion policy persistence");
            Check(FullRenderer.NativeOptions(compact, new Hardware())["storage_mode"] == "selective" &&
                FullRenderer.NativeOptions(Preferences.Defaults(), new Hardware())["storage_mode"] == "direct", "conversion policy bridge");
            // VINT, 2026-12-31. Neither an F10 save nor a stale conversion key can override the launcher.
            var sourceMode = Preferences.Load("ConversionMode=Direct");
            var directOptions = FullRenderer.NativeOptions(sourceMode, new Hardware());
            string directIni = FullRenderer.MergeSettings("storage_mode = selective\ncompact_cache = off\n", "", directOptions);
            string fullIni = FullRenderer.MergeSettings(directIni, "", FullRenderer.NativeOptions(Preferences.Load("ConversionMode=Full"), new Hardware()));
            Check(directIni.Contains("storage_mode = direct") && !directIni.Contains("storage_mode = selective") &&
                !directIni.Contains("compact_cache") && !fullIni.Contains("storage_mode = direct") &&
                fullIni.Contains("storage_mode = full"), "storage selection always wins");
            FullRenderer.CheckCompletion("check-game-files", 0, new FullRendererStatus { Type = "verified" });
            Refuses(() => FullRenderer.CheckCompletion("check-game-files", 0, new FullRendererStatus { Type = "ready", Ready = true }));
            var estimate = new FullRendererStatus { Type = "status" };
            estimate.CheckSpace(150L << 30, 0, true);
            Check(estimate.CanPrepare && estimate.RemainingBytes == 150L << 30, "selective fresh capacity");
            estimate.CheckSpace(150L << 30, 0, false);
            Check(!estimate.CanPrepare && estimate.RemainingBytes == 190L << 30, "full capacity after mode change");

            var sample = new FullRendererStatus { Stage = "textures", Done = 142840, Total = 357115,
                Message = "private input text", StageIndex = 2, StageCount = 4 };
            var view = new PreparationDisplay();
            string reports = Path.Combine(scratch, "display-errors-" + Guid.NewGuid().ToString("N"));
            void BrokenView() => throw new NullReferenceException("private exception message");
            view.Update(sample, BrokenView, reports);
            view.Update(sample, BrokenView, reports);
            bool painted = false;
            view.Update(sample, () => painted = true, reports);
            var trace = File.ReadAllText(Directory.GetFiles(reports, "launcher-error-*.log").Single());
            Check(painted && trace.Contains("NullReferenceException") && trace.Contains("PreparationDisplay.Update") &&
                trace.Contains("142840/357115") && !trace.Contains("private") && !trace.Contains(scratch),
                "a failed progress paint logs once without private values and the next update still works");
            Refuses(() => view.Update(sample, () => throw new IOException("real transfer failure"), reports));

            var s = Preferences.Defaults();
            Check(FullRenderer.MenuArguments("off") == " --no-mods", "ordinary native play has all mods off");
            foreach (var menu in new[] { "menu", "kerosene", "both" })
                Check(FullRenderer.MenuArguments(menu) == " --vint-vise " + menu, "request only reviewed native menus");
            Refuses(() => FullRenderer.MenuArguments("menu --anything"));
            Refuses(() => FullRenderer.MenuArguments("custom-../bad"));
            var selection = "custom-" + new string('f', 64);
            Check(FullRenderer.MenuArguments(selection) == " --vint-vise " + selection, "explicit custom selection");
            Check(s["FullRendererCustomMods"] == "Off", "custom native code is opt-in");
            var gates = new Values(s) { ["FullRendererCustomMods"] = "On", ["ModMenu"] = "Off" };
            Check(FullRenderer.NativeMenuArguments(gates, _ => throw new InvalidOperationException("Unexpected staging")) ==
                " --no-mods", "loader off bypasses staging even when custom files were previously allowed");
            gates["ModMenu"] = "On";
            string Stage(bool custom) => custom ? selection : "menu";
            Check(FullRenderer.NativeMenuArguments(gates, Stage) == " --vint-vise " + selection, "custom digest on Play");
            gates["FullRendererCustomMods"] = "Off";
            Check(FullRenderer.NativeMenuArguments(gates, Stage) == " --vint-vise menu", "opt-out retains bundled menus");
        }

        static void CheckContent(Store store, Hardware hw)
        {
            const string key = "VINT_OWNED_ADDONS";
            var defaults = Preferences.Defaults();
            Check(defaults["Ultimate"] == "On" && defaults["VintageViceCity"] == "On", "both packs by default");
            foreach (var old in new[] { "On", "Off" })
            {
                var text = "Ultimate=" + old;
                var restored = new Values { ["VintageViceCity"] = old == "On" ? "Off" : "On" };
                new Slot { Settings = Values.Parse(text) }.Apply(restored, true);
                foreach (var migrated in new[] { Preferences.Load(text), Preferences.Import(text), restored })
                    Check(migrated["Ultimate"] == old && migrated["VintageViceCity"] == old, "combined choice " + old);
            }
            Check(!Preferences.Import("FrameRate=60").ContainsKey("VintageViceCity"), "unrelated imports preserve content");
            foreach (var (ultimate, vintage, expected) in new[] {
                ("On", "On", (string)null), ("On", "Off", "ultimate"), ("Off", "On", "vintage"), ("Off", "Off", "0") })
            {
                var settings = new Values(defaults) { ["Ultimate"] = ultimate, ["VintageViceCity"] = vintage };
                var slot = new Values();
                Slot.From(settings, false).Apply(slot, false);
                foreach (var saved in new[] { Preferences.Load(settings.Serialize()), Preferences.Import(Preferences.Export(settings).Serialize()), slot })
                    Check(saved["Ultimate"] == ultimate && saved["VintageViceCity"] == vintage, "independent content settings survive saves");
                var play = FullRenderer.Child("vint-native.exe", "play", "private", null, settings).EnvironmentVariables;
                Check(play[key] == expected && FullRenderer.Unsupported(settings, hw).Length == 0,
                    "content choice reaches Play for " + ultimate + "/" + vintage);
            }
            defaults["Extra"] = "vint_owned_addons=0;VINT_LOG=debug";
            var child = FullRenderer.Child("vint-native.exe", "play", "private", null, defaults).EnvironmentVariables;
            Check(child[key] == "0" && child["VINT_LOG"] == null, "only the explicit content override reaches native Play");
        }

        internal static void Run(string scratch)
        {
            CheckSavedSetups();
            CheckDisplayAndMenus(scratch);
            var root = Path.Combine(scratch, "n");
            var store = new Store(Path.Combine(root, "p"));
            var game = Path.Combine(root, "game");
            Directory.CreateDirectory(game);
            File.WriteAllText(Path.Combine(game, "MicrosoftGame.Config"),
                "<Game><Executable Name='game.exe'/><TitleId>7952987A</TitleId></Game>");
            File.WriteAllText(Path.Combine(game, "game.exe"), "fixture only");
            var s = Preferences.Defaults();
            s["GameDir"] = game;
            var hw = new Hardware { Gpu = "AMD", Height = 1440, Ram = 32, Vram = 16 };
            CheckReadiness(root, game, hw);
            CheckNativeControls(hw);
            CheckContent(store, hw);
            var title = Title.Read(game);
            // New complete and standard-only packages exercise the real loader.
            var fresh = new Store(Path.Combine(root, "fresh"));
            Check(fresh.Load()["ConversionMode"] == "Direct" && !FullRenderer.Enabled(fresh), "an incomplete package still selects Direct");
            var bin = Directory.CreateDirectory(Path.Combine(fresh.Bin, "native"));
            File.WriteAllText(Path.Combine(bin.FullName, "vint-native.exe"), "offline package fixture");
            var first = fresh.Load();
            Check(FullRenderer.Enabled(fresh) && first["ConversionMode"] == "Direct" &&
                FullRenderer.NativeOptions(first, hw)["storage_mode"] == "direct" && !File.Exists(fresh.Ini)
                && !Directory.Exists(FullRenderer.DefaultFolder(fresh)), "fresh full package selects Direct without preparing");
            foreach (string mode in new[] { "Direct", "Full", "Selective" })
            {
                fresh.Save(new Values(first) { ["ConversionMode"] = mode });
                var loaded = fresh.Load();
                Check(loaded["ConversionMode"] == mode, "preserve the saved mode");
            }
            var menus = new Values(s) { ["ModMenu"] = "On" };
            Check(!FullRenderer.Unsupported(menus, hw).Any(x => x.Contains("VISE")), "the VISE menu works");
            var options = FullRenderer.NativeOptions(s, hw);
            Check(options["vint_profile"] == "ps5-pro" && options["render_scale"] == "59" &&
                options["fix_weather"] == "off" && options["hdr"] == "off", "initial full renderer profile");
            s["UpscaleQuality"] = "Quality";
            s["Overlay"] = "Expanded";
            var wanted = FullRenderer.NativeOptions(s, hw);
            var custom = new Values(s) { ["D_exposure"] = "+0.5", ["RayRegeneration"] = "On", ["RayRaw"] = "Off" };
            var skipped = FullRenderer.Unsupported(custom, hw);
            Check(!skipped.Any(x => x.Contains("Exposure") || x.Contains("Beer")) &&
                FullRenderer.Child("vint-native.exe", "play", "private", null, custom).EnvironmentVariables["VINT_EXPOSURE"] == "+0.5",
                "exposure reaches Direct in stops");
            foreach (string theme in Option.ByKey["Theme"].Values)
            {
                var selected = new Values(s) { ["Theme"] = theme };
                var play = FullRenderer.Child("vint-native.exe", "play", "private", null, selected).EnvironmentVariables;
                var colours = new Values();
                if (theme != "Purple") LaunchPlan.ApplyPalette(colours, theme);
                Check(play["VINT_EXPOSURE"] == null && (play["VINT_THEME_BG"] ?? "") == colours["VINT_THEME_BG"] &&
                    (play["VINT_THEME_ACCENT"] ?? "") == colours["VINT_THEME_ACCENT"] &&
                    FullRenderer.Unsupported(selected, hw).Length == FullRenderer.Unsupported(s, hw).Length,
                    "Direct palette and absent neutral exposure " + theme);
            }
            {
                const string group = "D_volumetrics_quality", lighting = "title.volumetrics_lighting", march = "title.volumetrics_raymarch";
                var settings = new Values(s) { [group] = "high" };
                var fog = FullRenderer.NativeOptions(settings, hw);
                Check(fog[lighting] == "high" && fog[march] == "high", "legacy fog choice controls both working rows");
                string edited = "console_profile = ps5-pro\ntitle.volumetrics_lighting = low\ntitle.volumetrics_raymarch = high\n";
                var beforeFog = new Values(fog);
                beforeFog.Remove(lighting);
                beforeFog.Remove(march);
                string priorFog = edited.Replace("raymarch = high", "raymarch = ultra");
                var upgradedFog = FullRenderer.Project(settings, hw, priorFog, Encode(beforeFog), out var preserved);
                Check(upgradedFog[group] == "Custom" && preserved[lighting] == "low" && preserved[march] == "ultra",
                    "upgrading an older non-empty snapshot preserves both F10 fog levels over Standard's high level");
                var explicitFog = new Values(settings);
                FullRenderer.RecordEdit(explicitFog, lighting, "medium");
                FullRenderer.Project(explicitFog, hw, priorFog, Encode(beforeFog), out var revised);
                Check(revised[lighting] == "medium" && revised[march] == "ultra",
                    "an explicit fog edit during upgrade only changes the edited row");
                var view = FullRenderer.Project(settings, hw, edited, Encode(fog), out var rows);
                Check(view[group] == "Custom" && rows[lighting] == "low" && rows[march] == "high", "preserve a split F10 fog edit");
                FullRenderer.RecordEdit(settings, group, "high");
                view = FullRenderer.Project(settings, hw, edited, Encode(fog), out rows);
                Check(view[group] == "high" && rows[lighting] == "high" && rows[march] == "high", "reapply a matching launcher choice");
                FullRenderer.RecordEdit(settings, march, "ultra");
                Check(FullRenderer.NativeOptions(settings, hw)[march] == "ultra", "per-field fog edit takes priority");
                FullRenderer.RecordEdit(settings, group, "Profile");
                var resetFog = FullRenderer.NativeOptions(settings, hw);
                Check(!resetFog.ContainsKey(lighting) && !resetFog.ContainsKey(march), "Direct profile masks a standard fog override");
            }
            foreach (string filter in new[] { "Game", "2x", "4x", "8x", "16x" })
            foreach (string bias in new[] { "Off", "Match output", "Full" })
            foreach (string weather in new[] { "Off", "Seasonal", "Varied" })
            {
                var chosen = new Values(s) { ["TextureFilter"] = filter, ["TextureBias"] = bias,
                    ["Weather"] = weather, ["WeatherVariance"] = "Extreme", ["RainFix"] = "On", ["OverlayBlur"] = "On" };
                var mapped = FullRenderer.NativeOptions(chosen, hw);
                Check(mapped["texture_filter"] == filter.TrimEnd('x').ToLowerInvariant() &&
                    mapped["texture_bias"] == (bias == "Match output" ? "match" : bias.ToLowerInvariant()) &&
                    mapped["dynamic_weather"] == weather.ToLowerInvariant() && mapped["weather_variance"] == "extreme" &&
                    mapped["fix_weather"] == "off" && mapped["fix_dry_rain"] == "on" && mapped["overlay_blur"] == "on",
                    "native sampler, independent weather and rain, and blur settings");
                Check(!FullRenderer.Unsupported(chosen, hw).Any(x => x.Contains("filtering") || x.Contains("weather") || x.Contains("blur")),
                    "mapped options stay out of the unsupported list");
            }
            foreach (string pacing in new[] { "Immediate", "Smooth", "Smooth+", "EngineHook" })
            foreach (string masks in new[] { "Off", "Reactive", "Composition", "Both" })
            {
                var chosen = new Values(s) { ["FgScheduler"] = pacing, ["FsrMasks"] = masks, ["Upscaler"] = "FSR" };
                var mapped = FullRenderer.NativeOptions(chosen, hw);
                Check(mapped["frame_pacing"] == pacing.ToLowerInvariant() && mapped["fsr_masks"] == masks.ToLowerInvariant(),
                    "independent pacing and FSR mask modes");
                Check(!FullRenderer.Unsupported(chosen, hw).Any(x => x.Contains("pacing") || x.Contains("masks")),
                    "no spurious warnings with FSR");
                chosen["Upscaler"] = "Game";
                Check(FullRenderer.Unsupported(chosen, hw).Any(x => x.Contains("masks")) == (masks != "Off"),
                    "explain skipped mask selection without FSR");
            }
            var generationChoice = Option.ByKey["FrameGen"];
            Check(generationChoice.Values.Where(v => v.StartsWith("FSR")).SequenceEqual(new[] { "FSR 2x" }) &&
                generationChoice.Caption("FSR 2x") == "FSR 2×", "one automatic FSR generation choice");
            foreach (string legacyGeneration in new[] { "FSR 4 2x", "FSR 3.1 2x" })
            {
                var migratedGeneration = Preferences.Load("FrameGen=" + legacyGeneration);
                var child = FullRenderer.Child("vint-native.exe", "play", "private", null, migratedGeneration);
                Check(FullRenderer.NativeOptions(migratedGeneration, hw)["frame_generation"] == "fsr-2x" &&
                    child.EnvironmentVariables["VINT_FSR_FG_VERSION"] == null,
                    "old generation selection keeps 2× without pinning the provider");
                migratedGeneration["Extra"] = "VINT_FSR_FG_VERSION=3.1";
                child = FullRenderer.Child("vint-native.exe", "play", "private", null, migratedGeneration);
                Check(child.EnvironmentVariables["VINT_FSR_FG_VERSION"] == "3.1" &&
                    FullRenderer.Unsupported(migratedGeneration, hw).Length == 0, "explicit generation provider reaches native Play");
            }
            foreach (string mode in generationChoice.Values)
            {
                var chosen = new Values(s) { ["FrameGen"] = mode, ["Upscaler"] = "Off", ["UpscaleQuality"] = "Quality" };
                var mapped = FullRenderer.NativeOptions(chosen, hw);
                bool supported = mode == "FSR 2x";
                Check(mapped["frame_generation"] == (supported ? "fsr-2x" : "off") &&
                    mapped["upscaler"] == (supported ? "fsr" : "native") && mapped["render_scale"] == (supported ? "100" : "67") &&
                    chosen["Upscaler"] == "Off", "generation requires FSR without modifying regular VINT");
                if (supported)
                {
                    var saved = FullRenderer.MergeSettings("upscaler = rockstar\nfps_cap = 75\n",
                        new JavaScriptSerializer().Serialize(mapped), mapped);
                    Check(saved.Contains("upscaler = fsr") && saved.Contains("fps_cap = 75"), "keep compatible F10 edits while generating");
                }
            }
            var picture = new Values(s) { ["RayRegeneration"] = "On", ["RayScope"] = "All", ["RayRaw"] = "On",
                ["RayResolution"] = "Full", ["RayRough"] = "On", ["D_upscaler_sharpening"] = "0.7",
                ["D_lod_scale"] = "1.5", ["D_small_cull_threshold"] = "0", ["D_directional_shadow_quality"] = "high" };
            var effects = FullRenderer.NativeOptions(picture, hw);
            Check(effects["ray_regeneration"] == "on" && effects["ray_scope"] == "all" && effects["ray_raw"] == "on" &&
                effects["ray_full"] == "on" && effects["ray_rough"] == "on" && effects["fsr_sharpness"] == "70" &&
                effects["title.draw_distance"] == "1.5" && effects["title.small_cull"] == "0" && effects["title.sun_cascades"] == "high",
                "native reflection, FSR and title options");
            picture["RayScope"] = "Water";
            effects = FullRenderer.NativeOptions(picture, hw);
            Check(effects["ray_raw"] == "off" && effects["ray_full"] == "off" && effects["ray_rough"] == "off" &&
                FullRenderer.Unsupported(picture, hw).Any(x => x.Contains("Beer")), "Beer only on opaque reflections");
            picture["Upscaler"] = "Game";
            Check(FullRenderer.NativeOptions(picture, hw)["ray_regeneration"] == "off" &&
                FullRenderer.Unsupported(picture, hw).Any(x => x.Contains("Ray Regeneration requires FSR")),
                "non-FSR paths retain title lighting");
            var alternate = new Values(s) { ["Theme"] = "Slate", ["Language"] = "French", ["UiScale"] = "150%" };
            Check(FullRenderer.Unsupported(alternate, hw).Length == FullRenderer.Unsupported(s, hw).Length + 1 &&
                FullRenderer.NativeOptions(alternate, hw)["interface_language"] == "fr",
                "only the scale needs a warning, and legacy language names reach F10");
            foreach (var (language, tag) in new[] {
                ("English", "en"), ("Deutsch", "de"), ("Français", "fr"), ("Polski", "pl"),
                ("Türkçe", "tr"), ("简体中文", "zh-cn"), ("繁體中文", "zh-tw")
            })
            {
                var selection = new Values(s) { ["Language"] = language };
                var mapped = FullRenderer.NativeOptions(selection, hw);
                Check(mapped["interface_language"] == tag && !mapped.ContainsKey("language"),
                    "select the interface independently of the title language: " + language);
                var shown = FullRenderer.Project(s, hw, "interface_language = " + tag + "\n", Encode(wanted), out _);
                Check(shown["Language"] == language, "native F10 change reaches the language picker: " + language);
            }
            var beforeLanguage = new Values(wanted);
            beforeLanguage.Remove("interface_language");
            var fromMenu = FullRenderer.Project(s, hw, "interface_language = ja\nlanguage = fr\n",
                Encode(beforeLanguage), out var inherited);
            Check(fromMenu["Language"] == "日本語 (F10)" && inherited["interface_language"] == "ja" &&
                inherited["language"] == "fr", "preserve an existing Direct-only F10 choice on upgrade");
            var explicitEnglish = new Values(s) { ["Language"] = "English" };
            FullRenderer.RecordEdit(explicitEnglish, "Language");
            FullRenderer.Project(explicitEnglish, hw, "interface_language = ja\n", Encode(wanted), out var editedLanguage);
            Check(editedLanguage["interface_language"] == "en", "explicit return to English wins over F10");
            Check(wanted["render_scale"] == "67" && wanted["perf_overlay"] == "full", "quality and HUD mapping");
            Check(FullRenderer.NativeOptions(new Values(s) { ["UpscaleQuality"] = "Ultra Quality" }, hw)["render_scale"] == "77",
                "Ultra Quality renders at AMD's 1.3 ratio");
            var hdrMonitor = new Hardware { Gpu = "AMD", Height = 1440, Hdr = true };
            foreach (string mapper in Option.ByKey["HdrMapper"].Values)
            {
                var selected = new Values(s) { ["Hdr"] = "Auto", ["HdrMapper"] = mapper, ["HdrPeak"] = "1000",
                    ["HdrUi"] = "120", ["HdrGame"] = "240", ["FrameGen"] = "FSR 2x" };
                var hdr = FullRenderer.NativeOptions(selected, hdrMonitor);
                Check(hdr["hdr"] == "on" && hdr["hdr_peak"] == "1000" && hdr["hdr_game_white"] == "240" &&
                    hdr["hdr_ui_white"] == "120" && hdr["hdr_tonemap"] == GameLink.ToGame("HdrMapper", mapper) &&
                    hdr["frame_generation"] == "fsr-2x", "HDR and 2x keep every VINT mapper and independent whites");
                Check(FullRenderer.NativeOptions(selected, hw)["hdr"] == "off", "automatic SDR fallback");
                selected["Hdr"] = "Off";
                Check(FullRenderer.NativeOptions(selected, hdrMonitor)["hdr"] == "off", "explicit SDR on HDR monitor");
            }
            Check(wanted["fsr_sharpness"] == "40", "PS5 Pro uses VINT default sharpening");
            var old = "defaults = 2\nconsole_profile = ps5-pro\ntitle.hair = low\nfps_cap = 45\nrender_scale = 59\nspecial = future\n";
            string merged = FullRenderer.MergeSettings(old, new JavaScriptSerializer().Serialize(options), wanted);
            Check(merged.Contains("render_scale = 67") && merged.Contains("title.hair = low") && merged.Contains("fps_cap = 45")
                && merged.Contains("special = future") && !merged.Contains("vint_profile"), "retain F10 settings");
            var prior = new Values(wanted) { ["title.reflections"] = "low" };
            prior.Remove("profile_revision");
            var pinned = new Values(wanted) { ["title.reflections"] = "low" };
            string before = "console_profile = ps5-pro\ntitle.reflections = low\ntitle.particles = medium\ntitle.hair = low\n";
            string Encode(Values v) => new JavaScriptSerializer().Serialize(v);
            string migrated = FullRenderer.MergeSettings(before, Encode(prior), pinned);
            Check(!migrated.Contains("profile_revision") && migrated.Contains("vint_profile = ps5-pro") &&
                migrated.IndexOf("title.reflections = low") < migrated.IndexOf("vint_inherit = ps5-pro") &&
                migrated.IndexOf("vint_inherit = ps5-pro") < migrated.IndexOf("title.hair = low"), "migrate old defaults after pinned choices");
            string again = FullRenderer.MergeSettings(migrated, Encode(pinned), pinned);
            Check(again == migrated, "stable repeated merge before F10 saves");
            string removed = FullRenderer.MergeSettings(before, Encode(pinned), wanted);
            Check(!removed.Contains("title.reflections") && removed.Contains("title.hair = low") && removed.Contains("vint_profile"),
                "removing one override preserves unrelated F10 choices");
            var info = FullRenderer.Child("vint-native.exe", "status", "private", "renderer.toml");
            Check(!info.EnvironmentVariables.Keys.Cast<string>().Any(k => k.StartsWith("VINT_",StringComparison.OrdinalIgnoreCase))
                && info.EnvironmentVariables["ENGINEHOOK_HOME"] == "private" && info.RedirectStandardInput && info.CreateNoWindow,
                "independent child");
            Check(info.EnvironmentVariables["ENGINEHOOK_CONTROLS"] == null &&
                info.EnvironmentVariables["ENGINEHOOK_MNK"] == null && info.EnvironmentVariables["ENGINEHOOK_PROMPTS"] == null,
                "Setup and status have no game input overrides");
            foreach (var mode in Option.ByKey["DsHaptics"].Values)
            {
                var config = new Values(Preferences.Defaults()) { ["DsHaptics"] = mode, ["Extra"] = "VINT_HAPTICS_GAIN_DB=-6" };
                var play = FullRenderer.Child("vint-native.exe", "play", "private", null, config).EnvironmentVariables;
                Check(play["VINT_DS_HAPTICS"] == (mode == "Auto" ? null : mode == "On" ? "1" : "0")
                    && play["VINT_HAPTICS_GAIN_DB"] == "-6" && FullRenderer.Unsupported(config, hw).Length == 0,
                    "USB audio haptics preference and gain " + mode);
            }
            foreach (var strength in Option.ByKey["DsStrength"].Values)
            {
                var input = new Values(Preferences.Defaults()) { ["DsStrength"] = strength };
                var play = FullRenderer.Child("vint-native.exe", "play", "private", null, input).EnvironmentVariables;
                Check(play["VINT_DS_TRIGGER_STRENGTH"] == (strength == "Strong" ? null : strength.ToLowerInvariant())
                    && FullRenderer.Unsupported(input, hw).Length == 0, "DualSense trigger choice " + strength);
                input["Extra"] = "vint_ds_trigger_strength=45";
                Check(FullRenderer.Child("vint-native.exe", "play", "private", null, input).EnvironmentVariables["VINT_DS_TRIGGER_STRENGTH"] == "45"
                    && FullRenderer.Unsupported(input, hw).Length == 0, "explicit trigger strength takes precedence");
            }
            foreach (var (device, mode, mnk) in new[] { ("Controller only", "gamepad", "0"),
                ("Mouse and keyboard", "keyboard", "1"), ("Auto", "auto", "1") })
            foreach (var (icons, layout) in new[] { ("Auto", mode == "keyboard" ? "keys" : "auto"),
                ("Keyboard", "keys"), ("PlayStation", "playstation"), ("Xbox", "xbox") })
            {
                var input = new Values { ["Controls"] = device, ["Prompts"] = icons };
                var play = FullRenderer.Child("vint-native.exe", "play", "private", "renderer.toml", input).EnvironmentVariables;
                Check(play["ENGINEHOOK_CONTROLS"] == mode && play["ENGINEHOOK_MNK"] == mnk && play["ENGINEHOOK_PROMPTS"] == layout,
                    "Full renderer input and pictures are independent for " + device + " and " + icons);
            }
            var status = FullRendererStatus.Read("{\"type\":\"status\",\"ready\":false,\"remaining_bytes\":1024}");
            status.CheckSpace((190L << 30) - 1, 0);
            Check(!status.CanPrepare, "first conversion space");
            status = FullRendererStatus.Read("{\"type\":\"status\",\"ready\":false,\"remaining_bytes\":1024}");
            status.CheckSpace(1024, 1234);
            Check(status.CanPrepare, "resume space");
            var stop = FullRendererStatus.Read("{\"type\":\"stopped\"}");
            FullRenderer.CheckCompletion("prewarm", 0, stop);
            Check(!stop.Ready, "stopped is resumable");
            Refuses(() => FullRenderer.CheckCompletion("prewarm", 0, status));
            Refuses(() => FullRenderer.CheckCompletion("status", 1, FullRendererStatus.Read("{\"type\":\"error\",\"message\":\"unknown title\"}")));
            foreach (string reason in new[] { "gpu-upload-required: check Resizable BAR", "device-binding-tier", "damaged archive" })
            {
                try
                {
                    FullRenderer.CheckCompletion("status", 1, new FullRendererStatus { Type = "error", Message = reason });
                    throw new InvalidOperationException("A failed preflight allowed preparation.");
                }
                catch (IOException e)
                {
                    Check(e.Message == (reason.StartsWith("gpu-upload-required") ? FullRenderer.UploadHelp : reason),
                        "show firmware steps only for the native upload capability refusal");
                }
            }
            Refuses(() => FullRenderer.CheckCompletion("play", 0, null));
            Refuses(() => new FullRenderer(store, Path.Combine(game, "data")).ValidateFolders(s, title));
            Refuses(() => new FullRenderer(store, store.Data).ValidateFolders(s, title));
            s["ConversionMode"] = "Full"; // The deletion tests below target converted stores.
            var folder = FullRenderer.DefaultFolder(store);
            var native = new FullRenderer(store, folder);
            native.ValidateFolders(s, title);
            foreach (var name in new[] { "Direct", "DIRECT-1234567890ABCDEF", "Assets", "PIECES" })
            {
                var parent = Path.Combine(root, "mixed-case", name);
                var dir = Directory.CreateDirectory(Path.Combine(parent, "enginehook", name));
                string unrelated = Path.Combine(dir.FullName, "unrelated.txt");
                File.WriteAllText(unrelated, "keep");
                var mixed = new FullRenderer(store, parent);
                Refuses(() => mixed.Stores(preparing: true, direct: name.StartsWith("direct", StringComparison.OrdinalIgnoreCase)));
                Check(File.Exists(unrelated), "mixed-case names cannot bypass marker checks");
            }
            var assets = Path.Combine(folder, "enginehook", "assets");
            var pieces = Path.Combine(folder, "enginehook", "pieces");
            Directory.CreateDirectory(assets);
            string marker = Path.Combine(assets, "cache.toml");
            string keep = Path.Combine(assets, "unrelated.txt");
            string payload = Path.Combine(assets, "store.data");
            File.WriteAllText(keep, "keep");
            File.WriteAllText(payload, "test");
            Check(native.Stores().Count == 0, "ignore unmarked store");
            Refuses(() => native.Stores(preparing: true));
            Check(File.Exists(keep) && File.Exists(payload), "leave unmarked files alone before preparation");
            File.WriteAllText(marker, "producer = \"other\"");
            Refuses(() => native.Stores());
            File.WriteAllText(marker, "image_hash = \"content-keyed\"\nproducer = \"enginehook-texture-stream\"\nproducer_version = \"texture-units-2\"\n");
            Refuses(() => native.Stores(preparing: true));
            var source = Directory.CreateDirectory(Path.Combine(folder, "enginehook", "direct")).FullName;
            var stampFile = Path.Combine(source, "complete.stamp");
            File.WriteAllText(stampFile, "stamp1");
            File.WriteAllText(Path.Combine(source, "cache.toml"), "image_hash = \"\"\nproducer = \"vint-direct\"\nproducer_version = \"direct-facts-1\"\n");
            Check(native.Stores(preparing: true, direct: true).Count == 2, "Direct ignores unrelated legacy files");
            Directory.CreateDirectory(Path.Combine(store.Root, "native-data"));
            Check(native.OfferedLegacyBytes() == 0, "no offer before first normal Direct exit");
            native.RememberStart(native.StartMarker());
            Check(native.OfferedLegacyBytes() == 0, "no offer when legacy files are unsafe");
            var side = Directory.CreateDirectory(assets + "-1234567890abcdef").FullName;
            File.Copy(marker, Path.Combine(side, "cache.toml"));
            string compacted = Path.Combine(side, "store-2.data"), checkpoint = Path.Combine(side, "store.checkpoint");
            File.WriteAllText(compacted, "data");
            File.WriteAllText(checkpoint, "checkpoint");
            long confirmedBytes = native.Stores().Sum(f => f.Length);
            var outside = Path.Combine(root, "outside");
            Directory.CreateDirectory(outside);
            File.WriteAllText(Path.Combine(outside, "store.data"), "outside");
            using (var link = Process.Start(new ProcessStartInfo("cmd.exe", @"/d /c mklink /J p\native-cache\enginehook\pieces outside")
                { UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = root }))
            {
                link.WaitForExit();
                Check(link.ExitCode == 0, "create fixture junction");
            }
            Refuses(() => native.Remove(s, confirmedBytes).GetAwaiter().GetResult());
            Check(File.Exists(payload) && File.Exists(Path.Combine(outside, "store.data")), "preflight before removing anything");
            string outsideMarker = Path.Combine(Directory.CreateDirectory(Path.Combine(outside, "pipelines")).FullName, "created-pipelines.bin");
            File.WriteAllText(outsideMarker, "list");
            Refuses(() => OldCache.Remove(new[] { Path.Combine(pieces, "pipelines") }, 4));
            Check(File.Exists(outsideMarker), "an ancestor junction cannot redirect old shader cleanup");
            Directory.Delete(pieces);
            string away = Path.Combine(root, "unrelated.txt");
            File.Move(keep, away);
            Check(native.OfferedLegacyBytes() > 0, "recognized legacy stores after Direct success");
            using (File.Open(stampFile, FileMode.Open, FileAccess.Read, FileShare.None))
                Check(native.StartMarker() == null && native.OfferedLegacyBytes() == 0, "a locked stamp suppresses only the optional receipt");
            using (File.Open(native.StartMarker(), FileMode.Open, FileAccess.Read, FileShare.None))
                Check(native.OfferedLegacyBytes() == 0, "a locked receipt suppresses only the optional offer");
            File.WriteAllText(stampFile, "stamp2");
            Check(native.OfferedLegacyBytes() == 0, "a changed Direct stamp needs a new launch");
            File.WriteAllText(stampFile, "stamp1");
            var generation = Directory.CreateDirectory(source + "-1234567890abcdef").FullName;
            File.Copy(Path.Combine(source, "cache.toml"), Path.Combine(generation, "cache.toml"));
            File.WriteAllText(Path.Combine(generation, "complete.stamp"), "other");
            Check(native.StartMarker() == null && native.OfferedLegacyBytes() == 0, "two Direct generations cannot share a play receipt");
            Check(File.Exists(payload) && File.Exists(stampFile), "ambiguous generations preserve both stores");
            File.Move(away, keep);
            File.AppendAllText(payload, "more");
            Refuses(() => native.Remove(s, confirmedBytes).GetAwaiter().GetResult());
            Check(File.Exists(marker) && File.Exists(payload) && File.Exists(compacted), "changed stores require fresh confirmation");
            File.WriteAllText(payload, "test");
            Check(native.Remove(s, confirmedBytes).GetAwaiter().GetResult() == confirmedBytes && File.Exists(keep) && !File.Exists(payload)
                && !File.Exists(marker) && !File.Exists(compacted) && !File.Exists(checkpoint) && File.Exists(Path.Combine(outside, "store.data")), "only marked converted files removed");
            Check(File.Exists(stampFile), "legacy removal must preserve Direct");
            VerifyTransfer(s, store, native, hw);
            Console.WriteLine("Full renderer checks passed.");
        }
    }
}
