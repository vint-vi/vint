using System;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Threading;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static async Task VerifyFullRendererPage(Shell shell, Store store)
        {
            var old = Preferences.Load("Resolution=1440p");
            Assert(old["FullRenderer"] == "Off", "Old preferences retain the normal renderer.");
            old["FullRendererFolder"] = Path.Combine(store.Root, "test-cache");
            old["FullRenderer"] = "On";
            var exported = Preferences.Export(old);
            Assert(!exported.ContainsKey("FullRendererFolder") && !exported.ContainsKey("FullRenderer") &&
                !Preferences.Import(old.Serialize()).ContainsKey("FullRenderer"), "Portable settings cannot opt in or change cache paths.");
            var slot = Slot.From(old, true);
            Assert(!slot.Settings.ContainsKey("FullRenderer"), "Profiles leave renderer choice local.");
            slot.Apply(old, true);
            Assert(old["FullRenderer"] == "Off", "Loading a profile restores the ordinary renderer.");
            foreach (var apply in new Action<Values>[] { Preferences.IndoorQuality, Preferences.IndoorNative, s => Preferences.Recommend(s, Radeon()) })
            {
                old["FullRenderer"] = "On";
                apply(old);
                Assert(old["FullRenderer"] == "Off", "Ready-made setups leave the renderer off.");
            }

            string binary = Path.Combine(store.Bin, "native", "vint-native.exe");
            Directory.CreateDirectory(Path.GetDirectoryName(binary));
            File.WriteAllText(binary, "Inert offline UI fixture");
            void Click(ButtonBase item) => item.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            var toggle = Find<ToggleButton>(shell, "FullRenderer");
            Assert(toggle.IsChecked == false, "The full renderer is opt-in.");
            toggle.IsChecked = true;
            Click(toggle);
            Assert(shell.PageTitle.Text == "Full renderer" && !shell.Running && await shell.Flush()
                && store.Load()["FullRenderer"] == "On", "The switch opens setup in VINT without starting conversion.");
            Assert(Find<Button>(shell, "FullRendererCheck").IsEnabled && !Find<Button>(shell, "FullRendererRemove").IsEnabled,
                "Checking is explicit. Removal requires a measured store.");
            await Shot(shell, "full-renderer", 1110, 768, 1);
            await Shot(shell, "full-renderer-small", 700, 520, 1.5);
            shell.PadAction(Pad.Cancel);
            Assert(shell.Current == Section.Experiments && Find<ToggleButton>(shell, "FullRenderer").IsChecked == true,
                "Controller Back returns to the opt-in switch.");
            shell.Navigate(Section.Overview);
            var scheduler = Find<ComboBox>(shell, "FgScheduler");
            var generator = Find<ComboBox>(shell, "FrameGen");
            int oldPacing = scheduler.SelectedIndex, oldGeneration = generator.SelectedIndex;
            scheduler.SelectedIndex = Array.IndexOf(Option.ByKey["FgScheduler"].Values, "EngineHook");
            generator.SelectedIndex = Array.IndexOf(Option.ByKey["FrameGen"].Values, "FSR 4 2x");
            Assert(Find<TextBlock>(shell, "LaunchSummary").Text.Contains("EngineHook pacing") &&
                Find<TextBlock>(shell, "FrameTiming").Text.Contains("FSR 4 2× requested"),
                "Full renderer Overview follows both pacing and generation.");
            await Shot(shell, "overview-generation", 1110, 1320, 1);
            scheduler.SelectedIndex = oldPacing;
            generator.SelectedIndex = oldGeneration;
            shell.Navigate(Section.Experiments);
            Click(Find<Button>(shell, "FullRendererManage"));

            void SetStatus(bool ready, long available)
            {
                var state = new FullRendererStatus { Type = "status", Ready = ready, RemainingBytes = 20L << 30, Message = "Synthetic status" };
                state.CheckSpace(available, 100L << 30);
                shell.FullState = state;
                shell.Navigate(Section.Experiments, true);
            }
            SetStatus(false, 1);
            Assert(Find<TextBlock>(shell, "FullRendererStatus").Text == "More space needed", "Too little space blocks preparation.");
            Assert(!Find<Button>(shell, "FullRendererRebuild").IsEnabled, "A rebuild must fit on the selected drive.");
            SetStatus(false, 60L << 30);
            Assert(!Find<Button>(shell, "FullRendererRebuild").IsEnabled, "Enough room to resume does not imply enough to rebuild.");
            shell.BusyRedrawFixture();
            var mode = Find<ComboBox>(shell, "ConversionMode");
            Assert(mode.IsEnabled, "Conversion choice unlocks after redrawing while the launcher is busy.");
            mode.SelectedIndex = 1;
            Assert(Find<ComboBox>(shell, "ConversionMode").Width == mode.Width, "Conversion names keep a fixed control width.");
            Assert(shell.FullState == null && !Find<Button>(shell, "FullRendererRebuild").IsEnabled &&
                !shell.PrepAction.IsEnabled && shell.PrepCheck.IsEnabled, "Changing conversion mode requires a fresh check.");
            SetStatus(false, 60L << 30);
            var rebuild = Find<Button>(shell, "FullRendererRebuild");
            Assert(rebuild.IsEnabled, "Selective rebuild fits after releasing the converted files.");
            Click(rebuild);
            Assert((string)shell.Accept.Content == "Clear & rebuild" && shell.Description.Text.Contains("Selective") &&
                shell.Description.Text.Contains("cannot be undone") && shell.Description.Text.Contains("100 GiB") &&
                shell.Description.Text.Contains("150 GiB") && shell.Description.Text.Contains(FullRenderer.DefaultFolder(store)),
                "Rebuild consent identifies the actual folder, mode, size and irreversible step.");
            await Shot(shell, "rebuild-consent", 700, 520, 1.5);
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            Assert(!shell.Running && shell.FullState?.UsedBytes == 100L << 30 &&
                !Directory.Exists(FullRenderer.DefaultFolder(store)), "Cancelling does not touch the cache.");
            Find<ComboBox>(shell, "ConversionMode").SelectedIndex = 0;
            SetStatus(false, 100L << 30);
            await VerifyPreparation(shell);
            var resume = Find<Button>(shell, "FullRendererPrepare");
            Assert((string)resume.Content == "Resume", "A partial conversion resumes.");
            Click(resume);
            Assert(shell.Shade.Visibility == Visibility.Visible && !shell.Running, "Resuming asks first.");
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            Click(Find<Button>(shell, "FullRendererRemove"));
            Assert(shell.Description.Text.Contains(FullRenderer.DefaultFolder(store)) && shell.Description.Text.Contains("100 GiB"),
                "The removal confirmation identifies the folder and size.");
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            SetStatus(true, 1);
            Assert(Find<Button>(shell, "FullRendererPlay").IsEnabled && !shell.Running &&
                !Directory.Exists(FullRenderer.DefaultFolder(store)), "Only checked stores show Play. Cancel made no files.");
            // Many overrides can make the disclosure taller than the smallest launcher window.
            var extra = new Values { ["Language"] = "French", ["UiScale"] = "150%", ["Theme"] = "Slate",
                ["OverlayBlur"] = "On", ["Ultrawide"] = "Auto (this monitor)", ["Window"] = "Fullscreen",
                ["Hdr"] = "On", ["FrameGen"] = "XeSS 2x", ["Resolution"] = "720p", ["FsrVersion"] = "3.1 (FSR 3)" };
            var overrides = Option.All.Where(o => o.Key.StartsWith("D_") || extra.ContainsKey(o.Key))
                .ToDictionary(o => o.Key, o => shell.Settings[o.Key]);
            foreach (var key in overrides.Keys)
                shell.Settings[key] = extra.ContainsKey(key) ? extra[key] : Option.ByKey[key].Values.Last();
            Click(Find<Button>(shell, "FullRendererPlay"));
            Assert(shell.Shade.Visibility == Visibility.Visible && !shell.Running, "Unsupported choices require consent.");
            await Shot(shell, "full-renderer-consent", 700, 520, 1.5);
            Assert(shell.DescriptionScroll.ScrollableHeight > 0 &&
                shell.Accept.TranslatePoint(new Point(0, shell.Accept.ActualHeight), shell.Root).Y < shell.Root.ActualHeight,
                $"Long disclosures keep the choices visible ({shell.DescriptionScroll.ScrollableHeight}, {shell.Dialog.RenderSize}, {shell.Root.RenderSize}).");
            shell.PadAction(Pad.Down);
            shell.Root.UpdateLayout();
            Assert(shell.DescriptionScroll.VerticalOffset > 0, "The D-pad can read the whole disclosure.");
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            foreach (var item in overrides) shell.Settings[item.Key] = item.Value;
            Click(Find<Button>(shell, "FullRendererNormal"));
            Assert(!shell.Running && shell.Current == Section.Overview && await shell.Flush() &&
                store.Load()["FullRenderer"] == "Off", "Returning to the ordinary renderer never starts a game.");
            shell.HideNotice();
            shell.Navigate(Section.Experiments);
        }
    }
}
