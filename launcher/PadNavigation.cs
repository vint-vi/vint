using System;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        readonly PadReader controller = new PadReader();
        bool usingPad;
        Action<Pad> editor;
        ButtonBase dialogFocus;

        void SetupPad()
        {
            var timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(25) };
            Activated += (_, _) => timer.Start();
            void Stop() { timer.Stop(); controller.Dispose(); }
            Deactivated += (_, _) => Stop();
            Closed += (_, _) => Stop();
            timer.Tick += (_, _) =>
            {
                if (!IsActive || WindowState == WindowState.Minimized) { controller.Dispose(); return; }
                if (Settings == null || firstLoad) return;
                var action = controller.Poll();
                PadHint.Visibility = Shown(controller.Connected);
                string hint = controller.Sony ? "L1 / R1   Pages     Cross   Select     Circle   Back     Triangle   Search     Options   Play"
                    : "LB / RB   Pages     A   Select     B   Back     Y   Search     Menu   Play";
                if (PadHint.Text != hint) PadHint.Text = hint;
                if (action != 0) PadAction(action);
            };
        }

        void AnimatePanel(FrameworkElement panel, bool fadeOnly = false, bool closingPanel = false, Action done = null)
        {
            if (!IsVisible || !SystemParameters.ClientAreaAnimation) { done?.Invoke(); return; }
            var ease = new CubicEase { EasingMode = closingPanel ? EasingMode.EaseIn : EasingMode.EaseOut };
            Duration time = TimeSpan.FromMilliseconds(fadeOnly ? 130 : closingPanel ? 145 : 185);
            DoubleAnimation Motion(double start, double end) =>
                new DoubleAnimation(start,end,time) { EasingFunction = ease, FillBehavior = FillBehavior.Stop };
            var opacity = Motion(closingPanel ? 1 : 0, closingPanel ? 0 : 1);
            if (done != null) opacity.Completed += (_, _) => done();
            panel.BeginAnimation(OpacityProperty, opacity);
            if (fadeOnly) return;
            panel.RenderTransformOrigin = new Point(.5,.5);
            var scale = new ScaleTransform();
            var tilt = new SkewTransform();
            var group = new TransformGroup();
            group.Children.Add(scale); group.Children.Add(tilt);
            panel.RenderTransform = group;
            var zoom = Motion(closingPanel ? 1 : .96, closingPanel ? .96 : 1);
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, zoom);
            scale.BeginAnimation(ScaleTransform.ScaleYProperty, zoom);
            tilt.BeginAnimation(SkewTransform.AngleXProperty, Motion(closingPanel ? 0 : -2, closingPanel ? 2 : 0));
        }

        internal void PadAction(Pad action)
        {
            if (dialogClosing) return;
            if ((action & Pad.Cancel) != 0)
            {
                if (answer != null) EndDialog(false);
                else if (Current == Section.Search) EndSearch();
                else if (Current != Section.Overview) Navigate(Section.Overview);
                else CloseWindow.Focus();
                return;
            }
            if (editor != null) { editor(action); return; }
            if (answer != null)
            {
                ButtonBase[] choices = Guide.Visibility == Visibility.Visible ?
                    new ButtonBase[] { HideGuide, Cancel, Accept } : Skip.Visibility == Visibility.Visible ?
                    new ButtonBase[] { Cancel, Skip, Accept } : new ButtonBase[] { Cancel, Accept };
                var current = Keyboard.FocusedElement as ButtonBase;
                int index = Array.IndexOf(choices,current);
                if (index < 0) index = Math.Max(0,Array.IndexOf(choices,dialogFocus));
                if ((action & (Pad.Up | Pad.Left | Pad.Right | Pad.Down)) != 0)
                {
                    int delta = (action & (Pad.Up | Pad.Left)) != 0 ? -1 : 1;
                    dialogFocus = choices[(index + delta + choices.Length) % choices.Length];
                    dialogFocus.Focus();
                }
                else if (action.HasFlag(Pad.Select))
                {
                    if (choices[index] == HideGuide) HideGuide.IsChecked = HideGuide.IsChecked != true;
                    else if (choices[index] == Skip) EndSkipped();
                    else EndDialog(choices[index] == Accept);
                }
                return;
            }
            if (Busy || Settings == null) return;
            if ((action & Pad.Start) != 0) { usingPad = true; try { Play(); } finally { usingPad = false; } return; }
            if ((action & Pad.Search) != 0) { TypeWithPad(Search); return; }
            if ((action & (Pad.Prev | Pad.Next)) != 0)
            {
                int count = tabs.Count;
                Navigate((Section)(((int)(Current == Section.Search ? previous : Current) +
                    (action.HasFlag(Pad.Next) ? 1 : -1) + count) % count));
                ContentStack.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
                return;
            }
            var focus = Keyboard.FocusedElement as FrameworkElement;

            if (focus == null || !focus.IsVisible || !focus.IsEnabled || !IsKeyboardFocusWithin)
            {
                ContentStack.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
                return;
            }
            int horizontal = action.HasFlag(Pad.Left) ? -1 : action.HasFlag(Pad.Right) ? 1 : 0;
            int vertical = action.HasFlag(Pad.Up) ? -1 : action.HasFlag(Pad.Down) ? 1 : 0;
            if (horizontal != 0 && focus is Slider slider)
                slider.Value = Math.Min(slider.Maximum,Math.Max(slider.Minimum,slider.Value + horizontal*slider.SmallChange));
            else if (horizontal != 0 && focus is ComboBox combo) Step(combo, horizontal);
            else if (horizontal != 0 || vertical != 0)
            {
                bool next = horizontal + vertical > 0;
                focus.MoveFocus(new TraversalRequest(next ? FocusNavigationDirection.Next : FocusNavigationDirection.Previous));
                (Keyboard.FocusedElement as FrameworkElement)?.BringIntoView();
            }
            else if (action.HasFlag(Pad.Select))
            {
                usingPad = true;
                try
                {
                    if (focus is ToggleButton toggle)
                    {
                        toggle.IsChecked = toggle.IsChecked != true;
                        toggle.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                    }
                    else if (focus is Button button) button.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                    else if (focus is TextBox box) TypeWithPad(box);
                    else if (focus is ComboBox list) Step(list,1);
                }
                finally { usingPad = false; }
            }
        }

        internal static void Step(ComboBox list, int direction)
        {
            int n = list.Items.Count;
            if (n != 0) list.SelectedIndex = (list.SelectedIndex + direction + n) % n;
        }

        async void TypeWithPad(TextBox field)
        {
            string value = field.Text;
            int cursor = 0;
            const int columns = 10;
            const string chars = "1234567890abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ .,_-+=;:/\\|()[]{}@'\"!?<>%$#&*^~" + "`" + " ";
            var prompt = Ask(field == Search ? "Find a setting" : "Edit value",
                "D-pad to move  ·  A / Cross to type  ·  X / Square to erase  ·  Menu / Options to finish", "Done");
            var stack = new StackPanel();
            var display = LabelText(value,16);
            var grid = new UniformGrid { Columns = columns, Margin = new Thickness(0,8,0,0) };
            stack.Children.Add(display);
            stack.Children.Add(grid);
            PadContent.Content = stack;
            void Show()
            {
                display.Text = value.Length > 42 ? "…" + value.Substring(value.Length-42) : value + "▏";
                for (int i=0; i<grid.Children.Count; i++)
                {
                    var key = (TextBlock)grid.Children[i];
                    key.Background = i == cursor ? BrushOf("FocusBand") : Brushes.Transparent;
                    key.Foreground = BrushOf(i == cursor ? "Paper" : "Ink");
                }
            }
            foreach (var ch in chars)
            {
                var key = LabelText(ch == ' ' ? "␣" : ch.ToString(),15);
                key.TextAlignment = TextAlignment.Center;
                key.Height = 21;
                key.MouseLeftButtonDown += (_, _) => { value += ch; Show(); };
                grid.Children.Add(key);
            }
            Show();
            editor = action =>
            {
                if (action.HasFlag(Pad.Start)) { EndDialog(true); return; }
                if (action.HasFlag(Pad.Delete) && value.Length > 0) value = value.Remove(value.Length-1);
                else if (action.HasFlag(Pad.Select)) value += chars[cursor];
                else
                {
                    int delta = action.HasFlag(Pad.Up) ? -columns : action.HasFlag(Pad.Down) ? columns :
                        action.HasFlag(Pad.Left) ? -1 : action.HasFlag(Pad.Right) ? 1 : 0;
                    cursor = (cursor + chars.Length + delta) % chars.Length;
                }
                Show();
            };
            if (!await prompt) return;
            field.Text = field.MaxLength > 0 && value.Length > field.MaxLength ? value.Substring(0,field.MaxLength) : value;
            commitRate?.Invoke();
            field.Focus();
        }

        async Task<string> ChooseFolder(string title, string initial, bool import = false,
            string pattern = "*.ini", string accept = "Import")
        {
            if (!usingPad) return FolderPicker.Choose(this, title, initial);
            string path = Directory.Exists(initial) ? initial : "";
            var folders = new ListBox { Height = 190, DisplayMemberPath = "", FontSize = 14 };
            var prompt = Ask(title, "", import ? accept : "Use this folder");
            folders.SelectionChanged += (_, _) =>
                Accept.IsEnabled = import ? folders.SelectedItem is string entry && File.Exists(entry) : path.Length > 0;
            PadContent.Content = folders;
            void Browse(string next)
            {
                try
                {
                    var entries = next.Length == 0 ? Directory.GetLogicalDrives() :
                        Directory.GetDirectories(next).OrderBy(x => x, StringComparer.CurrentCultureIgnoreCase).ToArray();
                    if (import && next.Length != 0)
                        entries = Directory.GetFiles(next, pattern).OrderBy(x => x).Concat(entries).ToArray();
                    folders.ItemsSource = entries;
                    folders.SelectedIndex = 0;
                    path = next;
                    Accept.IsEnabled = import ? folders.SelectedItem is string entry && File.Exists(entry) : path.Length > 0;
                    Description.Text = (path.Length == 0 ? "Drives" : path) +
                        "\nA / Cross opens   ·   Left goes up   ·   Menu / Options selects";
                }
                catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
                { Description.Text = e.Message; }
            }
            Browse(path);
            editor = action =>
            {
                if (action.HasFlag(Pad.Start) && Accept.IsEnabled) EndDialog(true);
                else if (action.HasFlag(Pad.Left) && path.Length > 0) Browse(Directory.GetParent(path)?.FullName ?? "");
                else if ((action & (Pad.Select | Pad.Right)) != 0 && folders.SelectedItem is string folder)
                {
                    if (import && File.Exists(folder)) EndDialog(true);
                    else Browse(folder);
                }
                else if (folders.Items.Count > 0)
                {
                    folders.SelectedIndex = Math.Max(0,Math.Min(folders.Items.Count-1,folders.SelectedIndex +
                        (action.HasFlag(Pad.Up) ? -1 : action.HasFlag(Pad.Down) ? 1 : 0)));
                    folders.ScrollIntoView(folders.SelectedItem);
                }
            };
            if (!await prompt) return null;
            return import ? folders.SelectedItem as string : path;
        }
    }
}
