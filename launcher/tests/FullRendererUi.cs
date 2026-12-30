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
            SetStatus(false, 30L << 30);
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
            var overrides = Option.All.Where(o => o.Key.StartsWith("D_")).ToDictionary(o => o.Key, o => shell.Settings[o.Key]);
            foreach (var key in overrides.Keys) shell.Settings[key] = Option.ByKey[key].Values.Last();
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
