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
            string[] keys = { "Console", "Resolution", "FrameGen", "Upscaler", "UpscaleQuality", "FrameRate" };
            int columns = compact ? 2 : 3;
            for (int i = 0; i < columns; i++) quick.ColumnDefinitions.Add(new ColumnDefinition());
            for (int i = 0; i < keys.Length/columns; i++) quick.RowDefinitions.Add(new RowDefinition());
            for (int i = 0; i < keys.Length; i++)
            {
                var opt = Option.ByKey[keys[i]];
                var field = new StackPanel { Margin = new Thickness(6, i >= columns ? 15 : 0, 6,0) };
                var hint = LabelText(opt.Label, 13.5, "Muted", FontWeights.Medium);
                hint.Margin = new Thickness(0,0,0,8);
                field.Children.Add(hint);
                field.Children.Add(opt.Key == "FrameRate" ? RateEditor(opt) : (FrameworkElement)Choice(opt));
                AddTo(quick, field, i % columns, i / columns);
            }
            ContentStack.Children.Add(quick);
            var summary = new DockPanel { Margin = new Thickness(0, 15,0,0) };
            var picture = ButtonFor("Picture settings", () => Navigate(Section.Picture), "TextButton","Arrow",true);
            picture.Margin = new Thickness(10,0,-7,0);
            DockPanel.SetDock(picture, Dock.Right);
            summary.Children.Add(picture);
            launchSummary = LabelText("",13.5,"Muted",null,true);
            AutomationProperties.SetAutomationId(launchSummary, "LaunchSummary");
            UpdateSummary();
            var details = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            details.Children.Add(launchSummary);
            details.Children.Add(TimingLabel());
            summary.Children.Add(details);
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

        Button hustlerAll, runtimeRecommended, runtimeOff;

        static Option[] GroupOptions(string group) =>
            Option.All.Where(o => o.Page == Section.Experiments && o.Group == group).ToArray();

        void UpdateHustler()
        {
            string label = GroupOptions("Hustler-AMD").All(o => Settings[o.Key] == "On") ? "Disable all" : "Enable all";
            hustlerAll.Content = label;
            AutomationProperties.SetName(hustlerAll, label + " Hustler-AMD experiments");
        }

        void HustlerPreset()
        {
            hustlerAll = ButtonFor("", () =>
            {
                var options = GroupOptions("Hustler-AMD");
                string value = options.All(o => Settings[o.Key] == "On") ? "Off" : "On";
                foreach (var o in options) Settings[o.Key] = value;
                Changed();
                Draw(true);
            });
            AutomationProperties.SetAutomationId(hustlerAll, "HustlerAll");
            UpdateHustler();
            Row("All Hustler-AMD experiments", "Toggle just this group. The two stability options change the image. Your 4K core and display settings stay as configured.", hustlerAll);
        }

        // The first option under each caption in the Runtime section.
        static readonly Dictionary<string,string> RuntimeCaptions = new Dictionary<string,string>
        {
            ["RuntimeSubmission"] = "Scheduling and memory",
            ["RuntimeGeometry"] = "Faster shaders",
            ["RuntimeRecording"] = "Performance recordings",
            ["V8Structures"] = "Still being tested, off by default"
        };

        void UpdateRuntime()
        {
            var defaults = Preferences.Defaults();
            var options = GroupOptions("Runtime");
            bool recommended = options.All(o => Settings[o.Key] == defaults[o.Key]);
            runtimeRecommended.Content = recommended ? "Applied" : "Use recommended";
            runtimeRecommended.IsEnabled = !recommended;
            runtimeOff.IsEnabled = options.Any(o => Settings[o.Key] != "Off");
        }

        void RuntimePreset()
        {
            void Set(Func<Option,string> value)
            {
                foreach (var o in GroupOptions("Runtime")) Settings[o.Key] = value(o);
                Changed();
                Draw(true);
            }
            runtimeOff = ButtonFor("All off", () => Set(_ => "Off"), "TextButton");
            runtimeOff.Margin = new Thickness(0,0,12,0);
            AutomationProperties.SetAutomationId(runtimeOff, "RuntimeOff");
            AutomationProperties.SetName(runtimeOff, "Turn all Runtime options off");
            var defaults = Preferences.Defaults();
            runtimeRecommended = ButtonFor("", () => Set(o => defaults[o.Key]));
            AutomationProperties.SetAutomationId(runtimeRecommended, "RuntimeRecommended");
            AutomationProperties.SetName(runtimeRecommended, "Use recommended Runtime options");
            UpdateRuntime();
            var controls = new StackPanel { Orientation = Orientation.Horizontal };
            controls.Children.Add(runtimeOff);
            controls.Children.Add(runtimeRecommended);
            Row("Recommended options", "Changes only this section. Restart the game to apply.", controls);
        }

        void Caption(string text)
        {
            var caption = LabelText(text, 13.5, "Accent", FontWeights.SemiBold);
            caption.Margin = new Thickness(0,18,0,8);
            ContentStack.Children.Add(caption);
            Line();
        }

        // Links to each section, for pages too long to scan.
        void Contents(IEnumerable<string> groups)
        {
            var links = new WrapPanel { Margin = new Thickness(-7,-4,0,14) };
            foreach (var group in groups)
            {
                var link = ButtonFor(group, () =>
                {
                    var target = ContentStack.Children.OfType<FrameworkElement>().First(x => Equals(x.Tag, group));
                    Scroll.ScrollToVerticalOffset(target.TranslatePoint(new Point(), PageHost).Y);
                }, "TextButton");
                AutomationProperties.SetName(link, "Go to " + group);
                links.Children.Add(link);
            }
            ContentStack.Children.Add(links);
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
            var groups = Option.All.Where(o => o.Page == Current).GroupBy(o => o.Group).ToArray();
            if (Current == Section.Experiments) Contents(groups.Select(g => g.Key));
            foreach (var group in groups)
            {
                bool first = group == groups[0];
                Heading(group.Key, first ? ButtonFor("Reset page", () => Reset(Current), "TextButton", "Refresh") : null, first);
                ((FrameworkElement)ContentStack.Children[ContentStack.Children.Count - 1]).Tag = group.Key;
                Line();
                if (group.Key == "Runtime") RuntimePreset();
                if (group.Key == "Hustler-AMD") HustlerPreset();
                if (group.Key == "Hybrid native renderer") HybridPreset();
                foreach (var option in group)
                {
                    if (RuntimeCaptions.TryGetValue(option.Key, out var caption)) Caption(caption);
                    Setting(option);
                }
                if (Current == Section.System && group.Key == "Shaders") ShaderRows();
                if (Current == Section.System && group.Key == "Diagnostics") DiagnosticRows();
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
            var panel = new Grid { MinHeight = 64 };
            panel.ColumnDefinitions.Add(new ColumnDefinition());
            panel.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0,10,22,10) };
            text.Children.Add(LabelText(label,15,"Ink",FontWeights.SemiBold,true));
            TextBlock muted = null;
            if (!string.IsNullOrWhiteSpace(description))
            {
                muted = LabelText(description,13.5,warning ? "Error" : "Muted",null,true);
                muted.LineHeight = 18;
                muted.Margin = new Thickness(0,4,0,0);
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
            if (Current == option.Page && Current != Section.Mods)
            {
                if (Current == Section.Experiments)
                {
                    if (option.Group == "Hybrid native renderer") UpdateHybridPreset();
                    if (option.Group == "Runtime") UpdateRuntime();
                    if (option.Group == "Hustler-AMD") UpdateHustler();
                }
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
            if (plan.Upscaler == "FSR")
                up += " " + Option.ByKey["UpscaleQuality"].Caption(plan.Preset);
            if (plan.Upscaler == "FSR" && (Settings["Upscaler"] == "Off" || Settings["Upscaler"] == "Game"))
                up += " required by frame generation";
            string ray = plan.Env["VINT_RAY_REGENERATION"] == "1" ? "Ray Regeneration " +
                (plan.Env["VINT_RAY_SCOPE"] == "" ? "on" : "on (" + plan.Env["VINT_RAY_SCOPE"] + ")") : "Ray Regeneration off";
            launchSummary.Text = up + "   ·   " + generation + "   ·   " + ray;
        }
    }
}
