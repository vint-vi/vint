using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;
using System.Threading.Tasks;

namespace Vint.Launcher
{
    internal sealed partial class FullRenderer
    {
        // The runner owns this scratch tree and clears its previous run.
        // Never let a shared data override or a junction lead it to a profile.
        void CheckBenchmarkFolders(Values settings)
        {
            string root = Path.Combine(home, "benchmark");
            var overrides = new Values();
            LaunchPlan.ApplyOverrides(overrides, settings["Extra"]);
            if (overrides["VINT_DATA_DIR"].Length != 0)
            {
                string data = Path.GetFullPath(Path.Combine(store.Root, overrides["VINT_DATA_DIR"]));
                if (Includes(root, data) || Includes(data, root))
                    throw new IOException("Keep the benchmark folder separate from VINT_DATA_DIR.");
            }
            Plain(Path.Combine(root, "run", "logs"));
            Plain(Path.Combine(root, "results"));
        }

        // Only display the report identified by the current supervisor. An
        // older report can still be present after a failed or stopped flight.
        internal string BenchmarkFile(string name)
        {
            if (!Regex.IsMatch(name ?? "", @"\Aenginehook-benchmark-[0-9]{8}-[0-9]{6}\.txt\z"))
                throw new IOException("The benchmark did not return a valid report name.");
            string path = Path.Combine(home, "benchmark", "results", name);
            Plain(path);
            if (!File.Exists(path) || new FileInfo(path).Length > 128 * 1024)
                throw new IOException("The benchmark report is missing or too large.");
            return path;
        }

        string BenchmarkSummary(string name)
        {
            var lines = File.ReadLines(BenchmarkFile(name)).Take(4).ToArray();
            if (lines.Length < 2 || !lines[0].StartsWith("EngineHook benchmark, route ", StringComparison.Ordinal))
                throw new IOException("The benchmark report is incomplete.");
            // Include the runner's invalidation reason, even if it also measured FPS.
            return string.Join("\n", lines.Skip(1));
        }

        internal static string FrameLogHelp(string key)
        {
            if (key == "off") return "Recording is off. Set frame_log_key in enginehook-settings.ini to enable it. The default is F6.";
            string binding = Regex.IsMatch(key ?? "", @"\A[fF]([1-6]|12)\z") ? key.ToUpperInvariant() : "F6";
            return $"Press {binding} in game to start or stop a CSV recording. VINT keeps the last 20 frame logs.";
        }

        internal static string[] FrameLogs(string folder)
        {
            Plain(folder);
            if (!Directory.Exists(folder)) return Array.Empty<string>();
            return new DirectoryInfo(folder).EnumerateFiles("enginehook-frames-*.csv")
                .Where(f => !f.Attributes.HasFlag(FileAttributes.ReparsePoint) &&
                    Regex.IsMatch(f.Name, @"\Aenginehook-frames-[0-9]{8}-[0-9]{6}\.csv\z"))
                .Select(f => f.Name).OrderByDescending(n => n, StringComparer.Ordinal).Take(20).ToArray();
        }
    }

    internal partial class Shell
    {
        void OpenRecording(string path)
        {
            try
            {
                FullRenderer.Plain(path);
                using var opened = Process.Start(new ProcessStartInfo(path) { UseShellExecute = true, Verb = "open" });
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        async void ShowFrameLogs()
        {
            try
            {
                string folder = Path.Combine(Files.Root, "native-data", "logs");
                var names = await Task.Run(() => FullRenderer.FrameLogs(folder));
                if (closed || closing || Running) return;
                if (names.Length == 0) { Notify("No frame recordings yet."); return; }
                if (await Ask("Frame logs · newest first", string.Join("\n", names), "Open folder")) OpenRecording(folder);
            }
            catch (Exception e) { Notify(e.Message, true); }
        }
    }
}
