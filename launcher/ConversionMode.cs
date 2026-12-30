using System.Windows.Automation;
using System.Windows.Controls;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        ComboBox conversionChoice;

        void DrawConversionMode()
        {
            var choice = conversionChoice = new ComboBox {
                Width = 144,
                ItemsSource = new[] { "Full", "Selective" },
                SelectedIndex = Settings["ConversionMode"] == "Selective" ? 1 : 0,
                // PageHost handles temporary Busy states, including redraws
                // between choosing a game folder and finishing validation.
                IsEnabled = !Running
            };
            AutomationProperties.SetAutomationId(choice, "ConversionMode");
            AutomationProperties.SetName(choice, "Conversion mode");
            choice.PreviewMouseWheel += ForwardWheel;
            choice.SelectionChanged += (_, _) =>
            {
                if (Busy || Running || choice.SelectedIndex < 0) return;
                string mode = choice.SelectedIndex == 1 ? "Selective" : "Full";
                if (Settings["ConversionMode"] == mode) return;
                bool keepFocus = choice.IsKeyboardFocusWithin || choice.IsDropDownOpen;
                Settings["ConversionMode"] = mode;
                ClearFullState();
                Changed();
                Draw(true);
                if (keepFocus && FullPage && IsActive) conversionChoice.Focus();
            };
            Row("Conversion mode", "Full caches CPU data. Selective reads it from the original archives to save space and may increase CPU use during play. Switching keeps existing files. Rebuild to reclaim space.", choice);
        }
    }
}
