using System;
using System.IO;
using System.Linq;
using System.Threading;
using System.Web.Script.Serialization;

namespace Vint.Launcher.Tests
{
    static partial class FullRendererChecks
    {
        static bool IsQuietFixture(string home) =>
            Path.GetFileName(Path.GetDirectoryName(home)).StartsWith("quiet-", StringComparison.Ordinal);

        static int QuietFixture(string[] args, string home)
        {
            string root = Path.GetDirectoryName(home);
            if (Environment.GetEnvironmentVariable("ENGINEHOOK_CACHE_DIR") != Path.Combine(root, "native-cache") ||
                Environment.GetEnvironmentVariable("ENGINEHOOK_GAME_DIR") != Path.GetDirectoryName(args[1]) ||
                Environment.GetEnvironmentVariable("VINT_OWNED_ADDONS") != null) return 41;
            string[] request = File.ReadAllLines(Path.Combine(root, "probe.txt"));
            if (string.Join(" ", args.Skip(3)) != request[0]) return 42;
            switch (request[1])
            {
                case "stall":
                    using (var signal = EventWaitHandle.OpenExisting(@"Local\" + Path.GetFileName(root)))
                        signal.Set();
                    Thread.Sleep(30000);
                    return 43;
                case "busy":
                    Console.WriteLine("{\"type\":\"error\",\"message\":\"Already running\"}");
                    return 44;
                case "broken":
                    Console.WriteLine("{\"type\":\"status\"}");
                    return 0;
                case "wrong-type":
                    Console.WriteLine("{\"type\":\"status\",\"ready\":\"false\"}");
                    return 0;
                case "damaged":
                    Console.WriteLine("{\"type\":\"error\",\"message\":\"Damaged game archive: test\"}");
                    return 45;
                case "unsupported":
                    Console.WriteLine("{\"type\":\"error\",\"message\":\"VINT doesn't support this version of the game\"}");
                    return 46;
                case "gpu":
                    Console.WriteLine("{\"type\":\"error\",\"message\":\"gpu-upload-required\"}");
                    return 47;
                case "ready":
                    Console.WriteLine("{\"type\":\"status\",\"stage\":\"ready\",\"ready\":true}");
                    return 0;
                default:
                    Console.WriteLine("{\"type\":\"status\",\"stage\":\"pieces\",\"ready\":false}");
                    return 0;
            }
        }

        static void CheckReadiness(string root, string game, Hardware hw)
        {
            string id = "quiet-" + Guid.NewGuid().ToString("N");
            var files = new Store(Path.Combine(root, id));
            string bin = Directory.CreateDirectory(Path.Combine(files.Bin, "native")).FullName;
            string exe = Path.Combine(bin, "vint-native.exe");
            File.Copy(typeof(Program).Assembly.Location, exe);
            string record = FullRenderer.ReadinessFile(files);
            string home = Path.Combine(files.Root, "native-data");
            string cache = FullRenderer.DefaultFolder(files);
            var renderer = new FullRenderer(files, cache);
            var settings = new Values(Preferences.Defaults()) { ["GameDir"] = game };
            var ready = new FullRendererStatus { Type = "status", Ready = true, UsedBytes = 721 };
            void Remember(FullRendererStatus state) =>
                renderer.RememberAsync(settings, hw, state).GetAwaiter().GetResult();
            RendererRecall Recall(Values s = null, Hardware machine = null) =>
                renderer.RecallAsync(s ?? settings, machine ?? hw).GetAwaiter().GetResult();
            RendererProbe Probe(Values s = null) =>
                renderer.QuietStatusAsync(s ?? settings, hw, CancellationToken.None).GetAwaiter().GetResult();
            void Response(string result, string flags = "") =>
                File.WriteAllLines(Path.Combine(files.Root, "probe.txt"), new[] { flags, result });
            string[] Inventory() => Directory.GetFileSystemEntries(files.Root, "*", SearchOption.AllDirectories)
                .Where(path => path != record).OrderBy(path => path)
                .Select(path => Directory.Exists(path) ? path : path + ":" + File.GetLastWriteTimeUtc(path).Ticks +
                    ":" + new FileInfo(path).Length).ToArray();

            Check(Recall().State == null, "no readiness record at first launch");
            Response("missing", "--storage-mode direct --effects 1000");
            var before = Inventory();
            var first = Probe();
            Check(first.State?.Ready == false && first.Elapsed > TimeSpan.Zero && !File.Exists(record) &&
                Inventory().SequenceEqual(before), "quiet check with no home or cache creates nothing");
            Check(Probe(new Values(settings) { ["GameDir"] = "" }).State == null, "no check without a title");
            Remember(ready);
            for (int i = 0; i < 5; ++i)
            {
                var reopened = new FullRenderer(new Store(files.Root), cache)
                    .RecallAsync(settings, hw).GetAwaiter().GetResult();
                Check(reopened.State?.Ready == true && reopened.State.Type == "remembered" &&
                    !reopened.State.CanWarm && reopened.State.UsedBytes == 721, "display-only ready after reopen " + i);
            }
            string valid = File.ReadAllText(record);
            foreach (string damaged in new[] { "", "{", "{}", valid.Replace("\"Format\":1", "\"Format\":9") })
            {
                File.WriteAllText(record, damaged);
                var recalled = Recall();
                Check(recalled.State == null && recalled.Reason.Length == 0, "ignore unreadable or future receipts");
            }
            Remember(ready);
            Check(!Directory.EnumerateFiles(files.Data, "*.tmp").Any(), "atomic replacement leaves no temporary file");
            Check(Recall(new Values(settings) { ["FrameRate"] = "90" }).State?.Ready == true,
                "frame cap does not change readiness");
            Check(Recall(new Values(settings) { ["Vignette"] = "On" }).Reason.Contains("effects"), "shader choice changed");
            Check(Recall(new Values(settings) { ["ConversionMode"] = "Selective" }).Reason.Contains("storage"), "mode changed");
            string otherGame = Directory.CreateDirectory(Path.Combine(root, "other-game")).FullName;
            foreach (var file in new[] { "MicrosoftGame.Config", "game.exe" })
                File.Copy(Path.Combine(game, file), Path.Combine(otherGame, file));
            Check(Recall(new Values(settings) { ["GameDir"] = otherGame }).Reason.Contains("game folder"), "game folder changed");
            Check(new FullRenderer(files, cache + "-other").RecallAsync(settings, hw).GetAwaiter().GetResult()
                .Reason.Contains("cache"), "cache folder changed");
            var other = new Hardware { Gpu = hw.Gpu, DriverVersion = "different" };
            Check(Recall(machine: other).Reason.Contains("driver"), "driver changed");
            other.Gpu = "AMD other";
            Check(Recall(machine: other).Reason.Contains("card"), "graphics card changed");
            foreach (string file in new[] { "MicrosoftGame.Config", "game.exe", exe })
            {
                string path = Path.Combine(game, file);
                var original = File.GetLastWriteTimeUtc(path);
                try
                {
                    File.SetLastWriteTimeUtc(path, original.AddMinutes(-1));
                    Check(Recall().Reason.Contains(file == exe ? "VINT" : "game files"), "file timestamp changed " + file);
                }
                finally { File.SetLastWriteTimeUtc(path, original); }
            }
            File.WriteAllText(Path.Combine(bin, "version.txt"), "2027.01.01.1");
            Check(Recall().Reason.Contains("VINT"), "package stamp changed");

            Directory.CreateDirectory(home);
            string ini = Path.Combine(home, "enginehook-settings.ini");
            string previous = Path.Combine(home, "vint-settings.json");
            var wanted = FullRenderer.NativeOptions(settings, hw);
            File.WriteAllText(ini, FullRenderer.MergeSettings("", "", wanted));
            File.WriteAllText(previous, new JavaScriptSerializer().Serialize(wanted));
            Response("ready");
            before = Inventory();
            Check(Probe().State?.Ready == true && Recall().State?.Ready == true && Inventory().SequenceEqual(before),
                "ordinary status confirms readiness without delivering settings or creating logs");
            string current = File.ReadAllText(ini);
            File.WriteAllText(ini, current.Replace("defaults = 2", "").Replace("effect_vignette = off", "effect_vignette = on"));
            Response("ready", "--effects 1100");
            before = Inventory();
            Check(Probe().State?.Ready == true && Inventory().SequenceEqual(before),
                "preview the marked effect choices Play would write even for a legacy unmarked INI");
            File.WriteAllText(ini, current);
            Remember(ready);
            File.WriteAllText(ini, current.Replace("effect_heat_haze = off", "effect_heat_haze = on"));
            Check(Recall().Reason.Contains("effects"), "the F10 effect wins without a later launcher edit");
            File.WriteAllText(ini, current);
            var changed = new Values(settings) { ["ConversionMode"] = "Selective", ["Vignette"] = "On" };
            Response("ready", "--storage-mode selective --effects 1100");
            before = Inventory();
            Check(Probe(changed).State?.Ready == true && Recall(changed).State?.Ready == true &&
                Inventory().SequenceEqual(before) && File.ReadAllText(ini) == current, "unsaved changes are previewed only");

            Remember(ready);
            foreach (string failure in new[] { "busy", "broken", "wrong-type" })
            {
                Response(failure);
                Check(Probe().State == null && Recall().State?.Ready == true, "a failed check keeps the receipt " + failure);
                Refuses(() => renderer.Status(settings, hw).GetAwaiter().GetResult());
            }
            foreach (string failure in new[] { "damaged", "unsupported", "gpu" })
            {
                Response(failure);
                before = Inventory();
                Check(Probe().Problem.Length > 0 && !File.Exists(record) && Inventory().SequenceEqual(before),
                    "a definite rejection invalidates only the receipt " + failure);
                Remember(ready);
            }
            Response("stall");
            using (var signal = new EventWaitHandle(false, EventResetMode.ManualReset, @"Local\" + id))
            using (var stop = new CancellationTokenSource())
            {
                var task = renderer.QuietStatusAsync(settings, hw, stop.Token);
                bool started = signal.WaitOne(5000);
                stop.Cancel();
                bool cancelled = false;
                try { task.GetAwaiter().GetResult(); }
                catch (OperationCanceledException) { cancelled = true; }
                Check(started && cancelled && Recall().State?.Ready == true, "cancel and drain without invalidating");
                Runtime.CheckIdle();
            }
            Response("missing");
            Check(Probe().State?.Ready == false && !File.Exists(record), "a definite negative clears the stale ready receipt");
            Remember(new FullRendererStatus { Type = "stopped", UsedBytes = 321 });
            var resume = Recall();
            Check(resume.Resume && resume.State?.Ready == false && resume.State.Type == "remembered" &&
                resume.State.UsedBytes == 321 &&
                Probe().Resume && Recall().Resume, "stopped preparation is resumable after a check and a restart");
            Remember(new FullRendererStatus { Type = "status", Ready = false, UsedBytes = 451 });
            Check(Recall().Resume && Recall().State?.UsedBytes == 451, "a manual check preserves matching stopped progress");
            Remember(ready);
            Remember(new FullRendererStatus { Type = "status", Ready = false });
            Check(!File.Exists(record), "a manual negative clears a previously ready receipt");
            Remember(ready);
            FullRenderer.ForgetAsync(files).GetAwaiter().GetResult();
            Check(!File.Exists(record), "explicit removal forgets the prior state");
        }
    }
}
