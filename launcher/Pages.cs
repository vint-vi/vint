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
                Text = value, Foreground = BrushOf(ink), FontSize = size, FontWeight = weight ?? FontWeights.Medium,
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
            var heading = LabelText(text, 27);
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

        internal Button overviewPlay;
        TextBlock setupSummary, setupName;
        Grid setupLink;
        UIElement setupRule;
        StackPanel setupStatus;

        // Keep focus, partial FPS input and open dropdowns intact across a quiet check.
        void RefreshOverview()
        {
            if (Current != Section.Overview || overviewPlay == null || setupLink == null) return;
            bool ready = Game != null && RendererPresent && FullReady;
            bool anonymous = Game != null && Game.Name == System.IO.Path.GetFileNameWithoutExtension(Game.Executable);
            setupStatus.Children.Clear();
            var signal = Art.Icon("Dot", 15, Running ? "MochaBlue" : ready ? "MochaGreen" : "MochaPeach");
            signal.Margin = new Thickness(-2,0,7,0);
            setupStatus.Children.Add(signal);
            string state = Preparing ? "PREPARING" : Running ? "RUNNING" : ready ? anonymous ? "LOCAL GAME" : "READY"
                : Game == null || RendererPresent ? "SETUP" : "RENDERER NEEDED";
            setupStatus.Children.Add(LabelText(state, 11.5, ready ? "Accent" : "Muted", FontWeights.Bold));
            setupName.Text = Game == null ? "Connect your game" : anonymous && ready ?
                Running && !Preparing ? "Game in progress" : "Ready to play" : Game.Name;
            setupSummary.Text = SetupLine();
            string caption = PlayCaption();
            overviewPlay.Content = WithIcon(Game == null ? "Folder" : "Play", caption, 16, 8);
            AutomationProperties.SetName(overviewPlay, caption);
            overviewPlay.IsEnabled = MainEnabled;
            setupRule.Visibility = setupLink.Visibility = Shown(Game != null && RendererPresent && !FullReady &&
                !Preparing && !CheckingFirst && MayPrepare);
        }

        internal void Overview()
        {
            bool compact = twoColumns;
            var header = new Grid();
            header.ColumnDefinitions.Add(new ColumnDefinition());
            header.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var info = new StackPanel
            {
                VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0,0,20,0)
            };
            setupStatus = new StackPanel { Orientation = Orientation.Horizontal };
            info.Children.Add(setupStatus);
            var name = setupName = LabelText("", compact ? 28 : wide ? 40 : 35, "Ink", FontWeights.SemiBold, true);
            name.Margin = new Thickness(-1,9,0,7);
            name.ToolTip = Game?.Name;
            info.Children.Add(name);
            string location = SetupLine();
            var line = setupSummary = LabelText(location, 14, "Muted", null, true);
            line.ToolTip = Game?.Directory;
            AutomationProperties.SetAutomationId(line, "SetupSummary");
            info.Children.Add(line);
            var buttons = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            var play = ButtonFor(Game == null && !Running ? "Choose game folder" : PlayCaption(), Play, "Primary", Game == null ? "Folder" : "Play");
            overviewPlay = play;
            play.ToolTip = "Ctrl Enter";
            play.Background = BrushOf("MochaPeach");
            play.Foreground = BrushOf("Paper");
            play.IsEnabled = !Running && !CheckingFirst;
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

            var setup = Row("Setup", "Review your cache folder and storage mode before preparing.",
                ButtonFor("Open setup", OpenFullRenderer, "TextButton", "Arrow", true));
            setupLink = (Grid)((StackPanel)setup.Parent).Parent;
            setupRule = ContentStack.Children[ContentStack.Children.Count - 1];
            RefreshOverview();
            Heading("Quick settings", ButtonFor("Display settings", () => Navigate(Section.Display), "TextButton", "Arrow", true));
            Line();
            foreach (string key in SettingLayout.Quick)
                Setting(Option.ByKey[key]);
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
            Line();
            void Spec(string title, string value, string sub)
            {
                var reading = LabelText(value, 15, "Ink", FontWeights.SemiBold, true);
                reading.MaxWidth = compact ? 224 : 345;
                reading.ToolTip = value;
                Row(title, sub, reading);
            }
            Spec("Graphics", Machine.Gpu, Machine.Vram > 0 ? Machine.Vram + " GB VRAM" : "VRAM unavailable");
            string cpu = System.Text.RegularExpressions.Regex.Replace(Machine.Cpu, @"\s+(\d+-Core )?Processor\s*$", "");
            Spec("Processor", cpu, Machine.Threads + " threads" + (Machine.Ram > 0 ? "  ·  " + Machine.Ram + " GB RAM" : ""));
            Spec("Primary display", Machine.Width + " × " + Machine.Height, Machine.Hdr ? "Windows HDR on" : "Windows HDR off");
        }

        void SettingsPage()
        {
            if (Current == Section.System) RendererPage();
            var groups = VisibleOptions.Where(o => o.Page == Current).GroupBy(o => o.Group).ToArray();
            foreach (var group in groups)
            {
                bool first = group == groups[0];
                if (first && Current == Section.Graphics) RendererHeading(group.Key);
                else
                {
                    Heading(group.Key, first ? ButtonFor("Reset page", () => Reset(Current), "TextButton", "Refresh") : null,
                        first && Current != Section.System);
                    Line();
                }
                ShowSettings(group);
            }
            if (Current == Section.Graphics)
            {
                ContentStack.Children.Add(LabelText("More experimental options are in F10 under Advanced.", 14, "Muted", wrap: true));
                ContentStack.Children.Add(ButtonFor("Reset page", () => Reset(Section.Graphics), "TextButton", "Refresh"));
            }
            if (Current == Section.System) SaveAndMaintenanceRows();
        }

        void SearchResults()
        {
            refreshQuality = null;
            var options = VisibleOptions;
            var matches = options.Where(o => o.Matches(Search.Text.Trim())).ToArray();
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
                        ButtonFor("Open page", () => OpenSetting(group.First()), "TextButton","Arrow",true));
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
                Heading(Label(group.Key), first: group.Key == matches[0].Page);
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
            text.Children.Add(LabelText(label,16,"Ink",FontWeights.SemiBold,true));
            TextBlock muted = null;
            if (!string.IsNullOrWhiteSpace(description))
            {
                muted = LabelText(description,14.5,warning ? "Error" : "Muted",null,true);
                muted.LineHeight = 21;
                muted.Margin = new Thickness(0,4,0,0);
                text.Children.Add(muted);
            }
            control.VerticalAlignment = VerticalAlignment.Center;
            // The selection border is painted behind the row, so focus cannot move its contents.
            var focus = new Border { Background = BrushOf("FocusBand"), BorderBrush = BrushOf("FocusEdge"),
                BorderThickness = new Thickness(1), Visibility = Visibility.Hidden, IsHitTestVisible = false };
            Grid.SetColumnSpan(focus, 2);
            panel.Children.Add(focus);
            panel.IsKeyboardFocusWithinChanged += (_, _) =>
            {
                bool focused = panel.IsKeyboardFocusWithin;
                focus.Visibility = focused ? Visibility.Visible : Visibility.Hidden;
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
            TrackRow(panel);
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
            else if (opt.IsToggle && opt.Read(Selected(opt)) != null)
            {
                string on = opt.Key == "FrameGen" ? "FSR 2x" : "On";
                var toggle = new ToggleButton { Style = StyleOf("Switch"), IsChecked = Selected(opt) == on };
                toggle.Click += (_, _) => Edit(opt, toggle.IsChecked == true ? on : "Off");
                control = toggle;
            }
            else if (opt.IsSlider && opt.Read(Selected(opt)) != null)
            {
                var grid = new Grid { Width = twoColumns ? 192 : 222 };
                grid.ColumnDefinitions.Add(new ColumnDefinition());
                grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(63) });
                var value = LabelText(opt.Caption(Selected(opt)),14,"Ink",FontWeights.Medium);
                value.HorizontalAlignment = HorizontalAlignment.Right;
                var slider = new Slider { Maximum = opt.Values.Length - 1, Value = Array.IndexOf(opt.Values, Selected(opt)),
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
                control = opt == AllQuality ? QualityControl() : Choice(opt);
                control.Width = twoColumns ? 192 : 222;
            }
            if (!opt.IsSlider || control is ComboBox)
            {
                AutomationProperties.SetName(control, opt.Label);
                AutomationProperties.SetAutomationId(control, opt.Key);
            }
            bool missing = opt.Key == "RayRegeneration" &&
                !System.IO.File.Exists(System.IO.Path.Combine(Files.Bin, "native", "amd_fidelityfx_denoiser_dx12.dll"));
            string help = missing ? "Missing the denoiser DLL in bin\\native." : opt.Help;
            string caution = NativeGraphics.Caution(FullRenderer.TitleField(opt.Key));
            if (caution.Length > 0) help += " " + caution + ".";
            control.ToolTip = help;
            AutomationProperties.SetHelpText(control, help);
            var description = Row(opt.Label, help, control, missing);
            var textPanel = (StackPanel)description.Parent;
            var row = new SettingRow { Option = opt, Description = description, Control = control, Help = help };
            ((Grid)textPanel.Parent).Tag = row;
            UpdateRow(row);
            if (Current == Section.Search)
            {
                var jump = ButtonFor("Show in " + Label(opt.Page), () => OpenSetting(opt), "TextButton", "Arrow", true);
                jump.HorizontalAlignment = HorizontalAlignment.Left;
                AutomationProperties.SetName(jump, "Show " + opt.Label + " in " + Label(opt.Page));
                AutomationProperties.SetAutomationId(jump, "Show." + opt.Key);
                textPanel.Children.Add(jump);
            }
            string timing = FullRenderer.Timing(opt);
            if (Running && timing.Length > 0)
                textPanel.Children.Add(LabelText(timing, 12, "Dim", FontWeights.SemiBold));
            if (opt.Key == "FrameRate" && Current != Section.Overview)
            {
                var text = (StackPanel)description.Parent;
                text.Children.Add(TimingLabel());
            }
        }

        Action commitRate;
        TextBlock displayTiming, transientTiming;
        TextBlock CurrentTiming => Current == Section.Display ? displayTiming : transientTiming;
        string TimingText(Values values)
        {
            return FullRenderer.Generate(values) ? "FSR 2× requested. F9 shows the active version and extra frames."
                : "Frame generation off.";
        }

        TextBlock TimingLabel()
        {
            var timing = LabelText(TimingText(DisplaySettings), 13.5, "Muted", null, true);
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
            var rateColumn = new ColumnDefinition();
            grid.ColumnDefinitions.Add(rateColumn);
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
                double fps = value == "Uncapped" ? 0 : double.TryParse(value, System.Globalization.NumberStyles.AllowDecimalPoint,
                    System.Globalization.CultureInfo.InvariantCulture, out var cap) && cap >= 0 && cap <= 1000 ? cap : 60;
                slider.Maximum = Math.Max(slider.Maximum, fps);
                slider.Value = fps;
                bool recommended = updateInput && value is "Profile" or "60";
                rateColumn.Width = new GridLength(recommended ? 155 : 92);
                if (updateInput) input.Text = recommended ? opt.Caption(value) : value;
                input.ClearValue(Control.BorderBrushProperty);
                syncing = false;
            }
            ShowRate(Selected(opt), true);
            slider.PreviewMouseWheel += ForwardWheel;
            string EditableCap(string text)
            {
                if (int.TryParse(text, out int rate) && rate > 0 && rate < 20) return null;
                return opt.Read(text);
            }
            void Commit()
            {
                if (commitRate != Commit) return;
                commitRate = null;
                var value = EditableCap(input.Text);
                if (value != null) Edit(opt, value);
                ShowRate(Selected(opt), true);
                if (CurrentTiming != null) CurrentTiming.Text = TimingText(DisplaySettings);
            }
            slider.ValueChanged += (_, e) =>
            {
                if (syncing) return;
                commitRate = null;
                double rate = Math.Round(e.NewValue);
                if (rate > 0 && rate < 20) rate = e.OldValue >= 20 ? 0 : 20;
                var value = opt.Read(rate.ToString());
                ShowRate(value, true);
                Edit(opt, value);
            };
            input.GotKeyboardFocus += (_, _) => input.SelectAll();
            input.TextChanged += (_, _) =>
            {
                if (syncing) return;
                pendingPlay = false;
                // A partially typed number must never reach the debounced INI writer.
                commitRate = Commit;
                var value = EditableCap(input.Text);
                if (value == null)
                {
                    input.BorderBrush = BrushOf("Error");
                    if (CurrentTiming != null) CurrentTiming.Text = "Enter 20–1000 or 0 for Uncapped.";
                    return;
                }
                ShowRate(value, false);
                var preview = new Values(DisplaySettings) { [opt.Key] = value };
                if (CurrentTiming != null) CurrentTiming.Text = TimingText(preview);
            };
            input.LostFocus += (_, _) => Commit();
            input.KeyDown += (_, e) =>
            {
                if (e.Key != Key.Enter && e.Key != Key.Escape) return;
                if (e.Key == Key.Escape) input.Text = Selected(opt);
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
            string value = Selected(opt);
            string field = FullRenderer.TitleField(opt.Key);
            if (opt.Key == "Console") options.Insert(1, "PS5");
            if (field != null)
            {
                options.Insert(1, "title");
                options.AddRange(NativeGraphics.Choices(field).Except(options).ToArray());
            }
            if (opt.Key.StartsWith("title.", StringComparison.Ordinal)) field = opt.Key;
            bool extra = !options.Contains(value);
            if (extra) options.Insert(1, value);
            var combo = new ComboBox();
            AutomationProperties.SetName(combo, opt.Label);
            AutomationProperties.SetAutomationId(combo, opt.Key);
            // Overview, search, and the full page share one selection and label set.
            string Caption(string choice)
            {
                if (extra && choice == value && opt.Read(value) == null) return value;
                if (choice == "Profile" && opt.Key == "UpscaleQuality") return FullRenderer.AutoPreset(DisplaySettings, Machine);
                if (choice == "Profile" && opt.Key == "Resolution")
                    return "Auto (" + (Machine.Height >= 2160 ? "2160p" : Machine.Height >= 1440 ? "1440p" : "1080p") + ")";
                if (choice == "Profile" && opt.Key == "Upscaler") return "Auto (FSR 4)";
                if (field != null && choice == "title") return "Game default";
                if (choice == "Profile" && field != null)
                {
                    string level = NativeGraphics.ProfileValue(field, FullRenderer.Profile(nativeValues));
                    return "Auto (" + (level == "title" ? "Game default" : opt.Caption(level)) + ")";
                }
                return opt.Caption(choice);
            }
            combo.ItemsSource = options.Select(Caption).ToArray();
            combo.SelectedIndex = options.IndexOf(value);
            combo.ToolTip = opt.Help;
            combo.SelectionChanged += (_, _) =>
            {
                if (combo.SelectedIndex < 0) return;
                string next = options[combo.SelectedIndex];
                if (extra && next == value && opt.Read(next) == null) return;
                Edit(opt, next);
                if (extra && next != value && opt.Read(value) == null && opt.Key != "Console")
                {
                    // Drop the display-only F10 item once the user replaces it.
                    if (pages.ContainsKey(Current)) pages[Current] = (ContentStack, null);
                    Draw(true);
                }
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
            if (Selected(option) == next) return;
            if (option.Key == "Console")
            {
                ApplyConsole(next);
                return;
            }
            if (FullRenderer.NativeOnly(option.Key))
            {
                SetNativeSetting(option.Key, next);
                RefreshDependencies();
                if (next == "Profile") Draw(true);
                else refreshQuality?.Invoke();
                return;
            }
            bool local = FullRenderer.LocalTitleOption(option.Key);
            if (!local) Settings[option.Key] = next;
            FullRenderer.RecordEdit(Settings, option.Key, local ? next : null);
            ProjectNative();
            if (local && (Current == Section.Graphics || Current == Section.Search)) refreshQuality?.Invoke();
            if (option.Key == "FrameRate" || option.Key == "FrameGen")
            {
                if (CurrentTiming != null) CurrentTiming.Text = TimingText(DisplaySettings);
            }
            RefreshDependencies();
            if (Current == Section.Overview) UpdateSummary();
            if (Current == option.Page && Current != Section.Mods && Current != Section.System)
                pages[Current] = (ContentStack, PageStamp());
            Changed();
        }

        TextBlock launchSummary;
        void UpdateSummary()
        {
            string scaling = FullRenderer.Generate(DisplaySettings) ? "FSR 4" : DisplaySettings["Upscaler"] switch
            {
                "Off" => "Upscaling off", "Game" => "Game renderer", _ => "FSR 4"
            };
            if (setupSummary != null) setupSummary.Text = SetupLine();
            launchSummary.Text = scaling + "  ·  " + DisplaySettings["FgScheduler"] + " pacing";
        }
    }
}
