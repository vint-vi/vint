using System.Windows.Automation;
using System.Windows.Controls;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        string PipelineHint()
        {
            if (Game == null) return "Choose the game folder first.";
            if (!RendererPresent) return "Download the renderer first.";
            if (FullState?.CanWarm == false) return DirectMode
                ? "Prepare the Direct index in Renderer setup first."
                : "Prepare the archive pieces and textures in Renderer setup first.";
            return null;
        }

        Button PipelineButton(string label, string style = null)
        {
            var button = ButtonFor(label, () => StartFull(FullAction.WarmPipelines), style);
            AutomationProperties.SetAutomationId(button, "WarmPipelines");
            var hint = PipelineHint();
            button.IsEnabled = !Running && hint == null;
            button.ToolTip = hint ?? "Prepare recorded pipelines without starting the game.";
            ToolTipService.SetShowOnDisabled(button, true);
            return button;
        }

        void PipelineRow()
        {
            Row("Warm up pipelines", PipelineHint() ?? "Check shaders and build known pipelines without converting files or starting the game.",
                PipelineButton("Warm up"));
        }
    }
}
