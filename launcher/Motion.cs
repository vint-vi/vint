using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Globalization;

namespace Vint.Launcher
{
    // The templates opt into these effects. Snap to the final state for reduced
    // motion, during layout before first paint, and in the offline UI harness.
    public static class MotionEffects
    {
        public static readonly DependencyProperty HighlightProperty = DependencyProperty.RegisterAttached(
            "Highlight", typeof(bool), typeof(MotionEffects), new PropertyMetadata(false, HighlightChanged));
        public static bool GetHighlight(DependencyObject element) => (bool)element.GetValue(HighlightProperty);
        public static void SetHighlight(DependencyObject element, bool value) => element.SetValue(HighlightProperty, value);

        public static readonly DependencyProperty RevealProperty = DependencyProperty.RegisterAttached(
            "Reveal", typeof(bool), typeof(MotionEffects), new PropertyMetadata(false, RevealChanged));
        public static bool GetReveal(DependencyObject element) => (bool)element.GetValue(RevealProperty);
        public static void SetReveal(DependencyObject element, bool value) => element.SetValue(RevealProperty, value);

        static DoubleAnimation Ease(double from, double to) => new DoubleAnimation(from, to, TimeSpan.FromMilliseconds(145))
        {
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut },
            FillBehavior = FillBehavior.Stop
        };

        static void HighlightChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            var layer = (UIElement)d;
            double from = layer.Opacity;
            double to = (bool)e.NewValue ? 1 : 0;
            layer.Opacity = to;
            layer.BeginAnimation(UIElement.OpacityProperty, layer.IsVisible && SystemParameters.ClientAreaAnimation
                ? Ease(from, to) : null);
        }

        static void RevealChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            var popup = (Popup)d;
            if ((bool)e.NewValue) popup.Opened += Reveal;
            else popup.Opened -= Reveal;
        }

        static void Reveal(object sender, EventArgs args)
        {
            var popup = (Popup)sender;
            if (!SystemParameters.ClientAreaAnimation || !SystemParameters.ComboBoxAnimation || popup.Child == null) return;
            var shift = new TranslateTransform();
            popup.Child.RenderTransform = shift;
            shift.BeginAnimation(TranslateTransform.YProperty, Ease(-6, 0));
            popup.Child.BeginAnimation(UIElement.OpacityProperty, Ease(.2, 1));
        }
    }

    internal partial class Shell
    {
        static void TrackRow(Grid panel)
        {
            // The transparent layer also catches the space between the labels and control.
            var hover = new Border { Background = new SolidColorBrush(Color.FromArgb(32,255,255,255)), Opacity = 0 };
            Grid.SetColumnSpan(hover, 2);
            Panel.SetZIndex(hover, -1);
            panel.Children.Add(hover);
            void Update() => MotionEffects.SetHighlight(hover, panel.IsMouseOver && !panel.IsKeyboardFocusWithin);
            panel.MouseEnter += (_, _) => Update();
            panel.MouseLeave += (_, _) => Update();
            panel.IsKeyboardFocusWithinChanged += (_, _) => Update();
        }

        ScrollViewer moving;
        double scrollStart, scrollGoal;
        readonly Stopwatch scrollTime = new Stopwatch();

        void SetupMotion()
        {
            // Preview at the viewer, before a closed combo or slider can consume the wheel.
            Scroll.PreviewMouseWheel += Wheel;
            DescriptionScroll.PreviewMouseWheel += Wheel;
            ((ScrollViewer)Nav.Parent).PreviewMouseWheel += Wheel;
            PreviewMouseDown += (_, _) => StopScroll();
            PreviewKeyDown += (_, _) => StopScroll();
            Closed += (_, _) => StopScroll();
        }

        internal static double WheelGoal(double current, double target, double limit, double viewport, int delta, int lines)
        {
            if (lines == 0 || delta == 0) return current;
            double step = (lines < 0 ? viewport : lines * 18.0) * delta / 120.0;
            // Preserve the remaining travel in a gesture. Reversing cancels it immediately.
            double start = (target - current) * step > 0 ? current : target;
            return Math.Max(0, Math.Min(limit, start - step));
        }

        void Wheel(object sender, MouseWheelEventArgs args)
        {
            var viewer = (ScrollViewer)sender;
            if (viewer.ScrollableHeight <= 0) return;
            args.Handled = true;
            var start = viewer.VerticalOffset;
            var goal = WheelGoal(start, moving == viewer ? scrollGoal : start,
                viewer.ScrollableHeight, viewer.ViewportHeight, args.Delta, SystemParameters.WheelScrollLines);
            StopScroll();
            if (goal == start) return;
            if (!viewer.IsVisible || !SystemParameters.ClientAreaAnimation)
            {
                viewer.ScrollToVerticalOffset(goal);
                return;
            }
            moving = viewer;
            scrollStart = start;
            scrollGoal = goal;
            scrollTime.Restart();
            CompositionTarget.Rendering += ScrollFrame;
        }

        void ScrollFrame(object sender, EventArgs args)
        {
            if (moving == null || !moving.IsVisible) { StopScroll(); return; }
            double remaining = Math.Max(0, 1 - scrollTime.Elapsed.TotalMilliseconds / 145);
            moving.ScrollToVerticalOffset(scrollGoal + (scrollStart - scrollGoal) * remaining * remaining * remaining);
            if (remaining == 0) StopScroll();
        }

        void StopScroll()
        {
            if (moving == null) return;
            CompositionTarget.Rendering -= ScrollFrame;
            moving = null;
            scrollTime.Stop();
        }

        // Buttons and fields reserve their own prompt space in the template.
        // The transparent layer remains for shoulder shortcuts and slider hints.
        Canvas padLayer;
        bool sonyPrompts;
        readonly Dictionary<Pad, (Border Frame, bool OnLight)> glyphs = new();

        internal Border PadGlyph(Pad key, bool onLight = false)
        {
            string label = key switch
            {
                Pad.Prev => sonyPrompts ? "L1" : "LB",
                Pad.Next => sonyPrompts ? "R1" : "RB",
                Pad.Search => sonyPrompts ? "Triangle" : "Y",
                Pad.Cancel => sonyPrompts ? "Circle" : "B",
                Pad.Select => sonyPrompts ? "Cross" : "A",
                Pad.Delete => sonyPrompts ? "Square" : "X",
                Pad.Start => sonyPrompts ? "Options" : "Menu",
                _ => "Adjust left or right"
            };
            string outline = key switch
            {
                Pad.Search when sonyPrompts => "M0,7.8 L4.5,0 9,7.8 Z",
                Pad.Cancel when sonyPrompts => "M0,4.2 A4.2,4.2 0 1 0 8.4,4.2 A4.2,4.2 0 1 0 0,4.2 Z",
                Pad.Select when sonyPrompts => "M0,0 L7.2,7.2 M0,7.2 L7.2,0",
                Pad.Delete when sonyPrompts => "M0,0 H7.4 V7.4 H0 Z",
                Pad.Start when sonyPrompts => "M0,1.5 L1.2,6 M4,0 V5 M8,1.5 L6.8,6",
                Pad.Start => "M0,0 H8 M0,3 H8 M0,6 H8",
                Pad.Left => "M3,0 L0,3 3,6 M7,0 L10,3 7,6",
                _ => null
            };

            // Draw the ring and the mark in one coordinate system. Rounding
            // them separately moves the centre at fractional display scales.
            bool shoulder = key == Pad.Prev || key == Pad.Next;
            double width = shoulder ? 26 : 18;
            const double height = 18, weight = 1.75, inset = weight / 2;
            var centre = new Point(width / 2, height / 2);
            // Light primary and selected buttons need a dark ring. Let
            // their own gradient or selection colour show through it.
            var accent = BrushOf(onLight ? "Paper" : "Accent");
            Geometry rim = shoulder
                ? new RectangleGeometry(new Rect(inset, inset, width - weight, height - weight), 3.5, 3.5)
                : new EllipseGeometry(centre, centre.X - inset, centre.Y - inset);
            var art = new DrawingGroup();
            art.Children.Add(new GeometryDrawing(onLight ? null : BrushOf("Paper"), new Pen(accent, weight), rim));

            GeometryDrawing mark;
            if (outline == null)
            {
                var face = new Typeface((FontFamily)FindResource("Kumbh"), FontStyles.Normal, FontWeights.Bold, FontStretches.Normal);
                var text = new FormattedText(label, CultureInfo.InvariantCulture, FlowDirection.LeftToRight, face, 11, accent, 1);
                mark = new GeometryDrawing(accent, null, text.BuildGeometry(new Point()));
            }
            else
            {
                var pen = new Pen(accent, 1.65) {
                    LineJoin = PenLineJoin.Round, StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round
                };
                mark = new GeometryDrawing(null, pen, Geometry.Parse(outline));
            }
            // Centre the actual ink, independent of bearings, baseline and
            // path origin. Lift the triangle slightly to balance its base.
            var ink = mark.Bounds;
            double lift = sonyPrompts && key == Pad.Search ? 0.55 : 0;
            var symbol = new DrawingGroup {
                Transform = new TranslateTransform(centre.X - ink.Left - ink.Width / 2, centre.Y - ink.Top - ink.Height / 2 - lift)
            };
            symbol.Children.Add(mark);
            art.Children.Add(symbol);
            var brush = new DrawingBrush(art) {
                ViewboxUnits = BrushMappingMode.Absolute, Viewbox = new Rect(0, 0, width, height)
            };
            brush.Freeze();
            var frame = new Border {
                Width = width, Height = height, Background = brush, IsHitTestVisible = false,
                UseLayoutRounding = false, SnapsToDevicePixels = false
            };
            AutomationProperties.SetName(frame, label);
            AutomationProperties.SetAutomationId(frame, "Pad" + key);
            return frame;
        }

        internal void PadPrompts(bool connected, bool sony, FrameworkElement focus = null)
        {
            if (padLayer != null && (!connected || sonyPrompts != sony))
            {
                foreach (var glyph in glyphs.Values) (glyph.Frame.Parent as Panel)?.Children.Remove(glyph.Frame);
                Root.Children.Remove(padLayer);
                Shortcut.Visibility = Shown(!mini && !Search.IsKeyboardFocusWithin && Search.Text.Length == 0);
                padLayer = null;
                glyphs.Clear();
            }
            if (!connected) return;
            if (padLayer == null)
            {
                sonyPrompts = sony;
                padLayer = new Canvas { IsHitTestVisible = false, ClipToBounds = true };
                Grid.SetColumnSpan(padLayer, Root.ColumnDefinitions.Count);
                Panel.SetZIndex(padLayer, 10);
                Root.Children.Add(padLayer);
            }
            Pad shown = 0;
            void Place(Pad key, FrameworkElement anchor, double x = 0, double y = 0)
            {
                if (anchor == null || anchor.Visibility != Visibility.Visible || !anchor.IsEnabled ||
                    !Root.IsAncestorOf(anchor) || anchor.ActualWidth == 0) return;
                Panel slot = anchor == SearchPanel ? PadSearchSlot : anchor is Control control
                    ? control.Template?.FindName("PadSlot", control) as Panel : null;
                bool onLight = anchor is ButtonBase button && button.Foreground is SolidColorBrush foreground &&
                    BrushOf("Paper") is SolidColorBrush paper && foreground.Color == paper.Color;
                if (!glyphs.TryGetValue(key, out var saved) || saved.OnLight != onLight)
                {
                    (saved.Frame?.Parent as Panel)?.Children.Remove(saved.Frame);
                    glyphs[key] = saved = (PadGlyph(key, onLight), onLight);
                }
                var glyph = saved.Frame;
                Panel parent = slot ?? (Panel)padLayer;
                if (glyph.Parent != parent)
                {
                    (glyph.Parent as Panel)?.Children.Remove(glyph);
                    parent.Children.Add(glyph);
                }
                if (slot != null)
                {
                    // Padding is measured inside the anchor, including for a narrow
                    // or scrolled button. No controller hint can cover adjacent text.
                    glyph.Margin = anchor == SearchPanel ? new Thickness(0)
                        : anchor is ComboBox || anchor is ToggleButton ? new Thickness(0,0,7,0)
                        : anchor is TextBox ? new Thickness(0,0,6,0)
                        : new Thickness(anchor == editorChoice || mini ? 4 : 8,0,0,0);
                }
                else
                {
                    Point point = anchor.TranslatePoint(new Point(x,y), Root);
                    if (Scroll.IsAncestorOf(anchor))
                    {
                        var top = Scroll.TranslatePoint(new Point(), Root).Y;
                        if (point.Y < top || point.Y + 18 > top + Scroll.ActualHeight) return;
                    }
                    glyph.Margin = new Thickness(0);
                    Canvas.SetLeft(glyph, Math.Max(1, Math.Min(Root.ActualWidth - glyph.Width - 1, Math.Round(point.X))));
                    Canvas.SetTop(glyph, Math.Round(point.Y));
                }
                shown |= key;
            }

            focus ??= Keyboard.FocusedElement as FrameworkElement;
            if (answer != null)
            {
                Place(Pad.Cancel, Cancel);
                focus ??= dialogFocus;
                if (editor != null)
                {
                    Place(Pad.Start, Accept);
                    Place(Pad.Delete, editorErase);
                    if (editorSpace != editorChoice) Place(Pad.Search, editorSpace);
                    if (editorShift != editorChoice) Place(Pad.Prev, editorShift);
                    if (editorSymbols != editorChoice) Place(Pad.Next, editorSymbols);
                    if (editorChoice is ListBox list)
                    {
                        if (list.SelectedIndex >= 0 && list.ItemContainerGenerator.ContainerFromIndex(list.SelectedIndex) is ListBoxItem item)
                            Place(Pad.Select, item, -22, item.ActualHeight / 2 - 9);
                    }
                    else if (editorChoice != null)
                        Place(Pad.Select, editorChoice, 0, editorChoice.ActualHeight / 2 - 9);
                }
            }
            else if (!Busy)
            {
                Shortcut.Visibility = Visibility.Collapsed;
                if (Search.Text.Length == 0) Place(Pad.Search, SearchPanel);
                if (Rail.ActualWidth >= 165)
                {
                    double top = Wordmark.TranslatePoint(new Point(), Rail).Y + Wordmark.ActualHeight / 2 - 9;
                    Place(Pad.Prev, Rail, Rail.ActualWidth - 82, top);
                    Place(Pad.Next, Rail, Rail.ActualWidth - 50, top);
                }
                else
                {
                    Place(Pad.Prev, Main, 10, 6);
                    Place(Pad.Next, Main, 40, 6);
                }
                var play = Current == Section.Overview ? overviewPlay : RailPlay;
                if (!Preparing) Place(Pad.Start, play);
            }
            if (focus != null && editor == null && focus != Cancel && focus != Search &&
                focus != RailPlay && focus != overviewPlay && (focus is ButtonBase || focus is TextBox || focus is ComboBox || focus is Slider))
            {
                Place(focus is Slider || focus is ComboBox ? Pad.Left : Pad.Select, focus,
                    -22, focus.ActualHeight / 2 - 9);
            }
            foreach (var pair in glyphs) pair.Value.Frame.Visibility = Shown((shown & pair.Key) != 0);
        }
    }
}
