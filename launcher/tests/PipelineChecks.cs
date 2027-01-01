using System;
using System.IO;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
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
            shell.Navigate(Section.System);
            Assert(shell.PrepSummary.Text == "Play once to record which graphics effects to warm up." && shell.FullState.Ready, "Empty walk feedback survives the final status query.");
            shell.PreparationFixture(true);
            shell.ProgressFixture(@"{""stage"":""pipelines"",""stage_count"":2,""stage_index"":2,""done"":4,""total"":8}");
            Assert(shell.PrepSegments.Children.Count == 2 && shell.PrepBar.Value == .5 &&
                shell.PrepAction.IsEnabled && !Find<Button>(shell, "WarmPipelines").IsEnabled, "Warmup shows two stages and Stop.");
            shell.PreparationFixture(false);
            await Shot(shell, "pipeline-ready", 1110, 768, 1);
        }
    }
}
