using System.IO;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Automation;
using System.Windows.Controls;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        internal void SyntheticStatus(FullRendererStatus state, bool resume)
        {
            _ = StopCheck();
            FullState = state;
            resumeSetup = resume;
            fullError = null;
        }

        internal void BeginSyntheticCheck()
        {
            SyntheticStatus(null, false);
            confirming = new CancellationTokenSource();
            checkingReason = "Checking your setup…";
            UpdatePlay();
        }

        internal bool TakeSyntheticPlay(bool ready) => TakePlay(ready);

        internal void SaveSampleView()
        {
            selectedSetup = 4;
            expanded.Add("Graphics.Hair");
            pageOffsets[(Section.Display, false)] = 180;
            SaveView();
        }

        internal bool HasSampleView() => Current == Section.Graphics && selectedSetup == 4 &&
            Expanded(Section.Graphics, "Hair") && pageOffsets.TryGetValue((Section.Display, false), out var y) && y == 180;
    }
}

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static async Task VerifyReadinessUi()
        {
            var store = new Store(Path.Combine(scratch, "readiness-ui"));
            Directory.CreateDirectory(Path.Combine(store.Bin, "native"));
            File.WriteAllText(store.Engine, "Fixture");
            File.WriteAllText(Path.Combine(store.Bin, @"native\vint-native.exe"), "Fixture");
            var shell = new Shell();
            await shell.LoadState(store, store.Load(), Radeon());
            string Caption() => AutomationProperties.GetName(shell.overviewPlay);
            Assert(Caption() == "Choose game folder", "No folder cannot queue Play.");
            shell.Game = new Title(@"D:\Games\Sample", @"D:\Games\Sample\Sample.exe", "012345AB", "Coastal Drive");
            shell.Navigate(Section.Overview);
            shell.BeginSyntheticCheck();
            Assert(Caption() == "Play" && !shell.overviewPlay.IsEnabled, "Checking disables the click target.");
            shell.PadAction(Pad.Start);
            Assert(shell.TakeSyntheticPlay(true) && !shell.TakeSyntheticPlay(true), "A queued Play is consumed once.");
            shell.PadAction(Pad.Start);
            Assert(!shell.TakeSyntheticPlay(false) && !shell.TakeSyntheticPlay(true), "A negative check cannot start preparation or play.");
            shell.PadAction(Pad.Start);
            shell.Navigate(Section.Display);
            Assert(!shell.TakeSyntheticPlay(true), "Navigation drops queued Play.");
            shell.PadAction(Pad.Start);
            shell.Changed();
            Assert(!shell.TakeSyntheticPlay(true), "Edits drop queued Play.");
            shell.SyntheticStatus(new FullRendererStatus { Type = "remembered", Ready = true, UsedBytes = 192 }, false);
            shell.Navigate(Section.Overview);
            Assert(Caption() == "Play" && shell.overviewPlay.IsEnabled, "A receipt enables Play while confirming.");
            shell.Navigate(Section.System);
            Assert(!Find<Button>(shell, "FullRendererRemove").IsEnabled && !Find<Button>(shell, "FullRendererRebuild").IsEnabled,
                "A receipt cannot authorize destructive actions.");
            var incomplete = new FullRendererStatus { Type = "status", CanPrepare = true, UsedBytes = 201 };
            shell.SyntheticStatus(incomplete, false);
            shell.Navigate(Section.Overview);
            Assert(Caption() == "Prepare", "Outdated files are distinct from a checkpoint.");
            shell.SyntheticStatus(incomplete, true);
            shell.Navigate(Section.Overview);
            Assert(Caption() == "Resume", "A checkpoint offers Resume.");
            incomplete.CanPrepare = false;
            incomplete.Message = "More space needed.";
            shell.Navigate(Section.Overview);
            Assert(Caption() == "Open setup", "A problem links to setup.");
            shell.Navigate(Section.Graphics);
            await shell.Flush();
            shell.SaveSampleView();
            var other = new Shell();
            await other.LoadState(store, store.Load(), Radeon());
            Assert(other.HasSampleView(), "Page, slot, More and scroll position survive a new launcher.");
        }
    }
}
