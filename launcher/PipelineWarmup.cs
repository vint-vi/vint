using System;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
using System.Windows.Automation;
using System.Windows.Controls;

namespace Vint.Launcher
{
    // The regular runner writes stdout to its own log. Read a bounded tail
    // without blocking the writer, and only display recognized numeric fields.
    // Jobs include cache checks, so never label them as distinct pipelines.
    internal sealed class PipelineProgress
    {
        internal long Known, Jobs, Done, Deferred;
        internal bool Complete;

        internal void Observe(string line)
        {
            if (!line.StartsWith("precompile: ", StringComparison.Ordinal)) return;
            var count = Regex.Match(line, @"^precompile: ([0-9]+) (known pipelines|pipeline jobs including cache checks|left to the game\b)");
            if (count.Success && long.TryParse(count.Groups[1].Value, out long amount))
            {
                if (count.Groups[2].Value == "known pipelines") Known = amount;
                else if (count.Groups[2].Value == "left to the game") Deferred = amount;
                else Jobs = amount;
                return;
            }
            var pair = Regex.Match(line, @"^precompile: (?:(done) \S+ |shaders [0-9]+ / [0-9]+, pipelines )?([0-9]+) / ([0-9]+)[ ,]");
            if (!pair.Success || !long.TryParse(pair.Groups[2].Value, out long done)
                || !long.TryParse(pair.Groups[3].Value, out long total) || total <= 0 || done > total) return;
            Done = done;
            Jobs = total;
            Complete = pair.Groups[1].Success && done == total;
        }

        internal PipelineProgress Updated(string log)
        {
            // Background reads must not change the visible report during a
            // page redraw, resize, or deferred close on the dispatcher.
            var next = (PipelineProgress)MemberwiseClone();
            next.ReadTail(log);
            return next;
        }

        internal void ReadTail(string log)
        {
            if (log == null) return;
            try
            {
                using var stream = new FileStream(log, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                long length = stream.Length;
                int count = (int)Math.Min(65536, length);
                stream.Position = length - count;
                using var input = new BinaryReader(stream);
                string[] lines = Encoding.UTF8.GetString(input.ReadBytes(count)).Split('\n');
                // A partial line at either end may be missing digits.
                for (int i = length > count ? 1 : 0; i < lines.Length - 1; i++) Observe(lines[i]);
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException) { }
        }

        internal string Result(int exit)
        {
            if (exit == 3) return Known > 0 ? "No pipeline jobs were scheduled for this cache."
                : "No pipeline recipes yet. Play once to record them.";
            if (exit != 0) return $"Pipeline warmup exited with code {exit}. Check Logs in System.";
            if (Deferred > 0) return $"Warmup ended with {Deferred:N0} pipeline " +
                (Deferred == 1 ? "job" : "jobs") + " left for the game.";
            if (Complete) return $"Pipeline warmup finished. {Done:N0} " +
                (Done == 1 ? "job" : "jobs") + " processed, including cache checks.";
            return "Pipeline warmup ended. Check Logs in System for details.";
        }
    }

    internal partial class Shell
    {
        PipelineProgress standardWarmup;
        bool closeAfterWarmup, playAfterWarmup;

        string PipelineHint()
        {
            if (Game == null) return "Choose the game folder first.";
            if (FullSelected && !FullRenderer.Enabled(Files)) return "Install the full renderer package first.";
            if (!FullSelected && !EnginePresent) return "Install the normal renderer first.";
            if (FullSelected && FullState?.CanWarm == false) return DirectMode
                ? "Prepare the Direct index in Full renderer setup first."
                : "Prepare the archive pieces and textures in Full renderer setup first.";
            return null;
        }

        Button PipelineButton(string label, string style = null)
        {
            var button = ButtonFor(label, () => Run(ActionKind.Precompile), style);
            AutomationProperties.SetAutomationId(button, "WarmPipelines");
            var hint = PipelineHint();
            button.IsEnabled = !Running && hint == null;
            button.ToolTip = hint ?? "Prepare recorded pipelines without starting the game.";
            ToolTipService.SetShowOnDisabled(button, true);
            return button;
        }

        void PipelineRow()
        {
            Row("Warm up pipelines", PipelineHint() ?? (FullSelected
                ? "Check shaders and build known pipelines without converting files or starting the game."
                : "Build known pipelines without starting the game. Repeat after a graphics driver update."),
                PipelineButton("Warm up"));
        }

        void ShowStandardWarmup()
        {
            var progress = standardWarmup;
            PrepTitle.Text = "VINT   /   WARMING UP PIPELINES";
            PrepStage.Text = progress.Known > 0 ? $"{progress.Known:N0} known pipelines" : "Preparing shaders and pipelines";
            PrepProgress.Visibility = System.Windows.Visibility.Visible;
            PrepSummary.Visibility = PrepSegments.Visibility = System.Windows.Visibility.Collapsed;
            PrepStep.Text = closeAfterWarmup ? "The launcher will close when warmup ends."
                : playAfterWarmup ? "The game will start after warmup." : "Checking the cache and compiling pipelines…";
            PrepStep.ToolTip = PrepStep.Text;
            PrepCount.Text = progress.Jobs > 0 ? $"{progress.Done:N0} / {progress.Jobs:N0} jobs" : "";
            PrepBar.IsIndeterminate = progress.Jobs <= 0;
            PrepBar.Value = progress.Jobs > 0 ? progress.Done / (double)progress.Jobs : 0;
        }

        async Task<int> WatchStandardWarmup(Task<int> child, string log)
        {
            var display = new PreparationDisplay();
            while (!child.IsCompleted)
            {
                await Task.WhenAny(child, Task.Delay(1000));
                if (child.IsCompleted) break;
                standardWarmup = await Task.Run(() => standardWarmup.Updated(log));
                display.Update(null, ShowStandardWarmup, Files.Logs);
            }
            int exit = await child;
            standardWarmup = await Task.Run(() => standardWarmup.Updated(log));
            return exit;
        }
    }
}
