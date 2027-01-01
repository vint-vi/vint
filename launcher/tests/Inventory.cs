using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows.Automation;
using System.Windows.Controls;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        internal static Option QualityRow => AllQuality;
    }

    internal sealed partial class FullRenderer
    {
        internal static string Delivery(Option row)
        {
            if (NativeOnly(row.Key)) return NativeField(row);
            if (SharedFields.TryGetValue(row.Key, out string name)) return name;
            return TitleField(row.Key) ?? row.Key switch
            {
                "FullQuality" => "title preset",
                "D_volumetrics_quality" => string.Join(", ", FogFields),
                "Window" => "ENGINEHOOK_FULLSCREEN",
                "Ultrawide" => "wide_output",
                "D_exposure" => "VINT_EXPOSURE",
                "Theme" => "VINT_THEME_ACCENT",
                "Controls" => "input environment",
                "Prompts" => "ENGINEHOOK_PROMPTS",
                "DsStrength" => "VINT_DS_TRIGGER_STRENGTH",
                "DsHaptics" => "VINT_DS_HAPTICS",
                "Intro" => "-skipToIIS",
                "MenuGuide" => "launcher",
                "ModMenu" or "FullRendererCustomMods" => "VISE",
                "DirectDataMods" => "data mod mount",
                "Ultimate" or "VintageViceCity" => "VINT_OWNED_ADDONS",
                _ => throw new InvalidOperationException("Missing delivery for " + row.Key)
            };
        }
    }
}

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static async Task VerifyInventory()
        {
            var store = new Store(Path.Combine(scratch, "inventory"));
            Directory.CreateDirectory(Path.Combine(store.Bin, "native"));
            File.WriteAllText(store.Engine, "Fixture");
            File.WriteAllText(Path.Combine(store.Bin, @"native\vint-native.exe"), "Fixture");
            var shell = new Shell();
            await shell.LoadState(store, store.Load(), Radeon());
            shell.Game = new Title(@"D:\Games\Sample", @"D:\Games\Sample\Sample.exe", "012345AB", "Coastal Drive");
            shell.Settings["FullRendererFolder"] = @"D:\Games\VINT\native-cache";
            shell.FullState = new FullRendererStatus { Type = "status", Ready = true, Stage = "ready", Message = "Ready to play.",
                AvailableBytes = 244L << 30, UsedBytes = 640L << 20 };
            var options = Option.All.Where(o => !o.Legacy).Concat(NativeGraphics.Options).Append(Shell.QualityRow)
                .ToDictionary(o => o.Key, StringComparer.OrdinalIgnoreCase);
            var routes = new List<string> { "Page\tGroup\tKey\tDelivery" };
            var quick = new HashSet<string>("Console Upscaler UpscaleQuality FrameRate FrameGen".Split(' '));
            Assert(SettingLayout.Restore("World") == Section.Graphics && SettingLayout.Restore("Experiments") == Section.Graphics &&
                SettingLayout.Restore("FullRenderer") == Section.System && SettingLayout.Restore("Search") == Section.Overview,
                "Retired and temporary pages restore to valid destinations.");
            var owners = new HashSet<string>();
            foreach (Section page in Enum.GetValues(typeof(Section)))
            {
                if (page == Section.Search) shell.Search.Text = "HDR";
                shell.Navigate(page);
                await Shot(shell, "page-" + page, 1110, 768, 1);
                await Shot(shell, "compact-" + page, 680, 510, 1);
                if (page == Section.Search) continue;
                var ids = Tree(shell.ContentStack).OfType<Control>().Select(AutomationProperties.GetAutomationId)
                    .Where(id => !string.IsNullOrEmpty(id) && options.ContainsKey(id)).ToArray();
                Assert(ids.Distinct().Count() == ids.Length, "No repeated control on " + page);
                foreach (string id in ids)
                {
                    var option = options[id];
                    if (page == Section.Overview) { Assert(quick.Remove(id), "Unexpected shortcut " + id); continue; }
                    Assert(page == option.Page && owners.Add(id) && !string.IsNullOrWhiteSpace(option.Group), "Owner for " + id);
                    string original = NativeGraphics.SearchName(FullRenderer.TitleField(option.Key) ?? option.Key);
                    Assert(option.Matches(option.Label) && (original.Length == 0 || option.Matches(original)),
                        "Search by launcher and F10 names for " + id);
                    routes.Add(string.Join("\t", page.ToString(), option.Group, id, FullRenderer.Delivery(option)));
                }
            }
            File.WriteAllLines(Path.Combine(output, "settings.tsv"), routes);
            Assert(quick.Count == 0 && owners.SetEquals(options.Keys),
                "Missing rows: " + string.Join(", ", options.Keys.Except(owners).Concat(quick)));
        }
    }
}
