using System;
using System.IO;
using System.Linq;

namespace Vint.Launcher
{
    // Lets XeSS generate three or four pictures on cards Intel limits to 2x.
    // OptiScaler takes XeSS frame generation in and out, and the MFG Unlocker
    // plugin lifts the limit. Upscaling stays with VINT.
    // A managed installation is identified by the saved INI digest and the
    // bundled DLL. Never adopt, replace or remove a player's own installation.
    internal static class OptiScaler
    {
        static string Digest(string file) => PersonalBuild.Hash(file);

        internal static void Configure(Store store, LaunchPlan plan)
        {
            string src = Path.Combine(store.Root, "optiscaler");
            string bundled = Path.Combine(src, "OptiScaler.dll");
            string dll = Path.Combine(store.Bin, "winmm.dll");
            string ini = Path.Combine(store.Bin, "OptiScaler.ini");
            string marker = Path.Combine(store.Bin, "OptiScaler.vint");
            bool enable = plan?.UseOpti == true;
            if (!enable && !File.Exists(marker)) return;
            Paths.CheckOutput(store.Bin);
            bool managed = File.Exists(marker) && File.Exists(ini)
                && string.Equals(Store.ReadOptional(marker).Trim(), Digest(ini), StringComparison.OrdinalIgnoreCase)
                && (!File.Exists(dll) || File.Exists(bundled) && Digest(dll) == Digest(bundled));
            if (!managed && (File.Exists(dll) || File.Exists(ini) || File.Exists(marker)))
                throw new IOException(@"An existing OptiScaler setup in bin needs attention. Back it up and move winmm.dll, OptiScaler.ini and OptiScaler.vint out of bin before using managed generation.");
            if (!enable)
            {
                File.Delete(dll);
                File.Delete(ini);
                File.Delete(marker);
                return;
            }
            if (!File.Exists(bundled) || !File.Exists(Path.Combine(src, "OptiScaler.ini")))
                throw new IOException("Extract the complete OptiScaler folder or choose a different generator.");

            string count = (int.Parse(plan.Env["VINT_XESS_FG"]) - 1).ToString();
            var keys = new Values
            {
                ["Upscalers.Dx12Upscaler"] = "ffx",
                ["Spoofing.Dxgi"] = "false", ["Spoofing.StreamlineSpoofing"] = "false",
                ["Log.LogToFile"] = "false", ["Menu.ShortcutKey"] = "0x24",
                ["FrameGen.Enabled"] = "true", ["FrameGen.FGInput"] = "xefg",
                ["FrameGen.FGOutput"] = "xefg",
                ["Inputs.EnableFsr2Inputs"] = "false", ["Inputs.EnableFsr3Inputs"] = "false",
                ["Plugins.LoadAsiPlugins"] = "true",
                ["Libraries.FfxDx12Path"] = @"fsr\amd_fidelityfx_loader_dx12.dll",
                ["Libraries.FfxDx12SRPath"] = @"fsr\amd_fidelityfx_upscaler_dx12.dll",
                ["Libraries.FfxDx12FGPath"] = @"fsr\amd_fidelityfx_framegeneration_dx12.dll"
            };
            var xess = plan.Env["VINT_XESS_PATH"];
            string folder = xess.Length > 0 ? Path.Combine(store.Root, xess) : Path.Combine(store.Bin, "xess");
            if (plan.Game["fsr_version"] == "3.1") keys["FSR.UpscalerIndex"] = "1";
            // These default to on, which would route VINT's own upscaling through OptiScaler.
            foreach (string key in new[] { "EnableDlssInputs", "EnableXeSSInputs", "EnableFfxInputs", "UseFfxInputs" })
                keys["Inputs." + key] = "false";
            keys["XeFG.InterpolationCount"] = keys["XeFG.OverrideInterpolationCount"] = count;
            keys["XeFG.IgnoreInitChecks"] = "true";
            foreach (string name in new[] { @"plugins\MFGUnlocker.asi", "libxess_fg.dll", "libxell.dll" })
            {
                string from = Path.Combine(name.EndsWith(".asi") ? src : folder, name);
                string to = Path.Combine(store.Bin, "OptiScaler", name);
                Paths.CheckOutput(to);
                Directory.CreateDirectory(Path.GetDirectoryName(to));
                if (!File.Exists(to)) File.Copy(from, to);
                else if (Digest(to) != Digest(from)) throw new IOException("Keep a backup and move the conflicting OptiScaler file " + name);
            }
            string section = "";
            var lines = File.ReadAllLines(Path.Combine(src, "OptiScaler.ini")).Select(line =>
            {
                if (line.StartsWith("[")) section = line.Trim('[', ']', ' ');
                int separator = line.IndexOf('=');
                if (separator <= 0) return line;
                string key = line.Substring(0, separator);
                return keys.TryGetValue(section + "." + key, out var value) ? key + "=" + value : line;
            });
            Store.Write(ini, string.Join("\r\n", lines) + "\r\n", false);
            Store.Write(marker, Digest(ini), false);
            if (!File.Exists(dll)) File.Copy(bundled, dll);
        }
    }
}
