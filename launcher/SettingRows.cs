using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Threading;

namespace Vint.Launcher
{
    internal sealed partial class FullRenderer
    {
        internal static string AutoPreset(Values view, Hardware hw)
        {
            var defaults = new Values(view) { ["UpscaleQuality"] = "Profile" };
            var option = Option.ByKey["UpscaleQuality"];
            return "Auto (" + option.Caption(FromNative(option, Output(defaults, hw).scale)) + ")";
        }

        internal static string Timing(Option option)
        {
            string field = SharedFields.TryGetValue(option.Key, out var shared)
                ? shared : TitleField(option.Key) ?? NativeField(option);
            // The launcher-only input, window, mod and startup policies are
            // passed when the next child process starts. No live IPC for these.
            return NativeGraphics.Timing(field) ?? (option.Key == "MenuGuide" ? "" : "Next launch");
        }
    }

    internal partial class Shell
    {
        readonly HashSet<string> expanded = new HashSet<string>(StringComparer.Ordinal);
        static string MoreId(Section page, string group) => page + "." + group;
        internal bool Expanded(Section page, string group) => expanded.Contains(MoreId(page, group));

        static readonly Values RowDefaults = Preferences.Defaults();

        bool ChangedFromDefault(Option option)
        {
            string value = Selected(option);
            if (option.Key.StartsWith("title.", StringComparison.Ordinal))
                return value != "Profile" && value != NativeGraphics.ProfileValue(option.Key, FullRenderer.Profile(nativeValues));
            if (FullRenderer.TitleField(option.Key) != null) return value != "Profile";
            return value != (RowDefaults.TryGetValue(option.Key, out var initial) ? initial : option.Values[0]);
        }

        // Keep controls in the same keyboard traversal order when the group
        // opens. The regular button works with Enter, Space and controller A.
        void MoreGroup(string group, Action draw, Func<int> count)
        {
            string id = MoreId(Current, group);
            bool open = expanded.Contains(id);
            var members = new List<UIElement>();
            Button toggle = null;
            void Refresh()
            {
                int changed = open ? 0 : count();
                string title = (open ? "Less" : "More") + (changed > 0 ? "  ·  " + changed + " changed" : "");
                toggle.Content = title + (open ? "  −" : "  +");
                AutomationProperties.SetName(toggle, title + " in " + group + (open ? ", expanded" : ", collapsed"));
                foreach (var member in members) member.Visibility = Shown(open);
            }
            toggle = ButtonFor("More", () =>
            {
                open = !open;
                if (open) expanded.Add(id); else expanded.Remove(id);
                Refresh();
            }, "TextButton");
            toggle.HorizontalAlignment = HorizontalAlignment.Left;
            toggle.Margin = new Thickness(0, 4, 0, 4);
            AutomationProperties.SetAutomationId(toggle, "More." + id);
            AutomationProperties.SetLiveSetting(toggle, AutomationLiveSetting.Polite);
            ContentStack.Children.Add(toggle);
            int index = ContentStack.Children.Count;
            draw();
            members.AddRange(ContentStack.Children.Cast<UIElement>().Skip(index));
            Refresh();
        }

        void ShowSettings(IGrouping<string, Option> group)
        {
            foreach (var row in group.Where(o => !o.More)) Setting(row);
            var extra = group.Where(o => o.More).ToArray();
            if (extra.Length != 0)
                MoreGroup(group.Key, () => { foreach (var row in extra) Setting(row); }, () => extra.Count(ChangedFromDefault));
        }

        internal void OpenSetting(Option option)
        {
            if (option.More && expanded.Add(MoreId(option.Page, option.Group)) && pages.ContainsKey(option.Page))
                pages[option.Page] = (pages[option.Page].Panel, null);
            Navigate(option.Page);
            var panel = ContentStack;
            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
            {
                if (closed || panel != ContentStack) return;
                var row = panel.Children.OfType<Grid>().FirstOrDefault(x => x.Tag is SettingRow r && r.Option == option);
                if (row == null) return;
                var target = ((SettingRow)row.Tag).Control;
                if (!target.IsEnabled) { row.Focusable = true; row.Focus(); }
                else if (!target.Focus()) target.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
                row.BringIntoView();
            }));
        }

        string DisabledReason(Option opt)
        {
            var s = DisplaySettings;
            bool fsr = FullRenderer.UsesFsr(s);
            switch (opt.Key)
            {
                case "UpscaleQuality": case "D_upscaler_sharpening": case "fsr4_model": case "FsrMasks":
                    return fsr ? null : "Select FSR to use this setting.";
                case "WeatherVariance":
                    return s["Weather"] == "Varied" ? null : "Choose Varied weather first.";
                case "RayRegeneration":
                    return fsr ? null : "Select FSR to use Ray Regeneration.";
                case "RayScope": case "RayRaw": case "RayResolution": case "RayRough":
                    if (!fsr || s["RayRegeneration"] != "On") return "Enable FSR Ray Regeneration first.";
                    if (opt.Key != "RayScope" && s["RayScope"] is "Glass" or "Water")
                        return "Beer needs reflections on opaque surfaces.";
                    if (opt.Key is "RayResolution" or "RayRough" && s["RayRaw"] != "On")
                        return "Turn on Beer raw reflections first.";
                    return null;
                case "OverlayBlur":
                    return s["OverlayOpacity"] == "100%" ? "Lower the background opacity to see blur." : null;
                case "HdrMapper": case "HdrPeak": case "HdrGame": case "HdrUi":
                    return s["Hdr"] == "Off" ? "Turn on HDR output or choose Auto." : null;
                case "first_person_fov":
                    return s["FirstPerson"] == "On" ? null : "Enable first-person view first.";
                default: return null;
            }
        }

        sealed class SettingRow
        {
            internal Option Option;
            internal FrameworkElement Control;
            internal TextBlock Description;
            internal string Help;
        }

        void UpdateRow(SettingRow row)
        {
            if (row.Option.Key == "UpscaleQuality" && row.Control is ComboBox presets &&
                presets.ItemsSource is string[] captions)
            {
                string automatic = FullRenderer.AutoPreset(DisplaySettings, Machine);
                if (captions[0] != automatic)
                {
                    int selected = presets.SelectedIndex;
                    captions[0] = automatic;
                    presets.Items.Refresh();
                    presets.SelectedIndex = selected;
                }
            }
            string reason = DisabledReason(row.Option);
            string timing = FullRenderer.Timing(row.Option);
            string help = reason ?? row.Help;
            row.Description.Text = help;
            row.Control.IsEnabled = reason == null;
            string detail = (reason == null ? "" : reason + " ") + row.Help +
                (timing == "" ? " Takes effect immediately." : " " + timing + ".");
            row.Control.ToolTip = detail;
            ToolTipService.SetShowOnDisabled(row.Control, true);
            AutomationProperties.SetHelpText(row.Control, detail);
            if (row.Control is Grid grid)
                foreach (var child in grid.Children.OfType<Control>())
                    AutomationProperties.SetHelpText(child, detail);
        }

        void RefreshDependencies()
        {
            foreach (var grid in ContentStack.Children.OfType<Grid>())
                if (grid.Tag is SettingRow row) UpdateRow(row);
        }
    }
}
