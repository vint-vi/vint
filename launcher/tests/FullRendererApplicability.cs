using System;
using System.Linq;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static async Task VerifyApplicability(Shell shell)
        {
            var hw = Radeon();
            var original = Preferences.Defaults();
            var baseline = FullRenderer.NativeOptions(original, hw);
            Assert(FullRenderer.Unsupported(original, hw).Length == 0,
                "An untouched profile needs no unsupported-setting confirmation.");

            var shared = new Values(original) { ["Extra"] = "vint_data_dir=example;vint_owned_addons=0" };
            Assert(FullRenderer.Unsupported(shared, hw).Length == 0, "Accept the save and add-on overrides.");
            shared["Extra"] += ";VINT_LOG=info";
            Assert(FullRenderer.Unsupported(shared, hw).Single().Contains("VINT_DATA_DIR"),
                "The save location does not hide unsupported switches.");

            // Exercise every exposed setting. The launcher and command-line
            // switches are covered separately from the native ini contract.
            int external = 0, forwarded = 0;
            foreach (var option in Option.All)
            {
                var key = option.Key;
                if (key is "MenuGuide" or "Window" or "Intro" or "Controls" or "Prompts" or "DsStrength" or "DsHaptics"
                    or "Theme" or "D_exposure"
                    or "Ultimate" or "VintageViceCity" or "ModMenu" or "FullRendererCustomMods" or "DirectDataMods")
                {
                    external++;
                    continue;
                }
                var source = new Values(original);
                if (key is "RayRaw" or "RayResolution" or "RayRough") source["RayRegeneration"] = "On";
                if (key is "RayResolution" or "RayRough") source["RayRaw"] = "On";
                var mapped = FullRenderer.NativeOptions(source, hw).Serialize();
                Assert(option.Values.Any(v => FullRenderer.NativeOptions(new Values(source) { [key] = v }, hw).Serialize() != mapped),
                    key + " has a working native mapping or must be explicitly classified.");
                forwarded++;
            }
            Console.WriteLine($"Full renderer options: {forwarded} affect native settings, {external} handled separately.");

            foreach (var choice in Option.ByKey["Ultrawide"].Values.Skip(2))
            {
                string size = choice.Split(' ')[0];
                var dimensions = size.Split('x');
                hw.Width = int.Parse(dimensions[0]);
                hw.Height = int.Parse(dimensions[1]);
                foreach (var selection in new[] { choice, "Auto (this monitor)" })
                {
                    var config = new Values(original) { ["Ultrawide"] = selection, ["FrameGen"] = "FSR 2x" };
                    var mapped = FullRenderer.NativeOptions(config, hw);
                    Assert(mapped["wide_output"] == size && mapped["upscaler"] == "fsr" && mapped["render_scale"] == "59" &&
                        FullRenderer.Unsupported(config, hw).Length == 0, "Built-in wide output " + selection + " on " + size);
                }
            }
            var wide = new Values(original) { ["Ultrawide"] = "5120x1440 (32:9)", ["UpscaleQuality"] = "Native" };
            var wanted = FullRenderer.NativeOptions(wide, hw);
            Assert(wanted["render_scale"] == "77" && FullRenderer.Unsupported(wide, hw).Any(n => n.Contains("77%")),
                "The full renderer must keep the rendered scene within 4096 lit pixels.");
            var saved = FullRenderer.MergeSettings("upscaler = native\nrender_scale = 100\nfps_cap = 75\n",
                new JavaScriptSerializer().Serialize(wanted), wanted);
            Assert(saved.Contains("upscaler = fsr") && saved.Contains("render_scale = 77") && saved.Contains("fps_cap = 75"),
                "Reject only incompatible native overrides and preserve unrelated F10 choices.");
            wide["Upscaler"] = "Off";
            Assert(FullRenderer.NativeOptions(wide, hw)["wide_output"] == "off" &&
                FullRenderer.Unsupported(wide, hw).Any(n => n.Contains("requires upscaling")), "Avoid an implicit provider switch.");
            hw.Width = 3840;
            hw.Height = 1620;
            wide["Ultrawide"] = "Auto (this monitor)";
            Assert(FullRenderer.NativeOptions(wide, hw)["wide_output"] == "off" &&
                FullRenderer.Unsupported(wide, hw).Any(n => n.Contains("monitor size")), "Only exact monitor matches are automatic.");

            shell.Navigate(Section.System);
            Assert(Find<ToggleButton>(shell, "Ultimate").IsEnabled && Find<ToggleButton>(shell, "VintageViceCity").IsEnabled,
                "Both content choices are available.");
            await Shot(shell, "native-system", 700, 520, 1.5);
            shell.Navigate(Section.Graphics);
            foreach (var option in Option.All.Where(o => o.Page == Section.Graphics && !o.Legacy))
            {
                ExpandSetting(shell, option.Key);
                var control = Find<Control>(shell, option.Key);
                bool dependent = option.Key is "RayScope" or "RayRaw" or "RayResolution" or "RayRough";
                Assert(control.IsEnabled || dependent && control.ToolTip != null,
                    "Graphics offers the row or explains its reflection dependency: " + option.Key);
            }
            await Shot(shell, "native-graphics-options", 1110, 768, 1);
            shell.Search.Text = "Vintage Vice City";
            await Task.Delay(160);
            Assert(Find<ToggleButton>(shell, "VintageViceCity").IsEnabled, "Search can edit the pack independently.");
        }
    }
}
