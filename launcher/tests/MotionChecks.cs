using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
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
            shell.PadPrompts(false, false);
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
            Assert(AutomationProperties.GetName(Prompt("Prev")) == "LB" &&
                AutomationProperties.GetName(Prompt("Search")) == "Y" &&
                !Prompt("Left").IsHitTestVisible, "Xbox prompts are local and leave controls clickable.");
            await Shot(shell, "overview-controller", 1110, 768, 1);
            Assert(shell.overviewPlay.IsAncestorOf(Prompt("Start")) && field.IsAncestorOf(Prompt("Left")) &&
                shell.SearchPanel.IsAncestorOf(Prompt("Search")) && shell.Shortcut.Visibility == Visibility.Collapsed,
                "Gamepad prompts use interior space without overlapping keyboard shortcuts.");
            shell.PadPrompts(true, true, field);
            Assert(AutomationProperties.GetName(Prompt("Prev")) == "L1" &&
                AutomationProperties.GetName(Prompt("Search")) == "Triangle", "A controller change updates the glyphs.");
            shell.PadPrompts(false, false);
            Assert(!Tree(shell.Root).OfType<Border>().Any(b => AutomationProperties.GetAutomationId(b) == "PadSearch"),
                "Disconnected controllers leave no prompts.");
        }
    }
}
