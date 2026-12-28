using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        static Visibility Shown(bool value) => value ? Visibility.Visible : Visibility.Collapsed;
        Style StyleOf(string key) => (Style)FindResource(key);
        Brush BrushOf(string key) => (Brush)FindResource(key);
        TextBlock LabelText(string value, double size = 14, string ink = "Ink", FontWeight? weight = null, bool wrap = false)
            => new TextBlock
            {
                Text = value, Foreground = BrushOf(ink), FontSize = size, FontWeight = weight ?? FontWeights.Normal,
                VerticalAlignment = VerticalAlignment.Center,
                TextWrapping = wrap ? TextWrapping.Wrap : TextWrapping.NoWrap, TextTrimming = TextTrimming.CharacterEllipsis
            };

        static StackPanel WithIcon(string icon, string label, double size, double gap, bool trail = false)
        {
            var row = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            var symbol = Art.Icon(icon, size);
            var title = new TextBlock { Text = label, VerticalAlignment = VerticalAlignment.Center };
            symbol.Margin = trail ? new Thickness(gap,0,0,0) : new Thickness(0,0,gap,0);
            if (trail) row.Children.Add(title);
            row.Children.Add(symbol);
            if (!trail) row.Children.Add(title);
            return row;
        }

        Button ButtonFor(string label, Action action, string style = null, string icon = null, bool trail = false)
        {
            var button = new Button { Content = icon == null ? label : (object)WithIcon(icon, label, 16, 8, trail) };
            if (style != null) button.Style = StyleOf(style);
            AutomationProperties.SetName(button, label);
            button.Click += (_, _) => action();
            return button;
        }

        void Heading(string text, Button action = null, bool first = false)
        {
            var panel = new DockPanel { Margin = new Thickness(0, first ? 0 : Current == Section.Overview ? 28 : 20, 0, 12) };
            if (action != null)
            {
                action.Margin = new Thickness(12,0,-7,0);
                DockPanel.SetDock(action, Dock.Right);
                panel.Children.Add(action);
            }
            var heading = LabelText(text, 25);
            heading.FontFamily = (FontFamily)FindResource("Display");
            panel.Children.Add(heading);
            ContentStack.Children.Add(panel);
        }

        void Line(int above = 0) => ContentStack.Children.Add(new Border
            { Background = BrushOf("Hairline"), Height = 1, Margin = new Thickness(0, above,0,0) });

        static void AddTo(Grid panel, UIElement item, int column, int row = 0)
        {
            Grid.SetColumn(item, column);
            Grid.SetRow(item, row);
            panel.Children.Add(item);
        }

        internal void Overview()
        {
            bool compact = twoColumns;
            bool ready = Game != null && EnginePresent;
            var header = new Grid();
            header.ColumnDefinitions.Add(new ColumnDefinition());
            header.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var info = new StackPanel
            {
                VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0,0,20,0)
            };
            var readiness = new StackPanel { Orientation = Orientation.Horizontal };
            var signal = Art.Icon("Dot", 15, Running ? "MochaBlue" : ready ? "MochaGreen" : "MochaPeach");
            signal.Margin = new Thickness(-2,0,7,0);
            readiness.Children.Add(signal);
            bool anonymous = Game != null && Game.Name == System.IO.Path.GetFileNameWithoutExtension(Game.Executable);
            string state = Running ? "RUNNING" : ready ? anonymous ? "LOCAL GAME" : "READY" : Game == null ? "SETUP" : "CHECK INSTALLATION";
            readiness.Children.Add(LabelText(state, 11.5, ready ? "Accent" : "Muted", FontWeights.Bold));
            info.Children.Add(readiness);
            var name = LabelText(Game == null ? "Connect your game" : anonymous && ready ? Running ? "Game in progress" : "Ready to play" : Game.Name,
                compact ? 28 : wide ? 40 : 35, "Ink", FontWeights.SemiBold);
            name.Margin = new Thickness(-1,9,0,7);
            name.ToolTip = Game?.Name;
            info.Children.Add(name);
            string location = Game == null ? "Select the folder with MicrosoftGame.Config." : Game.Directory;
            var path = new DockPanel();
            if (Game != null)
            {
                var folder = Art.Icon("Folder",17,"Muted");
                folder.Margin = new Thickness(0,1,8,0);
                DockPanel.SetDock(folder, Dock.Left);
                path.Children.Add(folder);
            }
            var pathText = LabelText(location, 14, "Muted", null, Game == null);
            pathText.ToolTip = location;
            path.Children.Add(pathText);
            info.Children.Add(path);
            var buttons = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            var play = ButtonFor(Running ? "Running" : Game == null ? "Choose game folder" : "Play game", Play, "Primary", Game == null ? "Folder" : "Play");
            play.ToolTip = "Ctrl Enter";
            play.Background = BrushOf("MochaPeach");
            play.Foreground = BrushOf("Paper");
            play.IsEnabled = !Running;
            play.MinWidth = compact ? 136 : 164;
            buttons.Children.Add(play);
            if (Game != null)
            {
                var change = ButtonFor("Change folder", PickGame, "TextButton");
                change.Margin = new Thickness(0,6,0,0);
                change.IsEnabled = !Running;
                buttons.Children.Add(change);
            }
            AddTo(header, info, 0);
            AddTo(header, buttons, 1);
            ContentStack.Children.Add(new Border
            {
                Background = BrushOf("Panel"), CornerRadius = new CornerRadius(0),
                Padding = compact ? new Thickness(20,18,20,18) : new Thickness(28,24,28,24),
                Child = header
            });

            Heading("Quick settings", ButtonFor("Display settings", () => Navigate(Section.Display), "TextButton", "Arrow", true));
            var quick = new Grid { Margin = new Thickness(-6,3,-6,0) };
            int columns = compact ? 2 : 4;
            for (int i = 0; i < columns; i++) quick.ColumnDefinitions.Add(new ColumnDefinition());
            for (int i = 0; i < 4/columns; i++) quick.RowDefinitions.Add(new RowDefinition());
            string[] keys = { "Resolution", "Upscaler", "UpscaleQuality", "FrameGen" };
            for (int i = 0; i < keys.Length; i++)
            {
                var opt = Option.ByKey[keys[i]];
                var field = new StackPanel { Margin = new Thickness(6, i >= columns ? 15 : 0, 6,0) };
                var hint = LabelText(opt.Label, 13.5, "Muted", FontWeights.Medium);
                hint.Margin = new Thickness(0,0,0,8);
                field.Children.Add(hint);
                field.Children.Add(Choice(opt));
                AddTo(quick, field, i % columns, i / columns);
            }
            ContentStack.Children.Add(quick);
            var cap = Option.ByKey["FrameRate"];
            var bar = new DockPanel { Margin = new Thickness(0,16,0,0) };
            var editor = RateEditor(cap);
            editor.Width = compact ? 210 : 280;
            DockPanel.SetDock(editor, Dock.Right);
            bar.Children.Add(editor);
            var details = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            details.Children.Add(LabelText(cap.Label, 14, "Ink", FontWeights.SemiBold));
            details.Children.Add(TimingLabel());
            bar.Children.Add(details);
            ContentStack.Children.Add(bar);
            var summary = new DockPanel { Margin = new Thickness(0, 15,0,0) };
            var picture = ButtonFor("Picture settings", () => Navigate(Section.Picture), "TextButton","Arrow",true);
            picture.Margin = new Thickness(10,0,-7,0);
            DockPanel.SetDock(picture, Dock.Right);
            summary.Children.Add(picture);
            launchSummary = LabelText("",13.5,"Muted",null,true);
            AutomationProperties.SetAutomationId(launchSummary, "LaunchSummary");
            UpdateSummary();
            summary.Children.Add(launchSummary);
            ContentStack.Children.Add(summary);
            Line(22);
            Heading("Hardware", ButtonFor("Detect again", Detect, "TextButton", "Refresh"));
            var system = new Grid { Margin = new Thickness(0,3,0,0) };
            system.ColumnDefinitions.Add(new ColumnDefinition());
            system.ColumnDefinitions.Add(new ColumnDefinition());
            system.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(compact ? 125 : 170) });
            void Spec(int col, string title, string value, string sub)
            {
                var stack = new StackPanel { Margin = new Thickness(0,0,col == 2 ? 0 : 20,0) };
                stack.Children.Add(LabelText(title,13.5,"Muted",FontWeights.Medium));
                var valueText = LabelText(value,15,"Ink",FontWeights.SemiBold);
                valueText.ToolTip = value;
                valueText.Margin = new Thickness(0,7,0,5);
                stack.Children.Add(valueText);
                stack.Children.Add(LabelText(sub,13,"Muted"));
                AddTo(system, stack, col);
            }
            Spec(0, "Graphics", Machine.Gpu, Machine.Vram > 0 ? Machine.Vram + " GB VRAM" : "VRAM unavailable");
            string cpu = System.Text.RegularExpressions.Regex.Replace(Machine.Cpu, @"\s+(\d+-Core )?Processor\s*$", "");
            Spec(1,"Processor", cpu, Machine.Threads + " threads" + (Machine.Ram > 0 ? "  ·  " + Machine.Ram + " GB RAM" : ""));
            Spec(2,"Primary display", Machine.Width + " × " + Machine.Height, Machine.Hdr ? "Windows HDR on" : "Windows HDR off");
            ContentStack.Children.Add(system);
        }

        Values beforeHybridCore;
        Button hybridPresetButton;

        void UpdateHybridPreset()
        {
            if (hybridPresetButton == null) return;
            bool applied = Preferences.HybridCore().All(p => Settings[p.Key] == p.Value);
            if (!applied) beforeHybridCore = null;
            var label = !applied ? "Apply" : beforeHybridCore == null ? "Applied" : "Undo";
            hybridPresetButton.Content = label;
            hybridPresetButton.IsEnabled = !applied || beforeHybridCore != null;
            AutomationProperties.SetName(hybridPresetButton, label + " 4K core preset");
        }

        Button runtimeV5Button;
        static IEnumerable<Option> RuntimeV5Options() =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Runtime V5" && o.Key != "V5Mode");

        void UpdateRuntimeV5()
        {
            string label = RuntimeV5Options().All(o => Settings[o.Key] == "On") ? "Disable all" : "Enable all";
            runtimeV5Button.Content = label;
            AutomationProperties.SetName(runtimeV5Button, label + " Runtime V5 experiments");
        }

        void RuntimeV5Preset()
        {
            runtimeV5Button = ButtonFor("", () =>
            {
                string value = RuntimeV5Options().All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in RuntimeV5Options()) Settings[o.Key] = value;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(runtimeV5Button, "RuntimeV5All");
            UpdateRuntimeV5();
            Row("All Runtime V5 experiments", "Only changes the seven switches below. Keeps your profiling mode and earlier settings unchanged. Restart the game to apply.", runtimeV5Button);
        }

        ComboBox runtimePreset;
        static readonly string[] PresetNames = { "Original runtime", "V2 baseline", "V7 reference",
            "V8 consolidated", "V8 rendering only", "V8 streaming only", "V8 all / V8 reference",
            "V9 consolidated", "V9 rendering only", "V9 streaming only", "V9 all", "V9 recommended" };

        static bool IsRuntime(Option o) => o.Page == Section.Experiments &&
            (o.Key == "RuntimeV1" || o.Group.StartsWith("Runtime V", StringComparison.Ordinal));

        static string PresetValue(Option o, int preset)
        {
            if (o.Key == "V5Mode") return "Lightweight";
            if (o.Key == "RuntimeV1" || preset == 0) return "Off";
            if (preset == 1) return o.Group == "Runtime V2" ? "On" : "Off";
            if (o.Group == "Runtime V9")
            {
                bool resources = o.Key == "V9Submission" || o.Key == "V9Landing" || o.Key == "V9Bursts";
                return preset >= 10 || (preset >= 7 && (o.Key == "V9Consolidate" ||
                    (preset == 8 && !resources && o.Key != "V9Profile") || (preset == 9 && resources))) ? "On" : "Off";
            }
            if (preset == 11 && (o.Key == "V8Cleanup" || o.Key == "V8Structures")) return "Off";
            if (o.Group != "Runtime V8")
                return new[] { "V3Compute", "V4Profile", "V5Structures", "V5Lighting" }.Contains(o.Key) ? "Off" : "On";
            bool streaming = new[] { "V8Bursts", "V8Detile", "V8Submission", "V8Cleanup" }.Contains(o.Key);
            bool rendering = !streaming && o.Key != "V8Consolidate" && o.Key != "V8Profile";
            return preset >= 6 || (preset >= 3 && o.Key == "V8Consolidate")
                || (preset == 4 && rendering) || (preset == 5 && streaming) ? "On" : "Off";
        }

        Button runtimeV9Button;
        static IEnumerable<Option> RuntimeV9Options() =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Runtime V9");

        void UpdateRuntimeV9()
        {
            string label = RuntimeV9Options().All(o => Settings[o.Key] == "On") ? "Disable all" : "Enable all";
            if (runtimePreset != null) runtimePreset.SelectedIndex = -1;
            runtimeV9Button.Content = label;
            AutomationProperties.SetName(runtimeV9Button, label + " Runtime V9 experiments");
        }

        void RuntimeV9Preset()
        {
            runtimeV9Button = ButtonFor("", () =>
            {
                string value = RuntimeV9Options().All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in RuntimeV9Options()) Settings[o.Key] = value;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(runtimeV9Button, "RuntimeV9All");
            UpdateRuntimeV9();
            Row("All Runtime V9 experiments", "Only changes the fourteen switches below. Keeps profiling mode and earlier settings unchanged. Restart the game to apply.", runtimeV9Button);
            var options = Option.All.Where(IsRuntime).ToArray();
            runtimePreset = new ComboBox { ItemsSource = PresetNames, Width = 190 };
            AutomationProperties.SetName(runtimePreset, "Runtime comparison preset");
            AutomationProperties.SetAutomationId(runtimePreset, "RuntimeV8Preset");
            runtimePreset.SelectedIndex = Array.FindIndex(PresetNames, name =>
                options.All(o => Settings[o.Key] == PresetValue(o, Array.IndexOf(PresetNames, name))));
            runtimePreset.PreviewMouseWheel += ForwardWheel;
            var apply = ButtonFor("Apply", () =>
            {
                int preset = runtimePreset.SelectedIndex;
                if (preset < 0) return;
                foreach (var o in options) Settings[o.Key] = PresetValue(o, preset);
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(apply, "RuntimeV8Apply");
            apply.IsEnabled = runtimePreset.SelectedIndex >= 0;
            runtimePreset.SelectionChanged += (_, _) => apply.IsEnabled = runtimePreset.SelectedIndex >= 0;
            var controls = new StackPanel { Orientation = Orientation.Horizontal };
            runtimePreset.Margin = new Thickness(0, 0, 8, 0);
            controls.Children.Add(runtimePreset);
            controls.Children.Add(apply);
            Row("Comparison preset", "Sets Runtime V1–V9 on this build. V9 comparisons bypass V8 structure reuse and cleanup. Restart to apply.", controls);
        }

        Button runtimeV8Button;
        static IEnumerable<Option> RuntimeV8Options() =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Runtime V8");

        void UpdateRuntimeV8()
        {
            string label = RuntimeV8Options().All(o => Settings[o.Key] == "On") ? "Disable all" : "Enable all";
            if (runtimePreset != null) runtimePreset.SelectedIndex = -1;
            runtimeV8Button.Content = label;
            AutomationProperties.SetName(runtimeV8Button, label + " Runtime V8 experiments");
        }

        void RuntimeV8Preset()
        {
            runtimeV8Button = ButtonFor("", () =>
            {
                string value = RuntimeV8Options().All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in RuntimeV8Options()) Settings[o.Key] = value;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(runtimeV8Button, "RuntimeV8All");
            UpdateRuntimeV8();
            Row("All Runtime V8 experiments", "Only changes the fourteen switches below. Keeps profiling mode and earlier settings unchanged. Restart the game to apply.", runtimeV8Button);
        }

        Button runtimeV7Button;
        static IEnumerable<Option> RuntimeV7Options() =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Runtime V7");

        void UpdateRuntimeV7()
        {
            string label = RuntimeV7Options().All(o => Settings[o.Key] == "On") ? "Disable all" : "Enable all";
            runtimeV7Button.Content = label;
            AutomationProperties.SetName(runtimeV7Button, label + " Runtime V7 experiments");
        }

        void RuntimeV7Preset()
        {
            runtimeV7Button = ButtonFor("", () =>
            {
                string value = RuntimeV7Options().All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in RuntimeV7Options()) Settings[o.Key] = value;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(runtimeV7Button, "RuntimeV7All");
            UpdateRuntimeV7();
            Row("All Runtime V7 experiments", "Only changes the twelve switches below. Keeps profiling mode and earlier settings unchanged. Restart the game to apply.", runtimeV7Button);
            void Comparison(string id, string title, string description, params string[] keys)
            {
                var button = ButtonFor("Apply", () =>
                {
                    foreach (var o in RuntimeV7Options()) Settings[o.Key] = keys.Contains(o.Key) ? "On" : "Off";
                    Changed();
                    Draw(true);
                });
                AutomationProperties.SetAutomationId(button, "RuntimeV7" + id);
                AutomationProperties.SetName(button, "Apply " + title);
                Row(title, description, button);
            }
            Comparison("Scheduling", "V7 scheduling only", "Enable submission, streaming, slots, buffers and pipeline prediction. Leave V7 shaders and sampling off.",
                "V7Submission", "V7Landing", "V7Slots", "V7Indexed", "V7Predictive");
            Comparison("Shaders", "V7 shaders only", "Enable just the six V7 rendering switches. Both presets keep earlier groups unchanged.",
                "V7Geometry", "V7Probes", "V7Gathers", "V7Opaque", "V7Glass", "V7Resolve");
        }

        Button runtimeV6Button;
        static IEnumerable<Option> RuntimeV6Options() =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Runtime V6");

        void UpdateRuntimeV6()
        {
            string label = RuntimeV6Options().All(o => Settings[o.Key] == "On") ? "Disable all" : "Enable all";
            runtimeV6Button.Content = label;
            AutomationProperties.SetName(runtimeV6Button, label + " Runtime V6 experiments");
        }

        void RuntimeV6Preset()
        {
            runtimeV6Button = ButtonFor("", () =>
            {
                string value = RuntimeV6Options().All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in RuntimeV6Options()) Settings[o.Key] = value;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(runtimeV6Button, "RuntimeV6All");
            UpdateRuntimeV6();
            Row("All Runtime V6 experiments", "Only changes the twelve switches below. Keeps profiling mode and earlier settings unchanged. Restart the game to apply.", runtimeV6Button);
        }

        Button runtimeV4Button;
        static IEnumerable<Option> RuntimeV4Options() =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Runtime V4");

        void UpdateRuntimeV4()
        {
            string label = RuntimeV4Options().All(o => Settings[o.Key] == "On") ? "Disable all" : "Enable all";
            runtimeV4Button.Content = label;
            AutomationProperties.SetName(runtimeV4Button, label + " Runtime V4 experiments");
        }

        void RuntimeV4Preset()
        {
            runtimeV4Button = ButtonFor("", () =>
            {
                string value = RuntimeV4Options().All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in RuntimeV4Options()) Settings[o.Key] = value;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(runtimeV4Button, "RuntimeV4All");
            UpdateRuntimeV4();
            Row("All Runtime V4 experiments", "Only changes the six switches below. Keeps V2 and V3 settings unchanged. Restart the game to apply.", runtimeV4Button);
        }

        Button runtimeV3Button;
        static IEnumerable<Option> RuntimeV3Options() =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Runtime V3");

        void UpdateRuntimeV3()
        {
            string label = RuntimeV3Options().All(o => Settings[o.Key] == "On") ? "Disable all" : "Enable all";
            runtimeV3Button.Content = label;
            AutomationProperties.SetName(runtimeV3Button, label + " Runtime V3 experiments");
        }

        void RuntimeV3Preset()
        {
            runtimeV3Button = ButtonFor("", () =>
            {
                string value = RuntimeV3Options().All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in RuntimeV3Options()) Settings[o.Key] = value;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(runtimeV3Button, "RuntimeV3All");
            UpdateRuntimeV3();
            Row("All Runtime V3 experiments", "Only changes the five switches below. Keeps V2 settings unchanged. Restart the game to apply.", runtimeV3Button);
        }

        Button runtimeV2Button;
        static IEnumerable<Option> RuntimeV2Options() =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Runtime V2");

        void UpdateRuntimeV2()
        {
            string label = RuntimeV2Options().All(o => Settings[o.Key] == "On") ? "Disable all" : "Enable all";
            runtimeV2Button.Content = label;
            AutomationProperties.SetName(runtimeV2Button, label + " Runtime V2 experiments");
        }

        void RuntimeV2Preset()
        {
            runtimeV2Button = ButtonFor("", () =>
            {
                string value = RuntimeV2Options().All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in RuntimeV2Options()) Settings[o.Key] = value;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(runtimeV2Button, "RuntimeV2All");
            UpdateRuntimeV2();
            Row("All Runtime V2 experiments", "Only changes the eight switches below. Leave Runtime V1 off for independent tests. Restart the game to apply.", runtimeV2Button);
        }

        Button hustlerButton;

        static IEnumerable<Option> HustlerOptions() =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == "Hustler-AMD");

        void UpdateHustler()
        {
            bool all = HustlerOptions().All(o => Settings[o.Key] == "On");
            string label = all ? "Disable all" : "Enable all";
            hustlerButton.Content = label;
            AutomationProperties.SetName(hustlerButton, label + " Hustler-AMD experiments");
        }

        void HustlerPreset()
        {
            hustlerButton = ButtonFor("", () =>
            {
                string target = HustlerOptions().All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in HustlerOptions()) Settings[o.Key] = target;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(hustlerButton, "HustlerAll");
            UpdateHustler();
            Row("All Hustler-AMD experiments", "Toggle just this group. The two stability options change the image. Your 4K core and display settings stay as configured.", hustlerButton);
        }

        void HybridPreset()
        {
            var preset = Preferences.HybridCore();
            var action = ButtonFor("Apply", () =>
            {
                if (beforeHybridCore != null)
                {
                    foreach (var p in beforeHybridCore) Settings[p.Key] = p.Value;
                    beforeHybridCore = null;
                }
                else
                {
                    beforeHybridCore = new Values();
                    foreach (var p in preset)
                    {
                        beforeHybridCore[p.Key] = Settings[p.Key];
                        Settings[p.Key] = p.Value;
                    }
                }
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(action, "HybridCore");
            hybridPresetButton = action;
            UpdateHybridPreset();
            Row("4K core preset", "Set the renderer options below to the combination tested at 4K on AMD. Display, frame rate and advanced overrides stay as configured.", action);
        }

        void SettingsPage()
        {
            var options = Option.All.Where(o => o.Page == Current);
            bool first = true;
            foreach (var group in options.GroupBy(o => o.Group))
            {
                Heading(group.Key, first ? ButtonFor("Reset page", () => Reset(Current), "TextButton", "Refresh") : null, first);
                first = false;
                Line();
                if (Current == Section.Experiments && group.Key == "Runtime V5") RuntimeV5Preset();
                if (Current == Section.Experiments && group.Key == "Runtime V9") RuntimeV9Preset();
                if (Current == Section.Experiments && group.Key == "Runtime V8") RuntimeV8Preset();
                if (Current == Section.Experiments && group.Key == "Runtime V7") RuntimeV7Preset();
                if (Current == Section.Experiments && group.Key == "Runtime V6") RuntimeV6Preset();
                if (Current == Section.Experiments && group.Key == "Runtime V4") RuntimeV4Preset();
                if (Current == Section.Experiments && group.Key == "Runtime V3") RuntimeV3Preset();
                if (Current == Section.Experiments && group.Key == "Runtime V2") RuntimeV2Preset();
                if (Current == Section.Experiments && group.Key == "Hybrid native renderer") HybridPreset();
                if (Current == Section.Experiments && group.Key == "Hustler-AMD") HustlerPreset();
                foreach (var option in group) Setting(option);
            }
        }

        void SearchResults()
        {
            var matches = Option.All.Where(o => o.Matches(Search.Text.Trim())).ToArray();
            if (matches.Length > 12)
            {
                Heading(matches.Length + " matching settings", first: true);
                var hint = LabelText("Type another word to narrow your search, or open a section.",14,"Muted",null,true);
                hint.Margin = new Thickness(0,0,0,17);
                ContentStack.Children.Add(hint);
                Line();
                foreach (var group in matches.GroupBy(o => o.Page))
                {
                    var section = group.Key;
                    string examples = string.Join(", ", group.Select(x => x.Label).Take(4)) + (group.Count() > 4 ? "…" : "");
                    Row(Label(section) + " (" + group.Count() + ")", examples,
                        ButtonFor("Open page", () => Navigate(section), "TextButton","Arrow",true));
                }
                return;
            }
            if (matches.Length == 0)
            {
                Heading("No matching settings", first: true);
                ContentStack.Children.Add(LabelText("Try a feature such as HDR, reflections or input.", 15, "Muted", null, true));
            }
            foreach (var group in matches.GroupBy(x => x.Page))
            {
                Heading(Label(group.Key), ButtonFor("Open page", () => Navigate(group.Key), "TextButton", "Arrow", true),
                    group.Key == matches[0].Page);
                Line();
                foreach (var opt in group) Setting(opt);
            }
        }

        TextBlock Row(string label, string description, FrameworkElement control, bool warning = false)
        {
            bool compact = Current == Section.Picture;
            var panel = new Grid { MinHeight = compact ? 45 : 64 };
            panel.ColumnDefinitions.Add(new ColumnDefinition());
            panel.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var pad = compact ? 3 : 10;
            var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0,pad,22,pad) };
            text.Children.Add(LabelText(label,15,"Ink",FontWeights.SemiBold,true));
            TextBlock muted = null;
            if (!string.IsNullOrWhiteSpace(description))
            {
                muted = LabelText(description,13.5,warning ? "Error" : "Muted",null,true);
                muted.LineHeight = compact ? 16 : 18;
                muted.Margin = new Thickness(0,compact ? 1 : 4,0,0);
                text.Children.Add(muted);
            }
            control.VerticalAlignment = VerticalAlignment.Center;
            panel.IsKeyboardFocusWithinChanged += (_, _) =>
            {
                bool focused = panel.IsKeyboardFocusWithin;
                panel.Background = focused ? BrushOf("FocusBand") : null;
                foreach (var child in text.Children.OfType<TextBlock>())
                    child.Foreground = BrushOf(focused ? "Paper" : child == text.Children[0] ? "Ink" : warning ? "Error" : "Muted");
                if (control is ToggleButton toggle)
                {
                    if (focused) toggle.Foreground = BrushOf("Paper");
                    else toggle.ClearValue(ForegroundProperty);
                }
                else if (control is Grid grid)
                    foreach (var child in grid.Children.OfType<TextBlock>())
                        child.Foreground = BrushOf(focused ? "Paper" : "Ink");
            };
            AddTo(panel, text,0);
            AddTo(panel, control,1);
            ContentStack.Children.Add(panel);
            Line();
            return muted;
        }

        void Setting(Option opt)
        {
            FrameworkElement control;
            if (opt.Key == "FrameRate")
            {
                control = RateEditor(opt);
                control.Width = twoColumns ? 210 : 270;
            }
            else if (opt.IsToggle)
            {
                var toggle = new ToggleButton { Style = StyleOf("Switch"), IsChecked = Settings[opt.Key] == "On" };
                toggle.Click += (_, _) => Edit(opt, toggle.IsChecked == true ? "On" : "Off");
                control = toggle;
            }
            else if (opt.IsSlider)
            {
                var grid = new Grid { Width = twoColumns ? 192 : 222 };
                grid.ColumnDefinitions.Add(new ColumnDefinition());
                grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(63) });
                var value = LabelText(opt.Caption(Settings[opt.Key]),14,"Ink",FontWeights.Medium);
                value.HorizontalAlignment = HorizontalAlignment.Right;
                var slider = new Slider { Maximum = opt.Values.Length - 1, Value = Array.IndexOf(opt.Values, Settings[opt.Key]),
                    SmallChange = 1, LargeChange = 1, IsSnapToTickEnabled = true, TickFrequency = 1 };
                AutomationProperties.SetName(slider, opt.Label);
                AutomationProperties.SetAutomationId(slider, opt.Key);
                slider.ValueChanged += (_, e) =>
                {
                    string next = opt.Values[(int)Math.Round(e.NewValue)];
                    value.Text = opt.Caption(next);
                    Edit(opt, next);
                };
                slider.PreviewMouseWheel += ForwardWheel;
                AddTo(grid, slider,0); AddTo(grid,value,1);
                control = grid;
            }
            else
            {
                control = Choice(opt);
                control.Width = twoColumns ? 192 : 222;
            }
            if (!opt.IsSlider)
            {
                AutomationProperties.SetName(control, opt.Label);
                AutomationProperties.SetAutomationId(control, opt.Key);
            }
            AutomationProperties.SetHelpText(control, opt.Help);
            bool missing = opt.Key == "RayRegeneration" && !HasDenoiser;
            string help = missing ? "Missing the denoiser DLL in bin\\fsr. Extract the complete VINT release to use this feature." : opt.Help;
            var description = Row(opt.Label, help, control, missing);
            if (opt.Key == "FrameRate")
            {
                var text = (StackPanel)description.Parent;
                text.Children.Add(TimingLabel());
            }
        }

        Action commitRate;
        TextBlock displayTiming, transientTiming;
        TextBlock CurrentTiming => Current == Section.Display ? displayTiming : transientTiming;
        TextBlock TimingLabel()
        {
            var timing = LabelText(new LaunchPlan(Files, Settings, Machine).Timing(), 13.5, "Muted", null, true);
            timing.Margin = new Thickness(0,4,0,0);
            AutomationProperties.SetAutomationId(timing, "FrameTiming");
            if (Current == Section.Display) displayTiming = timing;
            else transientTiming = timing;
            return timing;
        }

        Grid RateEditor(Option opt)
        {
            var grid = new Grid { ToolTip = opt.Help };
            grid.ColumnDefinitions.Add(new ColumnDefinition());
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(92) });
            var slider = new Slider { Minimum = 0, Maximum = 240, SmallChange = 1, LargeChange = 10,
                IsSnapToTickEnabled = true, TickFrequency = 1, Margin = new Thickness(0,0,10,0) };
            var input = new TextBox { TextAlignment = TextAlignment.Center, Padding = new Thickness(3,6,3,6) };
            AutomationProperties.SetName(slider, opt.Label);
            AutomationProperties.SetAutomationId(slider, opt.Key);
            AutomationProperties.SetName(input, "Displayed FPS cap");
            AutomationProperties.SetAutomationId(input, "FrameRateInput");
            AutomationProperties.SetHelpText(input, opt.Help);
            bool syncing = false;
            void ShowRate(string value, bool updateInput)
            {
                syncing = true;
                int fps = value == "Profile" ? 60 : value == "Uncapped" ? 0 : int.Parse(value);
                slider.Maximum = Math.Max(slider.Maximum, fps);
                slider.Value = fps;
                if (updateInput) input.Text = value == "Profile" ? "Auto" : value;
                input.ClearValue(Control.BorderBrushProperty);
                syncing = false;
            }
            ShowRate(Settings[opt.Key], true);
            slider.PreviewMouseWheel += ForwardWheel;
            void Commit()
            {
                if (commitRate != Commit) return;
                commitRate = null;
                var value = opt.Read(input.Text);
                if (value != null) Edit(opt, value);
                ShowRate(Settings[opt.Key], true);
                if (CurrentTiming != null) CurrentTiming.Text = new LaunchPlan(Files, Settings, Machine).Timing();
            }
            slider.ValueChanged += (_, e) =>
            {
                if (syncing) return;
                commitRate = null;
                var value = opt.Read(Math.Round(e.NewValue).ToString());
                ShowRate(value, true);
                Edit(opt, value);
            };
            input.GotKeyboardFocus += (_, _) => input.SelectAll();
            input.TextChanged += (_, _) =>
            {
                if (syncing) return;
                // A partially typed number must never reach the debounced INI writer.
                commitRate = Commit;
                var value = opt.Read(input.Text);
                if (value == null)
                {
                    input.BorderBrush = BrushOf("Error");
                    CurrentTiming.Text = "Enter 1–1000, 0 for Uncapped or Auto.";
                    return;
                }
                ShowRate(value, false);
                var preview = new Values(Settings) { [opt.Key] = value };
                CurrentTiming.Text = new LaunchPlan(Files, preview, Machine).Timing();
            };
            input.LostFocus += (_, _) => Commit();
            input.KeyDown += (_, e) =>
            {
                if (e.Key != Key.Enter && e.Key != Key.Escape) return;
                if (e.Key == Key.Escape) input.Text = Settings[opt.Key];
                Commit();
                input.SelectAll();
                e.Handled = true;
            };
            AddTo(grid, slider, 0);
            AddTo(grid, input, 1);
            return grid;
        }

        ComboBox Choice(Option opt)
        {
            var options = opt.Values.ToList();
            string value = Settings[opt.Key];
            if (!options.Contains(value)) options.Insert(1, value);
            var combo = new ComboBox();
            AutomationProperties.SetName(combo, opt.Label);
            AutomationProperties.SetAutomationId(combo, opt.Key);
            // Overview, search, and the full page share one selection and label set.
            combo.ItemsSource = options.Select(opt.Caption).ToArray();
            combo.SelectedIndex = options.IndexOf(value);
            combo.ToolTip = opt.Help;
            combo.SelectionChanged += (_, _) =>
            {
                if (combo.SelectedIndex >= 0) Edit(opt, options[combo.SelectedIndex]);
            };
            combo.PreviewMouseWheel += ForwardWheel;
            return combo;
        }

        void ForwardWheel(object sender, MouseWheelEventArgs args)
        {
            if (sender is ComboBox combo && combo.IsDropDownOpen) return;
            args.Handled = true;
            Scroll.ScrollToVerticalOffset(Scroll.VerticalOffset - args.Delta * 0.45);
        }

        void Edit(Option option, string next)
        {
            if (Settings[option.Key] == next) return;
            Settings[option.Key] = next;
            if (option.Key == "FrameRate" || option.Key == "FrameGen")
            {
                if (CurrentTiming != null) CurrentTiming.Text = new LaunchPlan(Files, Settings, Machine).Timing();
            }
            if (Current == Section.Overview) UpdateSummary();
            if (Current == option.Page)
            {
                if (Current == Section.Experiments && option.Group == "Hybrid native renderer")
                    UpdateHybridPreset();
                if (Current == Section.Experiments && option.Group == "Runtime V5") UpdateRuntimeV5();
                if (Current == Section.Experiments && IsRuntime(option) && runtimePreset != null) runtimePreset.SelectedIndex = -1;
                if (Current == Section.Experiments && option.Group == "Runtime V9") UpdateRuntimeV9();
                if (Current == Section.Experiments && option.Group == "Runtime V8") UpdateRuntimeV8();
                if (Current == Section.Experiments && option.Group == "Runtime V7") UpdateRuntimeV7();
                if (Current == Section.Experiments && option.Group == "Runtime V6") UpdateRuntimeV6();
                if (Current == Section.Experiments && option.Group == "Runtime V4") UpdateRuntimeV4();
                if (Current == Section.Experiments && option.Group == "Runtime V3") UpdateRuntimeV3();
                if (Current == Section.Experiments && option.Group == "Runtime V2") UpdateRuntimeV2();
                if (Current == Section.Experiments && option.Group == "Hustler-AMD")
                    UpdateHustler();
                pages[Current] = (ContentStack, PageStamp());
            }
            Changed();
        }

        TextBlock launchSummary;
        void UpdateSummary()
        {
            var plan = new LaunchPlan(Files, Settings, Machine);
            string up = plan.Upscaler switch
            {
                "FSR" => "FSR " + plan.Game["fsr_version"],
                "Game" => "Game renderer",
                "Off" => "Upscaling off",
                _ => plan.Upscaler
            };
            string generation = plan.Generation == "Off" ? "Frame generation off" :
                Option.ByKey["FrameGen"].Caption(plan.Generation) + " frame generation";
            if (plan.Upscaler == "FSR" || plan.Upscaler == "XeSS")
                up += " " + Option.ByKey["UpscaleQuality"].Caption(plan.Preset);
            if (plan.Upscaler == "FSR" && (Settings["Upscaler"] == "Off" || Settings["Upscaler"] == "Game"))
                up += " required by frame generation";
            string ray = plan.Env["VINT_RAY_REGENERATION"] == "1" ? "Ray Regeneration " +
                (plan.Env["VINT_RAY_SCOPE"] == "" ? "on" : "on (" + plan.Env["VINT_RAY_SCOPE"] + ")") : "Ray Regeneration off";
            launchSummary.Text = up + "   ·   " + generation + "   ·   " + ray;
        }
    }
}
