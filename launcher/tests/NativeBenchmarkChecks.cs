using System;
using System.IO;
using System.Linq;

namespace Vint.Launcher.Tests
{
    static partial class FullRendererChecks
    {
        const string ReportName = "enginehook-benchmark-20261231-113021.txt";

        static int BenchmarkFixture(string home, string[] args)
        {
            if (args.Length != 3 || args[2] != "--progress-json" ||
                Environment.GetEnvironmentVariable("VINT_EXPOSURE") != "+0.5" ||
                Environment.GetEnvironmentVariable("VINT_THEME_BG") != "#161619" ||
                Environment.GetEnvironmentVariable("VINT_THEME_ACCENT") != "#ED1C24" ||
                Environment.GetEnvironmentVariable("VINT_FSR_FG_VERSION") != "3.1" ||
                Environment.GetEnvironmentVariable("VINT_THEME") != null ||
                Environment.GetEnvironmentVariable("VINT_DATA_DIR") != null ||
                Environment.GetEnvironmentVariable("VINT_OWNED_ADDONS") != null ||
                Environment.GetEnvironmentVariable("VINT_DS_HAPTICS") != null ||
                Environment.GetEnvironmentVariable("VINT_DS_TRIGGER_STRENGTH") != null ||
                Environment.GetEnvironmentVariable("VINT_HAPTICS_GAIN_DB") != null ||
                Environment.GetEnvironmentVariable("ENGINEHOOK_PROMPTS") != null ||
                Environment.GetEnvironmentVariable("ENGINEHOOK_MNK") != null ||
                Environment.GetEnvironmentVariable("ENGINEHOOK_CONTROLS") != null) return 21;
            Console.WriteLine("{\"type\":\"started\",\"stage\":\"flight\"}");
            Console.WriteLine("{\"type\":\"progress\",\"stage\":\"flight\",\"done\":17,\"total\":60}");
            if (File.Exists(Path.Combine(home, "stop-flight")))
            {
                var command = Console.In.ReadLineAsync();
                if (!command.Wait(5000) || command.Result != "stop") return 22;
                Console.WriteLine("{\"type\":\"stopped\"}");
                return 0;
            }
            var results = Directory.CreateDirectory(Path.Combine(home, "benchmark", "results"));
            File.WriteAllText(Path.Combine(results.FullName, ReportName),
                "EngineHook benchmark, route 1, EngineHook test\nNot valid: paused\nAverage 40 fps\n");
            Console.WriteLine("{\"type\":\"result\",\"log\":\"" + ReportName + "\"}");
            return 0;
        }

        sealed class StopFlight : IProgress<FullRendererStatus>
        {
            readonly FullRenderer renderer;
            internal StopFlight(FullRenderer renderer) => this.renderer = renderer;
            public void Report(FullRendererStatus state)
            {
                if (state.Stage == "flight" && state.Done == 17 && state.Total == 60) renderer.Stop();
            }
        }

        static void VerifyCityBenchmark(FullRenderer renderer, Values settings, Hardware hw, string home, string backups, string story)
        {
            var flight = new Values(settings) {
                ["D_exposure"] = "+0.5", ["Theme"] = "Red", ["DsHaptics"] = "On", ["DsStrength"] = "Weak",
                ["Ultimate"] = "Off", ["VintageViceCity"] = "On",
                ["Extra"] = "VINT_DATA_DIR=custom data;VINT_DS_HAPTICS=1;VINT_HAPTICS_GAIN_DB=-4;" +
                    "VINT_DS_TRIGGER_STRENGTH=45;VINT_FSR_FG_VERSION=3.1;VINT_OWNED_ADDONS=0",
                ["ModMenu"] = "On", ["FullRendererCustomMods"] = "On", ["DirectDataMods"] = "On"
            };
            var setup = FullRenderer.Child("vint-native.exe", "status", "private", null, flight).EnvironmentVariables;
            Check(setup["VINT_EXPOSURE"] == null && setup["VINT_FSR_FG_VERSION"] == null &&
                setup["ENGINEHOOK_CONTROLS"] == null && setup["VINT_OWNED_ADDONS"] == null,
                "the status check preceding a benchmark gets no run settings");
            var overlap = new Values(flight) { ["Extra"] = @"VINT_DATA_DIR=native-data\benchmark\run" };
            Refuses(() => renderer.Benchmark(overlap, hw, null).GetAwaiter().GetResult());
            Refuses(() => FullRenderer.CheckCompletion("benchmark", 0, new FullRendererStatus { Type = "started" }));
            Refuses(() => renderer.BenchmarkFile(@"..\" + ReportName));
            Refuses(() => renderer.BenchmarkFile("enginehook-benchmark-20261231-113021.exe"));
            string[] original = Directory.GetFiles(backups).OrderBy(f => f).ToArray();
            string player = File.ReadAllText(Path.Combine(story, "0"));
            var result = renderer.Benchmark(flight, hw, null).GetAwaiter().GetResult();
            Check(result.Type == "result" && result.Log == ReportName && result.Message.StartsWith("Not valid: paused"),
                "the current benchmark report preserves an invalidation reason");
            File.WriteAllText(Path.Combine(home, "stop-flight"), "");
            var stopped = renderer.Benchmark(flight, hw, new StopFlight(renderer)).GetAwaiter().GetResult();
            Check(stopped.Type == "stopped" && stopped.Log == "", "Stop after game start never reuses the last report");
            Check(original.SequenceEqual(Directory.GetFiles(backups).OrderBy(f => f)) &&
                player == File.ReadAllText(Path.Combine(story, "0")), "the benchmark leaves connected saves and backups alone");

            string logs = Directory.CreateDirectory(Path.Combine(home, "logs")).FullName;
            foreach (var name in new[] { "enginehook-frames-20261231-120000.csv", "enginehook-frames-20261231-120001.csv",
                "enginehook-frames-bad.csv", "other.csv" }) File.WriteAllText(Path.Combine(logs, name), "");
            Check(FullRenderer.FrameLogs(logs).SequenceEqual(new[] { "enginehook-frames-20261231-120001.csv", "enginehook-frames-20261231-120000.csv" }),
                "list only the native frame logs, newest first");
            Check(FullRenderer.FrameLogHelp("").Contains("F6") && FullRenderer.FrameLogHelp("f12").Contains("F12") &&
                FullRenderer.FrameLogHelp("off").Contains("Recording is off"), "show the active frame log key");
        }
    }
}
