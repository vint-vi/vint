using System;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Threading;

namespace Vint.Launcher
{
    // No native process is started. Exercise the same live controls, navigation
    // and Stop path with a synthetic supervisor event stream.
    internal partial class Shell
    {
        internal void PreparationFixture(bool active, bool checking = false)
        {
            fullJob = active ? new FullRenderer(Files, FullFolder) : null;
            fullTask = active ? checking ? "Checking setup" : "Preparing files" : null;
            fullProgress = null;
            Running = active;
            fullStoppable = active && !checking;
            fullStarted = fullStopping = false;
            SetBusy(false);
            fullSummary = !FullPage && !active;
            if (active) UpdateSetupHeader();
            else Draw(true);
        }

        internal void BusyRedrawFixture()
        {
            SetBusy(true);
            Draw(true);
            SetBusy(false);
        }

        internal void ProgressFixture(string json)
        {
            fullProgress = FullRendererStatus.Read(json);
            ShowFullProgress();
        }
    }
}

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static async Task VerifyRebuildGuards()
        {
            const long used = 100L << 30;
            long required = FullRendererStatus.InitialBytes(false);
            int checks = 0, removes = 0;
            var before = new FullRendererStatus { Type = "status", UsedBytes = used, AvailableBytes = required - used };
            var cleared = new FullRendererStatus { Type = "status", AvailableBytes = required, CanPrepare = true };
            Task<FullRendererStatus> Check() => Task.FromResult(++checks == 1 ? before : cleared);
            Task<long> Clear(long expected)
            {
                Assert(expected == used && checks == 1, "Clear follows a fresh check and uses the exact confirmed size.");
                removes++;
                return Task.FromResult(expected);
            }
            Task<FullRendererStatus> Run(bool closing = false) =>
                FullRenderer.ClearForRebuild(used, required, Check, Clear, () => closing);
            async Task Refused(string why)
            {
                checks = removes = 0;
                try { await Run(); }
                catch (IOException) { Assert(removes == 0, why); return; }
                throw new InvalidOperationException(why);
            }
            Assert(await Run() == cleared && checks == 2 && removes == 1,
                "Only the second, empty-store status allows a rebuild.");
            checks = removes = 0;
            Assert(await Run(true) == null && removes == 0, "Closing during validation keeps the store.");
            before.UsedBytes--;
            await Refused("A changed store was not confirmed.");
            before.UsedBytes = used;
            before.AvailableBytes--;
            await Refused("The complete conversion must fit after clearing.");
            before.AvailableBytes++;
            before.Type = "error";
            await Refused("An unsupported title or failed status cannot trigger deletion.");
            before.Type = "status";
            checks = removes = 0;
            cleared.CanPrepare = false;
            bool failed = false;
            try { await Run(); }
            catch (IOException) { failed = true; }
            Assert(failed && checks == 2 && removes == 1, "A failed recheck stops before preparation with no fallback.");
        }

        static async Task VerifyPreparation(Shell shell)
        {
            await VerifyRebuildGuards();
            string snapshot = shell.Settings.Serialize();
            await Shot(shell, "preparation-resume", 1110, 768, 1);
            var primary = shell.PrepAction;
            var secondary = shell.PrepCheck;
            Point Position(FrameworkElement item) => item.TranslatePoint(new Point(), shell.Root);
            var actionPosition = Position(primary);
            var checkPosition = Position(secondary);
            var scrollPosition = Position(shell.Scroll);
            void Stable(string state)
            {
                shell.Root.UpdateLayout();
                Assert(shell.PrepAction == primary && shell.PrepCheck == secondary &&
                    Position(primary) == actionPosition && Position(secondary) == checkPosition &&
                    Position(shell.Scroll) == scrollPosition, state + " keeps the controls and reading area in place.");
            }
            shell.Scroll.ScrollToVerticalOffset(96);
            shell.Root.UpdateLayout();
            shell.PreparationFixture(true, true);
            Stable("Checking");
            Assert(!primary.IsEnabled && !secondary.IsEnabled && shell.Scroll.VerticalOffset == 96,
                "Check preserves scroll and prevents concurrent actions.");
            shell.PreparationFixture(false);
            Stable("Resume");
            Assert(primary.IsEnabled && secondary.IsEnabled && shell.Scroll.VerticalOffset == 96, "Resume keeps the same scroll offset.");
            shell.Scroll.ScrollToTop();
            shell.PreparationFixture(true);
            Stable("Preparing");
            Assert(shell.Preparation.Visibility == Visibility.Visible && shell.PrepBar.IsIndeterminate &&
                shell.PrepAction.IsEnabled && !shell.PageHost.IsEnabled && shell.Nav.IsEnabled &&
                shell.SearchPanel.IsEnabled && shell.RailPlay.IsEnabled && !Find<Button>(shell, "FullRendererRebuild").IsEnabled &&
                !Find<ComboBox>(shell, "ConversionMode").IsEnabled, "Only browsing and Stop stay available.");
            shell.ProgressFixture(@"{""type"":""progress"",""stage"":""textures"",""message"":""Converting texture files"",
                ""stage_index"":2,""stage_count"":4,""group_index"":3,""group_count"":5,
                ""done"":300,""total"":1200,""stored_bytes"":42949672960}");
            Stable("Nested progress");
            var bars = shell.PrepSegments.Children.OfType<ProgressBar>().ToArray();
            Assert(bars.Length == 4 && bars[0].Value == 1 && bars[1].Value == .45 &&
                bars[2].Value == 0 && bars[3].Value == 0 && shell.PrepBar.Value == .25 &&
                shell.PrepStage.Text.Contains("Stage 2 of 4") && shell.PrepStep.Text.Contains("40 GiB"),
                "Overall segments reflect nested groups, independently of item progress.");
            void EqualBars(string scale) =>
                Assert(shell.PrepBar.ActualHeight > 0 && bars.All(b => b.ActualHeight == shell.PrepBar.ActualHeight),
                    "Both progress bars have equal thickness at " + scale + ".");
            await Shot(shell, "preparation", 1110, 768, 1);
            EqualBars("100%");
            shell.Navigate(Section.Display);
            shell.PadAction(Pad.Next);
            Assert(shell.Current == Section.Graphics && !Find<ToggleButton>(shell, "RayRegeneration").IsEnabled,
                "Controller page navigation stays active while edits are locked.");
            shell.Search.Text = "Resolution";
            shell.Navigate(Section.Search);
            Assert(Find<ComboBox>(shell, "Resolution").IsEnabled == false, "Searching cannot edit a running job.");
            shell.PadAction(Pad.Cancel);
            Assert(shell.Current == Section.Graphics && shell.PrepBar.Value == .25, "Back keeps the active job.");
            shell.Navigate(Section.Overview);
            Assert(shell.overviewPlay.IsEnabled && System.Windows.Automation.AutomationProperties.GetName(shell.overviewPlay) == "Stop"
                && !Find<ComboBox>(shell, "Console").IsEnabled, "Overview permits Stop but no setup edits.");
            shell.Navigate(Section.Graphics);
            shell.PadAction(Pad.Start);
            Assert(shell.Running && !shell.Busy && shell.Shade.Visibility != Visibility.Visible,
                "Start cannot launch a second operation during conversion.");
            shell.Navigate(Section.Tools);
            Assert(!Find<Button>(shell, "CheckRunner").IsEnabled, "Updating is locked during preparation.");
            await Shot(shell, "preparation-tools-small", 700, 520, 1.5);
            EqualBars("150%");
            Assert(shell.PrepAction.TranslatePoint(new Point(shell.PrepAction.ActualWidth, 0), shell.Root).X <= shell.Root.ActualWidth
                && shell.Scroll.ViewportHeight > 120, "Stop and the page fit on a compact display.");
            shell.PrepCheck.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert(shell.PageTitle.Text == "System", "Details returns to the active preparation.");
            shell.Search.Text = "Resolution";
            shell.PadAction(Pad.Cancel);
            Assert(shell.PageTitle.Text == "System", "Search remembers System.");
            shell.ProgressFixture(@"{""stage"":""textures"",""done"":12,""total"":10}");
            Assert(shell.PrepSegments.Visibility == Visibility.Collapsed && shell.PrepBar.Value == 1,
                "An older runner can still report a current group.");
            shell.ProgressFixture(@"{""stage_count"":9999999,""stage_index"":4,""total"":0}");
            Assert(shell.PrepBar.IsIndeterminate && shell.PrepSegments.Visibility == Visibility.Collapsed,
                "Unknown counts show indeterminate progress without allocating unbounded segments.");
            shell.ProgressFixture(@"{""stage"":""shaders"",""stage_count"":4,""stage_index"":3,""done"":5,""total"":20}");
            Assert(bars[1].Value == 1 && bars[2].Value == .25, "New stage retains completed stages.");
            shell.PrepAction.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            shell.ProgressFixture(@"{""stage"":""shaders"",""stage_count"":4,""stage_index"":3,""done"":6,""total"":20}");
            Assert(!shell.PrepAction.IsEnabled && shell.PrepStep.Text.StartsWith("Finishing"),
                "A late progress report cannot re-enable Stop.");
            shell.Root.UpdateLayout();
            var stopPosition = Position(primary);
            shell.PreparationFixture(false);
            await Dispatcher.Yield(DispatcherPriority.Background);
            shell.Root.UpdateLayout();
            Assert(!shell.Running && shell.PageHost.IsEnabled && shell.Preparation.Visibility == Visibility.Visible &&
                primary.IsEnabled && Position(primary) == stopPosition && shell.Settings.Serialize() == snapshot,
                "Job completion restores editing without moving the action or changing preferences.");
            shell.PreparationFixture(true);
            shell.Navigate(Section.Tools);
            shell.Root.UpdateLayout();
            var tools = Position(shell.Scroll);
            shell.PreparationFixture(false);
            shell.Root.UpdateLayout();
            Assert(shell.Current == Section.Tools && shell.PageHost.IsEnabled && Position(shell.Scroll) == tools &&
                (string)primary.Content == "Dismiss", "Finishing away from setup leaves the current page in place.");
            secondary.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert(shell.PageTitle.Text == "System" && (string)primary.Content == "Resume",
                "Details reuses the same actions after the job finishes.");
        }
    }
}
