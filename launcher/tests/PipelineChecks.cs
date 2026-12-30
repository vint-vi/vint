using System;
using System.IO;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        // Drive the visible states with synthetic reports. No GPU or child.
        internal void StandardWarmupFixture(PipelineProgress report)
        {
            standardWarmup = report;
            Running = report != null;
            SetBusy(false);
            Draw(true);
        }
    }
}

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static async Task VerifyPipelineWarmup(Shell shell)
        {
            const string empty = "No pipeline recipes yet. Play once to record them.";
            var log = Path.Combine(scratch, "warmup.log");
            var report = new PipelineProgress();
            report.ReadTail(log);
            Assert(report.Result(3) == empty && report.Result(1).Contains("code 1"), "No jobs has an explicit, nonfatal message.");
            var button = Find<Button>(shell, "WarmPipelines");
            Assert(button.IsEnabled && (string)button.Content == "Warm up pipelines", "Regular warmup is visible on Overview.");
            shell.Navigate(Section.System);
            Assert(Find<Button>(shell, "WarmPipelines").IsEnabled, "Regular warmup is visible under Shaders.");
            File.WriteAllText(log, new string('x', 70000) + "\nprecompile: 34 known pipelines\r\n" +
                "precompile: 120 pipeline jobs including cache checks\r\n" +
                "precompile: shaders 1 / 80, pipelines 30 / 120, 7s\nprecompile: 119 / 120 (99%)");
            report.ReadTail(log);
            Assert(report.Known == 34 && report.Jobs == 120 && report.Done == 30 && !report.Complete,
                "Bounded stdout ignores an incomplete line and distinguishes jobs from known pipelines.");
            shell.StandardWarmupFixture(report);
            Assert(shell.PrepBar.Value == .25 && shell.PrepCount.Text.Contains("120 jobs") && shell.PrepStage.Text.Contains("34") &&
                shell.PrepAction.Visibility == Visibility.Collapsed && !shell.PageHost.IsEnabled && shell.Nav.IsEnabled,
                "Only known progress is presented. Browsing remains available.");
            shell.PadAction(Pad.Start);
            shell.Navigate(Section.Overview);
            Assert(shell.Running && !shell.overviewPlay.IsEnabled && !Find<Button>(shell, "WarmPipelines").IsEnabled &&
                shell.Shade.Visibility != Visibility.Visible, "Background warmup prevents Play and parallel warmup.");
            await Shot(shell, "pipeline-warmup", 700, 520, 1.5);
            File.AppendAllText(log, "\nprecompile: 1 left to the game (the driver is slow on them; 119 / 120 done)\n");
            var latest = report.Updated(log);
            Assert(report.Done == 30 && latest.Result(3).Contains("No pipeline jobs"),
                "Log updates keep the displayed report stable and distinguish known pipelines without scheduled jobs.");
            report = latest;
            Assert(report.Done == 119 && report.Deferred == 1 && report.Result(0).Contains("1 pipeline job left for the game"),
                "A zero exit with deferred jobs does not claim all work completed.");
            report = new PipelineProgress();
            report.Observe("precompile: done — 120 / 120 (100%), 22s");
            Assert(report.Complete && report.Result(0).Contains("120 jobs processed"), "Complete job reports use actual counts.");
            shell.StandardWarmupFixture(null);
            Assert(shell.overviewPlay.IsEnabled && shell.PageHost.IsEnabled && !shell.Running &&
                shell.Preparation.Visibility == Visibility.Collapsed, "Regular warmup ends without an automatic launch.");
        }

        static async Task VerifyFullWarmup(Shell shell)
        {
            var ready = shell.FullState;
            string command = FullRenderer.SupervisedCommand("prewarm", @"D:\Example Game\Example.exe", true);
            Assert(command == "prewarm \"D:\\Example Game\\Example.exe\" --pipelines-only --progress-json" &&
                !FullRenderer.SupervisedCommand("prewarm", "game", false).Contains("--pipelines-only"),
                "Native warmup is supervised and distinct from preparation.");
            Fails<ArgumentException>(() => FullRenderer.SupervisedCommand("play", "game", true), "No implicit game launch.");
            Assert(!FullRenderer.SkipWarmup(ready, true) && FullRenderer.SkipWarmup(ready, false) &&
                Find<Button>(shell, "WarmPipelines").IsEnabled, "Ready stores can be warmed again.");
            foreach (string stage in new[] { "pieces", "textures", "shaders", "pipelines", "unknown" })
            {
                var check = new FullRendererStatus { Type = "status", Stage = stage, CanPrepare = true };
                bool canWarm = stage == "shaders" || stage == "pipelines";
                shell.FullState = check;
                shell.Navigate(Section.System);
                Assert(FullRenderer.SkipWarmup(check, true) == !canWarm &&
                    Find<Button>(shell, "WarmPipelines").IsEnabled == canWarm, "Native prerequisites for " + stage);
            }
            Assert(FullRenderer.SkipWarmup(new FullRendererStatus { Type = "status", Stage = "pipelines" }, true),
                "Incomplete stores must pass setup's free space checks before a walk.");
            string message = "No pipeline recipes yet. Play once to record them.";
            var result = new FullRendererStatus { Type = "ready", Ready = true, Message = message };
            Fails<IOException>(() => FullRenderer.CheckedPreparation(shell.FullState, result, true),
                "An unverified walk cannot unlock Play.");
            shell.FullState = FullRenderer.CheckedPreparation(ready, result, true);
            shell.Navigate(Section.Experiments, true);
            Assert(shell.PrepSummary.Text == message && shell.FullState.Ready, "Empty walk feedback survives the final status query.");
            shell.PreparationFixture(true);
            shell.ProgressFixture(@"{""stage"":""pipelines"",""stage_count"":2,""stage_index"":2,""done"":4,""total"":8}");
            Assert(shell.PrepSegments.Children.Count == 2 && shell.PrepBar.Value == .5 &&
                shell.PrepAction.IsEnabled && !Find<Button>(shell, "WarmPipelines").IsEnabled, "Warmup shows two stages and Stop.");
            shell.PreparationFixture(false);
            await Shot(shell, "pipeline-ready", 1110, 768, 1);
        }
    }
}
