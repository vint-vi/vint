using System;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using System.Windows.Threading;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        // The harness never shows the window, so IsVisible is always false.
        // An expander collapses the row, not necessarily the control itself.
        static bool RowShown(Shell shell, string key)
        {
            DependencyObject current = Find<FrameworkElement>(shell, key);
            while (current != null && current != shell.ContentStack)
            {
                if (current is UIElement item && item.Visibility != Visibility.Visible) return false;
                current = VisualTreeHelper.GetParent(current);
            }
            return current == shell.ContentStack;
        }

        static void ExpandSetting(Shell shell, string key)
        {
            if (RowShown(shell, key)) return;
            var option = Option.All.Concat(NativeGraphics.Options).Single(o => o.Key == key);
            Find<Button>(shell, $"More.{option.Page}.{option.Group}").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            shell.Root.UpdateLayout();
            Assert(RowShown(shell, key), "More reveals " + key);
        }

        static void SetSwitch(Shell shell, string key, bool enabled)
        {
            var control = Find<ToggleButton>(shell, key);
            Assert(control.IsEnabled, "Can change " + key);
            if (control.IsChecked == enabled) return;
            control.IsChecked = enabled;
            control.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
        }

        static async Task VerifyMore(Shell shell)
        {
            var store = new Store(Path.Combine(scratch, "more", "package"));
            Directory.CreateDirectory(Path.Combine(store.Bin, "native"));
            File.WriteAllText(store.Engine, "Offline fixture");
            File.WriteAllText(Path.Combine(store.Bin, @"native\vint-native.exe"), "Offline fixture");
            File.WriteAllText(Path.Combine(store.Bin, @"native\amd_fidelityfx_denoiser_dx12.dll"), "Offline fixture");
            var s = store.Load();
            s["DsHaptics"] = "Auto";
            s["Upscaler"] = "FSR";
            s["FrameGen"] = "Off";
            s["FsrMasks"] = "Both";
            s["WeatherVariance"] = "High";
            store.Save(s);
            await shell.LoadState(store, store.Load(), Radeon());
            ComboBox Choice(string key) => Find<ComboBox>(shell, key);
            void Choose(string key, string value)
            {
                var list = Choice(key);
                Assert(list.IsEnabled && list.Items.Contains(value), "Available " + key + " choice " + value);
                list.SelectedItem = value;
            }
            void Enabled(bool expected, params string[] keys)
            {
                foreach (string key in keys)
                {
                    var control = Find<Control>(shell, key);
                    Assert(control.IsEnabled == expected, $"{key} enabled = {expected}");
                    if (!expected)
                    {
                        var owner = control is Slider ? VisualTreeHelper.GetParent(control) as FrameworkElement : control;
                        Assert(owner != null && !string.IsNullOrWhiteSpace(owner.ToolTip?.ToString()),
                            "Disabled controls explain their dependency: " + key);
                    }
                }
            }

            shell.Navigate(Section.Graphics);
            await Shot(shell, "more-closed", 1110, 768, 1);
            const string id = "More.Graphics.World", imposters = "title.imposters";
            var option = NativeGraphics.Options.Single(o => o.Key == imposters);
            Assert(option.Matches("Imposters") && option.Matches("Distant object stand-ins"),
                "Search accepts the old and new name.");
            Assert(RowShown(shell, "title.terrain") && !RowShown(shell, imposters) &&
                !RowShown(shell, "D_small_cull_threshold") && !RowShown(shell, "RayRegeneration"),
                "Graphics starts with primary options only.");
            var more = Find<Button>(shell, id);
            Assert(more.Focusable && !string.IsNullOrWhiteSpace(AutomationProperties.GetName(more)),
                "More has a focus target and an accessible name.");
            ExpandSetting(shell, imposters);
            Assert(RowShown(shell, "D_small_cull_threshold") && !RowShown(shell, "RayRegeneration"),
                "Expanding World leaves the other groups closed.");
            Assert((string)Choice(imposters).SelectedItem == "Auto (Medium)" &&
                !FullRenderer.NativeOptions(shell.Settings, Radeon()).ContainsKey(imposters),
                "Inherited detail shows the console level without pinning it.");
            Choose(imposters, "Ultra");
            shell.Navigate(Section.Picture);
            shell.Navigate(Section.Graphics);
            Assert(RowShown(shell, imposters) && (string)Choice(imposters).SelectedItem == "Ultra",
                "World stays open through navigation.");
            Find<Button>(shell, id).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            await Shot(shell, "more-changed", 680, 510, 1);
            more = Find<Button>(shell, id);
            string caption = AutomationProperties.GetName(more) + " " + more.Content + " " +
                string.Join(" ", Tree(more).OfType<TextBlock>().Select(t => t.Text));
            Assert(!RowShown(shell, imposters) && caption.IndexOf("1 changed", StringComparison.OrdinalIgnoreCase) >= 0,
                "Collapsed World counts the changed row.");
            shell.Search.Text = "Imposters";
            shell.Navigate(Section.Search);
            Assert(RowShown(shell, imposters), "A collapsed row remains searchable.");
            Find<Button>(shell, "Show." + option.Key).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            await Dispatcher.Yield(DispatcherPriority.ContextIdle);
            shell.Root.UpdateLayout();
            Assert(shell.Current == Section.Graphics && RowShown(shell, imposters) && Choice(imposters).Focusable &&
                (string)Choice(imposters).SelectedItem == "Ultra", "Opening a search result reveals its actual row.");
            await Shot(shell, "more-search", 1110, 768, 1);
            Choice(imposters).SelectedIndex = 0;
            Assert(!FullRenderer.NativeOptions(shell.Settings, Radeon()).ContainsKey(imposters),
                "Choosing Auto clears the explicit override.");
            ExpandSetting(shell, "RayRegeneration");
            Enabled(false, "RayScope", "RayRaw", "RayResolution", "RayRough");
            SetSwitch(shell, "RayRegeneration", true);
            Enabled(true, "RayScope", "RayRaw");
            SetSwitch(shell, "RayRaw", true);
            Enabled(true, "RayResolution", "RayRough");
            SetSwitch(shell, "RayRegeneration", false);
            Enabled(false, "RayScope", "RayRaw", "RayResolution", "RayRough");
            Assert(shell.Settings["RayRaw"] == "On", "Disabled Beer settings retain the player's choice.");

            shell.Navigate(Section.Display);
            Assert(!RowShown(shell, "present") && !RowShown(shell, "fsr4_model") &&
                !RowShown(shell, "HdrUi") && RowShown(shell, "HdrMapper"), "Display groups start closed.");
            ExpandSetting(shell, "FsrMasks");
            ExpandSetting(shell, "HdrGame");
            Assert(NativeGraphics.Timing("fps_cap") == "" && NativeGraphics.Timing("upscaler") == "After a short pause" &&
                NativeGraphics.Timing("anti_lag") == "Next launch", "Native timing distinguishes the three behaviours.");
            Assert(Choice("Upscaler").ToolTip.ToString().Contains("After a short pause") &&
                Find<ToggleButton>(shell, "AntiLag").ToolTip.ToString().Contains("Next launch"),
                "Timing remains available in help when the game is closed.");
            Choose("Upscaler", "Off");
            Enabled(false, "UpscaleQuality", "D_upscaler_sharpening", "fsr4_model", "FsrMasks");
            Choose("Upscaler", "FSR");
            Enabled(true, "UpscaleQuality", "D_upscaler_sharpening", "fsr4_model", "FsrMasks");
            Assert(shell.Settings["FsrMasks"] == "Both", "Disabling FSR retained the masks.");
            Choose("Hdr", "Off");
            Enabled(false, "HdrMapper", "HdrPeak", "HdrGame", "HdrUi");
            Choose("Hdr", "On");
            Enabled(true, "HdrMapper", "HdrPeak", "HdrGame", "HdrUi");

            shell.Navigate(Section.Picture);
            Assert(!RowShown(shell, "effect_heat_haze") && RowShown(shell, "Vignette"),
                "Only secondary camera settings are hidden.");
            Enabled(false, "WeatherVariance");
            Choose("Weather", "Varied");
            Enabled(true, "WeatherVariance");
            Assert((string)Choice("WeatherVariance").SelectedItem == "High", "Disabling variance preserves its level.");

            shell.Navigate(Section.Controls);
            if (NativeGraphics.Options.Any(o => o.Key == "first_person_fov"))
            {
                Enabled(false, "first_person_fov");
                SetSwitch(shell, "FirstPerson", true);
                Enabled(true, "first_person_fov");
                Assert(!RowShown(shell, "overlay_corner") && !RowShown(shell, "frame_log_key") &&
                    RowShown(shell, "game_language") && RowShown(shell, "subtitles"),
                    "Panels keep their secondary choices under More, languages remain visible.");
                ExpandSetting(shell, "overlay_corner");
                Enabled(true, "overlay_corner", "counter_size", "overlay_scale", "frame_log_key");
            }
            Choose("OverlayOpacity", "100%");
            Enabled(false, "OverlayBlur");
            Choose("OverlayOpacity", "80%");
            Enabled(true, "OverlayBlur");
            Assert(Find<ToggleButton>(shell, "DsHaptics").IsChecked == false && await shell.Flush() &&
                store.Load()["DsHaptics"] == "Auto", "An old Auto preference looks off and survives unrelated edits.");
            SetSwitch(shell, "DsHaptics", true);
            Assert(await shell.Flush() && store.Load()["DsHaptics"] == "On", "Explicit On enables haptics.");
            SetSwitch(shell, "DsHaptics", false);
            Assert(await shell.Flush() && store.Load()["DsHaptics"] == "Off", "Explicit Off replaces Auto.");
        }
    }
}
