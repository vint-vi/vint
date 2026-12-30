using System;
using System.Linq;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static bool DarkPrompt(Border frame)
        {
            var rim = (GeometryDrawing)((DrawingGroup)((DrawingBrush)frame.Background).Drawing).Children[0];
            return rim.Brush == null && rim.Pen.Brush is SolidColorBrush pen &&
                pen.Color == ((SolidColorBrush)frame.FindResource("Paper")).Color;
        }

        static async Task VerifyEditorPrompts(Shell shell)
        {
            await Shot(shell, "controller-keyboard", 700, 520, 1.5, () => shell.PadPrompts(true, true));
            Assert(shell.Dialog.ActualWidth > 460 && shell.PadContent.ActualHeight > 200,
                $"The keyboard stays inside the dialog ({shell.Dialog.RenderSize}, editor {shell.PadContent.RenderSize}).");
            var labels = Tree(shell.Root).OfType<Border>()
                .Where(b => b.Visibility == Visibility.Visible && AutomationProperties.GetAutomationId(b).StartsWith("Pad"))
                .Select(AutomationProperties.GetName).ToArray();
            Assert(new[] { "Cross", "Circle", "Square", "Options", "Triangle", "L1", "R1" }.All(labels.Contains),
                "The keyboard identifies type, cancel, erase and submit on the connected pad.");
            var keys = Tree(shell.PadContent).OfType<Button>().Where(b =>
                AutomationProperties.GetAutomationId(b).StartsWith("KeyboardKey")).ToArray();
            Assert(string.Concat(keys.Take(36).Select(b => b.Content.ToString())) ==
                "1234567890qwertyuiopasdfghjklzxcvbnm", "Console keyboard uses QWERTY rows.");
            Assert(Tree(shell.Accept).Any(x => AutomationProperties.GetAutomationId(x) == "PadStart") &&
                Tree(shell.Cancel).Any(x => AutomationProperties.GetAutomationId(x) == "PadCancel"),
                "Gamepad actions live inside dialog buttons.");
            Assert(DarkPrompt(Tree(shell.PadContent).OfType<Border>()
                .Single(b => AutomationProperties.GetAutomationId(b) == "PadSelect")),
                "The selected keyboard key has a contrasting prompt.");
            shell.PadPrompts(false, false);
        }

        static void VerifyGlyphs(Shell shell, bool sony)
        {
            foreach (var key in new[] { Pad.Prev, Pad.Next, Pad.Search, Pad.Cancel, Pad.Select, Pad.Delete, Pad.Start, Pad.Left })
            {
                var frame = shell.PadGlyph(key);
                var brush = (DrawingBrush)frame.Background;
                var art = (DrawingGroup)brush.Drawing;
                var rim = (GeometryDrawing)art.Children[0];
                var ink = art.Children[1].Bounds;
                bool shoulder = key == Pad.Prev || key == Pad.Next;
                double lift = sony && key == Pad.Search ? 0.55 : 0;
                Assert(frame.Width == (shoulder ? 26 : 18) && frame.Height == 18 &&
                    !frame.SnapsToDevicePixels && !frame.UseLayoutRounding && rim.Pen.Thickness >= 1.6 &&
                    (shoulder || rim.Geometry is EllipseGeometry), $"Vector controller rim and slot {key}.");
                Assert(!ink.IsEmpty && Math.Abs(ink.Left + ink.Width / 2 - frame.Width / 2) < 0.05 &&
                    Math.Abs(ink.Top + ink.Height / 2 - 9 + lift) < 0.05, $"Centred controller mark {key} (Sony={sony}).");
                if (key != Pad.Search) continue;
                foreach (double scale in new[] { 1, 1.25, 1.5, 2 })
                {
                    var visual = new DrawingVisual();
                    using (var dc = visual.RenderOpen()) dc.DrawRectangle(brush, null, new Rect(0, 0, 18, 18));
                    int size = (int)Math.Ceiling(18 * scale);
                    var bitmap = new RenderTargetBitmap(size, size, 96 * scale, 96 * scale, PixelFormats.Pbgra32);
                    bitmap.Render(visual);
                    var pixels = new uint[size * size];
                    bitmap.CopyPixels(pixels, size * 4, 0);
                    Assert(pixels.Count(p => (p >> 24) is > 0 and < 255) >= 8,
                        $"Antialiased circular edge at {scale}× (Sony={sony}).");
                }
            }
        }

        static async Task VerifyMotion(Shell shell)
        {
            Assert(Shell.WheelGoal(50, 70, 500, 200, -120, 3) == 124 &&
                Shell.WheelGoal(50, 70, 500, 200, 60, 3) == 23, "Scroll accumulates, reverses and respects partial wheel steps.");
            Assert(Shell.WheelGoal(25, 25, 110, 100, -120, -1) == 110 &&
                Shell.WheelGoal(25, 25, 110, 100, 120, 3) == 0 &&
                Shell.WheelGoal(25, 25, 110, 100, 120, 0) == 25, "Page scroll, bounds and disabled wheel scrolling.");
            var nav = shell.Nav.Children.OfType<Button>().Single(button => Equals(button.Tag, "Active"));
            var selected = (Border)nav.Template.FindName("Selected", nav);
            Assert(MotionEffects.GetHighlight(selected) && selected.Opacity == 1, "Sidebar selection works without animation.");
            var field = Find<ComboBox>(shell, "Console");
            var popup = (Popup)field.Template.FindName("PART_Popup", field);
            Assert(MotionEffects.GetReveal(popup), "The launcher dropdown uses the shared reveal.");
            Border Prompt(string id) => Tree(shell.Root).OfType<Border>().Single(b => AutomationProperties.GetAutomationId(b) == "Pad" + id);
            shell.PadPrompts(true, false, field);
            VerifyGlyphs(shell, false);
            Assert(AutomationProperties.GetName(Prompt("Prev")) == "LB" &&
                AutomationProperties.GetName(Prompt("Search")) == "Y" &&
                !Prompt("Left").IsHitTestVisible, "Xbox prompts are local and leave controls clickable.");
            Assert(DarkPrompt(Prompt("Start")) && !DarkPrompt(Prompt("Search")),
                "Dark outlines on the primary action and light outlines inside search.");
            await Shot(shell, "overview-controller", 1110, 768, 1);
            Assert(shell.overviewPlay.IsAncestorOf(Prompt("Start")) && field.IsAncestorOf(Prompt("Left")) &&
                shell.SearchPanel.IsAncestorOf(Prompt("Search")) && shell.Shortcut.Visibility == Visibility.Collapsed,
                "Gamepad prompts use interior space without overlapping keyboard shortcuts.");
            shell.PadPrompts(true, true, field);
            VerifyGlyphs(shell, true);
            Assert(AutomationProperties.GetName(Prompt("Prev")) == "L1" &&
                AutomationProperties.GetName(Prompt("Search")) == "Triangle", "A controller change updates the glyphs.");
            shell.PadPrompts(false, false);
            Assert(!Tree(shell.Root).OfType<Border>().Any(b => AutomationProperties.GetAutomationId(b) == "PadSearch"),
                "Disconnected controllers leave no prompts.");
        }
    }
}
