using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Web.Script.Serialization;

namespace Vint.Launcher
{
    internal sealed class RendererProbe
    {
        internal FullRendererStatus State;
        internal TimeSpan Elapsed;
        internal bool Resume;
        internal string Problem = "";
    }

    internal sealed partial class FullRenderer
    {
        // A replacement check must not race a child releasing the native
        // play mutex. The shell cancels and awaits the previous task before
        // any foreground action, including package updates.
        static readonly SemaphoreSlim ProbeGate = new SemaphoreSlim(1, 1);

        internal Task<RendererProbe> QuietStatusAsync(Values settings, Hardware hardware, CancellationToken token)
        {
            var copy = new Values(settings);
            return Task.Run(() =>
            {
                var result = new RendererProbe();
                ProbeGate.Wait(token);
                var timer = Stopwatch.StartNew();
                try
                {
                    if (string.IsNullOrWhiteSpace(copy["GameDir"]) || !Enabled(store)) return result;
                    Runtime.CheckIdle();
                    if (!hardware.Amd)
                    {
                        result.Problem = "VINT requires a supported AMD graphics card.";
                        return result;
                    }
                    CheckProcessor();
                    var title = Title.Read(copy["GameDir"]);
                    ValidateFolders(copy, title);
                    var now = Identify(title, copy, hardware, out string preview);
                    string config = Path.Combine(home, "enginehook.toml");
                    Plain(config);
                    var start = Child(exe, SupervisedCommand("status", title.Executable, false) + preview,
                        home, File.Exists(config) ? config : null);
                    // First launch need not have a home, TOML or cache yet.
                    start.WorkingDirectory = Path.GetDirectoryName(exe);
                    start.EnvironmentVariables["ENGINEHOOK_CACHE_DIR"] = folder;
                    start.EnvironmentVariables["ENGINEHOOK_GAME_DIR"] = title.Directory;
                    token.ThrowIfCancellationRequested();
                    Runtime.CheckIdle();
                    var state = ProbeChild(start, token, result);
                    if (state == null)
                    {
                        // A failed launch or a locked file says nothing about
                        // readiness. Only a recognized, definite rejection of
                        // the same game and renderer retires its ready record.
                        if (result.Problem.Length != 0)
                        {
                            var current = Identify(Title.Read(copy["GameDir"]), copy, hardware, out _);
                            if (now.Difference(current).Length != 0) result.Problem = "";
                            else if (!MatchingResume(now)) SaveReceipt(store, null, true, token);
                        }
                        return result;
                    }
                    bool direct = now.Mode == "direct";
                    var files = Stores(direct: direct);
                    state.CheckSpace(new DriveInfo(Path.GetPathRoot(folder)).AvailableFreeSpace,
                        files.Sum(f => f.Length), copy["ConversionMode"]);
                    if (direct && state.Ready) state.LegacyBytes = OfferedLegacyBytes();
                    // Don't bless a different binary, game or F10 choice if
                    // it replaced the inputs while the device was being opened.
                    var after = Identify(Title.Read(copy["GameDir"]), copy, hardware, out _);
                    if (now.Difference(after).Length != 0) return result;
                    token.ThrowIfCancellationRequested();
                    result.Resume = !state.Ready && (MatchingResume(now) ||
                        files.Any(f => f.Name == "store.checkpoint" || f.Name == "store.tmp"));
                    result.State = state;
                    now.UsedBytes = state.UsedBytes;
                    now.Result = result.Resume ? "resume" : "ready";
                    SaveReceipt(store, state.Ready || result.Resume ? now : null, true, token);
                }
                catch (Exception e) when (Unavailable(e))
                {
                    // Missing drives, invalid snapshots, locked files or a busy
                    // renderer do not establish that any preparation was lost.
                    if (e.Message == ProcessorHelp) result.Problem = ProcessorHelp;
                }
                finally
                {
                    result.Elapsed = timer.Elapsed;
                    ProbeGate.Release();
                }
                token.ThrowIfCancellationRequested();
                return result;
            }, token);
        }

        static FullRendererStatus ProbeChild(ProcessStartInfo start, CancellationToken token, RendererProbe result)
        {
            using var child = Process.Start(start);
            if (child == null) return null;
            var output = child.StandardOutput.ReadToEndAsync();
            var errors = child.StandardError.ReadToEndAsync();
            var deadline = Stopwatch.StartNew();
            while (!child.WaitForExit(50))
            {
                if (!token.IsCancellationRequested && deadline.Elapsed < TimeSpan.FromMinutes(2)) continue;
                // Status has no supervisor or writer and does not handle a
                // stop request on stdin. Only this read-only child is ours.
                try { child.Kill(); }
                catch (InvalidOperationException) { }
                catch (Win32Exception) { }
                child.WaitForExit();
                token.ThrowIfCancellationRequested();
                return null;
            }
            token.ThrowIfCancellationRequested();
            errors.GetAwaiter().GetResult();
            string text = output.GetAwaiter().GetResult().Trim();
            if (!text.StartsWith("{", StringComparison.Ordinal)) return null;
            var state = FullRendererStatus.Read(text);
            if (child.ExitCode != 0 || state.Type != "status")
            {
                if (state.Type == "error" && state.Message.Contains("gpu-upload-required"))
                    result.Problem = UploadHelp;
                else if (state.Type == "error" && state.Message.Contains("VINT requires an AMD graphics card"))
                    result.Problem = "VINT requires a supported AMD graphics card.";
                else if (state.Type == "error" && (state.Message.Contains("Game archive missing") ||
                    state.Message.Contains("Game file missing") || state.Message.Contains("Damaged game archive") ||
                    state.Message.Contains("Game file has an unexpected size")))
                    result.Problem = "Some game files are missing or damaged. Choose Check game files.";
                else if (state.Type == "error" && state.Message.Contains("doesn't support this version of the game"))
                    result.Problem = "VINT doesn't support this version of the game.";
                return null;
            }
            // Missing/malformed ready is not a definite negative. The shared
            // progress parser deliberately defaults absent booleans to false.
            var json = new JavaScriptSerializer().Deserialize<Dictionary<string,object>>(text);
            return json.TryGetValue("ready", out object ready) && ready is bool ? state : null;
        }
    }
}
