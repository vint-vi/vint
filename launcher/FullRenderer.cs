using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;
using System.Web.Script.Serialization;

namespace Vint.Launcher
{
    internal sealed class FullRendererStatus
    {
        internal string Type, Stage, Message, Log;
        internal long Done, Total, RemainingBytes, AvailableBytes, UsedBytes, LegacyBytes;
        internal bool Ready, CanPrepare;
        internal bool CanWarm => Type == "status" && (Ready || CanPrepare && (Stage == "shaders" || Stage == "pipelines"));
        internal long StageIndex, StageCount, GroupIndex, GroupCount;

        // A native stage may have several groups. done/total restarts at each
        // group, so only the lower bar can use that fraction directly.
        internal double GroupFraction => Total > 0 ? Math.Min(Done, Total) / (double)Total : 0;
        internal double StageFraction => GroupIndex > 0 && GroupIndex <= GroupCount
            ? (GroupIndex - 1 + GroupFraction) / GroupCount : GroupFraction;
        internal bool HasStages => StageCount > 0 && StageCount <= 32 && StageIndex > 0 && StageIndex <= StageCount;

        internal static FullRendererStatus Read(string line)
        {
            var obj = new JavaScriptSerializer().Deserialize<Dictionary<string,object>>(line);
            if (obj == null) throw new ArgumentException("Expected a progress object.");
            string Text(string key) => obj.TryGetValue(key, out var v) ? v as string ?? "" : "";
            long Count(string key, long fallback = 0) => obj.TryGetValue(key, out var v) &&
                (v is long || v is int) && Convert.ToInt64(v) >= 0 ? Convert.ToInt64(v) : fallback;
            // Both status paths need an explicit answer before recommending
            // preparation or retiring a Ready record. See docs/engineering/launcher.md#setup-and-play.
            string type = Text("type");
            obj.TryGetValue("ready", out var ready);
            if (type == "status" && ready is not bool) throw new ArgumentException("Missing or invalid renderer readiness.");
            return new FullRendererStatus {
                Type = type, Stage = Text("stage"), Message = Text("message"), Log = Text("log"), Ready = ready is true,
                Done = Count("done"), Total = Count("total"), RemainingBytes = Count("remaining_bytes", -1),
                StageIndex = Count("stage_index"), StageCount = Count("stage_count"),
                GroupIndex = Count("group_index"), GroupCount = Count("group_count"),
                UsedBytes = Count("stored_bytes")
            };
        }

        internal static long InitialBytes(bool selective) => (selective ? 150L : 190L) << 30;

        // VINT, 2026-12-31. Space used by the other storage mode cannot count
        // toward this setup, even when the two use the same parent directory.
        internal static long InitialBytes(string mode) => mode == "Direct" ? 6L << 30 : InitialBytes(mode == "Selective");
        internal void CheckSpace(long available, long used, bool selective = false) =>
            CheckSpace(available, used, selective ? "Selective" : "Full");

        internal void CheckSpace(long available, long used, string mode)
        {
            AvailableBytes = available;
            UsedBytes = used;
            if (Ready) RemainingBytes = 0;
            else if (mode == "Direct" || RemainingBytes < 0) RemainingBytes = InitialBytes(mode);
            else if (used == 0) RemainingBytes = Math.Max(InitialBytes(mode), RemainingBytes);
            CanPrepare = !Ready && Type == "status" && available >= RemainingBytes;
            if (!Ready && !CanPrepare && Type == "status")
                Message = "There isn't enough free space on this drive. Choose another folder.";
        }
    }

    // All communication stays in this process and the supervised native child.
    // The runner owns its own settings, menu directory and cache.
    internal sealed partial class FullRenderer
    {
        readonly Store store;
        readonly string folder, home, exe;
        readonly object gate = new object();
        Process preparing;
        bool stopping, active;
        internal FullRendererStatus LastCheck { get; private set; }
        internal string LogPath { get; private set; }

        internal static string DefaultFolder(Store s) => Path.Combine(s.Root, "native-cache");
        static string Binary(Store s) => Path.Combine(s.Bin, "native", "vint-native.exe");
        internal static bool Enabled(Store s) => File.Exists(Binary(s));

        internal FullRenderer(Store store, string folder)
        {
            this.store = store;
            this.folder = Path.GetFullPath(string.IsNullOrWhiteSpace(folder) ? DefaultFolder(store) : folder);
            home = Path.Combine(store.Root, "native-data");
            exe = Binary(store);
        }

        [DllImport("kernel32.dll")]
        static extern bool IsProcessorFeaturePresent(uint feature);

        internal const string ProcessorHelp = "Direct requires AVX2. Use a processor with AVX2 or enable it in the virtual machine settings.";
        internal const string UploadHelp = "Direct requires GPU upload heaps. Enable Above 4G Decoding and Resizable BAR in firmware, then update the AMD driver. On Windows versions before Windows 11 24H2, also enable Developer Mode.";

        internal static void CheckProcessor()
        {
            // Same Windows feature flag as the runner's CRT guard. Do not
            // attempt to launch an x86-64-v3 binary without this instruction set.
            const uint Avx2 = 40;
            if (!IsProcessorFeaturePresent(Avx2)) throw new IOException(ProcessorHelp);
        }

        internal Task<FullRendererStatus> Status(Values settings, Hardware hw) =>
            Start("status", settings, hw, null);
        internal Task<FullRendererStatus> VerifyFiles(Values settings, Hardware hw, IProgress<FullRendererStatus> progress) =>
            Start("check-game-files", settings, hw, progress);
        internal Task<FullRendererStatus> Prepare(Values settings, Hardware hw, IProgress<FullRendererStatus> progress) =>
            Start("prewarm", settings, hw, progress);
        internal Task<FullRendererStatus> WarmPipelines(Values settings, Hardware hw, IProgress<FullRendererStatus> progress) =>
            Start("prewarm", settings, hw, progress, pipelinesOnly: true);
        internal Task<FullRendererStatus> Benchmark(Values settings, Hardware hw, IProgress<FullRendererStatus> progress) =>
            Start("benchmark", settings, hw, progress);
        internal async Task<int> Play(Values settings, Hardware hw, IProgress<FullRendererStatus> progress = null)
        {
            var final = await Start("play", settings, hw, progress);
            return final.Type == "stopped" ? -1 : 0;
        }

        internal void Stop()
        {
            lock (gate)
            {
                stopping = true;
                if (preparing != null) RequestStop(preparing);
            }
        }

        static void RequestStop(Process process)
        {
            try { process.StandardInput.WriteLine("stop"); process.StandardInput.Flush(); }
            catch (IOException) { } // The child finished before reading the request.
            catch (InvalidOperationException) { }
        }

        Task<FullRendererStatus> Start(string action, Values settings, Hardware hw, IProgress<FullRendererStatus> progress,
            bool pipelinesOnly = false)
        {
            var copy = new Values(settings);
            lock (gate)
            {
                if (active) throw new InvalidOperationException("A renderer operation is already running.");
                active = true;
                stopping = false;
            }
            return Task.Run(() =>
            {
                try
                {
                    Runtime.CheckIdle();
                    CheckProcessor();
                    if (!hw.Amd) throw new IOException("VINT requires a supported AMD graphics card.");
                    if (!Enabled(store)) throw new FileNotFoundException(@"Missing bin\native\vint-native.exe. Choose Download renderer.");
                    var title = Title.Read(copy["GameDir"]);
                    ValidateFolders(copy, title);
                    if (action == "benchmark") CheckBenchmarkFolders(copy);
                    if (action == "check-game-files") return Supervise(action, title, copy, progress);
                    bool direct = copy["ConversionMode"] == "Direct";
                    Stores(preparing: action != "status", direct: direct);
                    WriteSettings(title, copy, hw);
                    Directory.CreateDirectory(store.Logs);
                    LogPath = Path.Combine(store.Logs, "native-" + DateTime.UtcNow.ToString("yyyyMMdd-HHmmss-fff") + ".log");
                    FullRendererStatus Check()
                    {
                        var status = Supervise("status", title, copy, null);
                        status.CheckSpace(new DriveInfo(Path.GetPathRoot(folder)).AvailableFreeSpace, Stores(direct: direct).Sum(f => f.Length), copy["ConversionMode"]);
                        if (direct && status.Ready) status.LegacyBytes = OfferedLegacyBytes();
                        return status;
                    }
                    var check = LastCheck = Check();
                    if (action == "status" || action == "prewarm" && SkipWarmup(check, pipelinesOnly)) return check;
                    if (action == "play" && !check.Ready)
                        throw new IOException("Prepare the renderer files before playing.");
                    if (action == "benchmark" && !check.Ready)
                        throw new IOException("Complete renderer setup before running the city benchmark.");
                    if (action == "prewarm" && !pipelinesOnly && !check.CanPrepare) throw new IOException(check.Message);
                    lock (gate)
                        if (stopping) return new FullRendererStatus { Type = "stopped", Message = "Preparation stopped." };
                    string started = direct && action == "play" ? StartMarker() : null;
                    var result = Supervise(action, title, copy, progress, pipelinesOnly);
                    if (action == "benchmark" && result.Type == "result")
                        result.Message = BenchmarkSummary(result.Log);
                    if (started != null && result.Type == "started") RememberStart(started);
                    if (action != "prewarm" || result.Type == "stopped") return result;
                    return CheckedPreparation(Check(), result, pipelinesOnly);
                }
                finally { lock (gate) { active = false; preparing = null; } }
            });
        }

        internal static ProcessStartInfo Child(string binary, string args, string data, string config, Values settings = null)
        {
            var info = new ProcessStartInfo(binary, args)
            {
                WorkingDirectory = data, UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardError = true, RedirectStandardOutput = true, RedirectStandardInput = true,
                StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8
            };
            var env = info.EnvironmentVariables;
            foreach (string key in env.Keys.Cast<string>().ToArray())
                if (key.StartsWith("VINT_", StringComparison.OrdinalIgnoreCase) ||
                    key.StartsWith("ENGINEHOOK_", StringComparison.OrdinalIgnoreCase)) env.Remove(key);
            env["ENGINEHOOK_HOME"] = data;
            if (config != null) env["ENGINEHOOK_CONFIG"] = config;
            // SupervisedCommand puts the verb first. Only Play may use
            // controller policy. Benchmark shares picture choices alone.
            if (settings != null)
            {
                string verb = args.Split(new[] { ' ' }, 2)[0];
                if (verb is "play" or "benchmark") ApplyRunOptions(settings, env, play: verb == "play");
            }
            return info;
        }

        internal static void CheckCompletion(string operation, int exit, FullRendererStatus final)
        {
            if (exit == 0 && final != null && (operation switch {
                "status" => final.Type == "status",
                "check-game-files" => final.Type == "stopped" || final.Type == "verified",
                "prewarm" => final.Type == "stopped" || final.Type == "ready" && final.Ready,
                "play" => final.Type == "started" || final.Type == "stopped",
                "benchmark" => final.Type == "result" || final.Type == "stopped",
                _ => false
            })) return;
            // The native status call probes the actual D3D12 device before
            // any preparation. Never infer BAR support from adapter names.
            if (final?.Type == "error" && final.Message?.Contains("gpu-upload-required") == true)
                throw new IOException(UploadHelp);
            throw new IOException(final?.Type == "error" && !string.IsNullOrWhiteSpace(final.Message)
                ? final.Message : "Renderer stopped (" + operation + ", code " + exit + "). Check the log.");
        }

        internal static string NativeMenuArguments(Values settings, Func<bool, string> prepare) =>
            settings["ModMenu"] == "On" ? MenuArguments(prepare(settings["FullRendererCustomMods"] == "On"))
            : settings["ModMenu"] == "Off" && settings["ConversionMode"] == "Direct" &&
                settings["DirectDataMods"] == "On" ? " --vint-data-mods" : MenuArguments("off");

        internal static string MenuArguments(string mode) => mode switch {
            "off" => " --no-mods",
            "menu" or "kerosene" or "both" => " --vint-vise " + mode,
            _ when Vise.CustomSelection(mode) => " --vint-vise " + mode,
            _ => throw new IOException("Unknown VISE menu selection.")
        };

        // Ordinary conversion stops at Ready. A manual warmup walks even a
        // ready store, but can never substitute an archive or texture conversion.
        internal static bool SkipWarmup(FullRendererStatus check, bool pipelinesOnly) =>
            pipelinesOnly ? !check.CanWarm : check.Ready;

        internal static FullRendererStatus CheckedPreparation(FullRendererStatus after, FullRendererStatus result, bool pipelinesOnly)
        {
            if (!after.Ready) throw new IOException("Preparation is incomplete. " + after.Message);
            // Keep the authoritative storage figures from status and
            // the walk's result, including a legitimate empty list.
            if (pipelinesOnly && !string.IsNullOrWhiteSpace(result.Message)) after.Message = result.Message;
            return after;
        }

        internal static string SupervisedCommand(string operation, string executable, bool pipelinesOnly)
        {
            if (pipelinesOnly && operation != "prewarm") throw new ArgumentException("Expected prewarm.");
            return operation + " \"" + executable + "\"" + (pipelinesOnly ? " --pipelines-only" : "") + " --progress-json";
        }

        FullRendererStatus Supervise(string operation, Title title, Values settings, IProgress<FullRendererStatus> progress,
            bool pipelinesOnly = false)
        {
            string args = SupervisedCommand(operation, title.Executable, pipelinesOnly);
            if (operation == "play")
            {
                // Stage only for Play, after the readiness and idle checks.
                args += " --vint-saves \"" + PrepareSharedSaves(settings) + "\"";
                args += NativeMenuArguments(settings, custom => Vise.PrepareNativeSelection(store.Root, home, custom));
                if (settings["Intro"] == "Skip") args += " -- -skipToIIS";
            }
            bool checking = operation == "check-game-files";
            string config = checking ? null : Path.Combine(home, "enginehook.toml");
            if (config != null) Plain(config);
            var start = Child(exe, args, home, config, settings);
            if (checking) start.WorkingDirectory = store.Root;
            // VINT, 2026-12-31. Bind every child to the validated paths.
            // In particular a status check just before cleanup must use the
            // confirmed cache even if the shared settings file has changed.
            start.EnvironmentVariables["ENGINEHOOK_CACHE_DIR"] = folder;
            start.EnvironmentVariables["ENGINEHOOK_GAME_DIR"] = title.Directory;
            if (settings["Window"] != "Windowed") start.EnvironmentVariables["ENGINEHOOK_FULLSCREEN"] = "1";
            using TextWriter log = checking || LogPath == null ? TextWriter.Null :
                new StreamWriter(LogPath, true, new UTF8Encoding(false)) { AutoFlush = true };
            using var process = new Process { StartInfo = start };
            FullRendererStatus final = null;
            // Keep draining both pipes even when the log volume fills.
            void Record(string line)
            {
                if (line == null) return;
                try { lock (log) log.WriteLine(line); }
                catch (IOException) { }
                catch (ObjectDisposedException) { } // A late stderr callback after a failed read.
            }
            process.ErrorDataReceived += (_, e) => Record(e.Data);
            var sample = Stopwatch.StartNew();
            long used = -1;
            process.Start();
            process.BeginErrorReadLine();
            if (operation != "status") lock (gate)
            {
                preparing = process;
                if (stopping) RequestStop(process);
            }
            try
            {
                string line;
                while ((line = process.StandardOutput.ReadLine()) != null)
                {
                    Record(line);
                    if (!line.StartsWith("{", StringComparison.Ordinal)) continue;
                    FullRendererStatus update;
                    try { update = FullRendererStatus.Read(line); }
                    catch (ArgumentException) { continue; }
                    if (update.Type == "started" && operation == "play") lock (gate) preparing = null;
                    if (update.Type == "status" || update.Type == "verified" || update.Type == "ready" || update.Type == "stopped" ||
                        update.Type == "started" || update.Type == "error" || update.Type == "result") final = update;
                    if (operation == "prewarm" && update.Type == "progress")
                    {
                        if (used < 0 || sample.ElapsedMilliseconds >= 1000)
                        {
                            try { used = Stores(direct: settings["ConversionMode"] == "Direct").Sum(f => f.Length); }
                            catch (IOException) { } // A checkpoint may have just been replaced.
                            catch (UnauthorizedAccessException) { }
                            sample.Restart();
                        }
                        if (used >= 0) update.UsedBytes = used;
                    }
                    progress?.Report(update);
                }
                process.WaitForExit();
                if (final?.Type == "error" && System.Text.RegularExpressions.Regex.IsMatch(final.Log, @"\A[\w.-]+\.log\z"))
                {
                    string childLog = Path.Combine(operation == "benchmark" ? Path.Combine(home, "benchmark", "run") : home, "logs", final.Log);
                    Plain(childLog);
                    if (File.Exists(childLog)) LogPath = childLog;
                }
                CheckCompletion(operation, process.ExitCode, final);
                return final;
            }
            finally { lock (gate) preparing = null; }
        }
    }
}
