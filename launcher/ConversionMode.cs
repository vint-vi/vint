using System.Windows.Automation;
using System.Windows.Controls;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        ComboBox conversionChoice;
        bool DirectMode => Settings["ConversionMode"] == "Direct";

        void DrawConversionMode()
        {
            var choice = conversionChoice = new ComboBox {
                Width = 144,
                ItemsSource = new[] { "Full", "Selective", "Direct" },
                SelectedItem = Settings["ConversionMode"],
                // PageHost handles temporary Busy states, including redraws
                // between choosing a game folder and finishing validation.
                IsEnabled = !Running
            };
            AutomationProperties.SetAutomationId(choice, "ConversionMode");
            AutomationProperties.SetName(choice, "Conversion mode");
            choice.PreviewMouseWheel += ForwardWheel;
            choice.SelectionChanged += (_, _) =>
            {
                if (Busy || Running || choice.SelectedItem is not string mode) return;
                if (Settings["ConversionMode"] == mode) return;
                bool keepFocus = choice.IsKeyboardFocusWithin || choice.IsDropDownOpen;
                Settings["ConversionMode"] = mode;
                ClearFullState();
                Changed();
                Draw(true);
                if (keepFocus && FullPage && IsActive) conversionChoice.Focus();
            };
            string description = Settings["ConversionMode"] switch {
                "Direct" => "Direct reads the game's archives as you play and may use more CPU time. Your earlier conversions stay in place.",
                "Selective" => "Selective reads CPU data from the original archives as you play. It saves space and may use more CPU time. Allow " + Space(RebuildBytes) + " for setup.",
                _ => "Full converts textures, geometry and CPU data before play. Allow " + Space(RebuildBytes) + " for setup. Switching modes keeps existing files."
            };
            Row("Conversion mode", description, choice);

            // Reader count affects the next texture pass only. A different
            // scheduling choice does not change any stored data or readiness.
            var readers = new ComboBox {
                Width = choice.Width, ItemsSource = new[] { "1", "2", "4", "8" },
                SelectedItem = Settings["TextureReaders"], IsEnabled = !Running && !DirectMode
            };
            AutomationProperties.SetAutomationId(readers, "TextureReaders");
            AutomationProperties.SetName(readers, "Texture readers");
            readers.PreviewMouseWheel += ForwardWheel;
            readers.SelectionChanged += (_, _) =>
            {
                if (Busy || Running || DirectMode || readers.SelectedItem is not string value || Settings["TextureReaders"] == value) return;
                Settings["TextureReaders"] = value;
                Changed();
            };
            Row("Texture readers", DirectMode ? "Direct skips texture conversion. Your reader count is saved for Full and Selective." : "Experimental. Use 1 for the default. Try 2 or 4 on an SSD to read several texture blocks at once. More readers may slow other disk activity. Applies on the next Prepare or Resume.", readers);
        }
    }
}
