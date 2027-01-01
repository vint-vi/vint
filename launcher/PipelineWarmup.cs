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
                ? "Prepare Direct in System first."
                : "Prepare the game files in System first.";
            return null;
        }

        Button PipelineButton(string label, string style = null)
        {
            var button = ButtonFor(label, () => StartFull(FullAction.WarmPipelines), style);
            AutomationProperties.SetAutomationId(button, "WarmPipelines");
            var hint = PipelineHint();
            button.IsEnabled = !Running && hint == null;
            button.ToolTip = hint ?? "Compile previously seen graphics effects before playing.";
            ToolTipService.SetShowOnDisabled(button, true);
            return button;
        }

        void PipelineRow()
        {
            Row("Shader warmup", PipelineHint() ?? "Optional. Compile previously seen effects now to reduce interruptions during play.",
                PipelineButton("Warm up"));
        }
    }
}
