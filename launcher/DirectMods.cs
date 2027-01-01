using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;

namespace Vint.Launcher
{
    // Both the preview and the last start use the native loader's report.
    // rank is resolved load order. A zero means this entry was left out.
    internal sealed class DirectModReport
    {
        public sealed class Item
        {
            public string id { get; set; }
            public string name { get; set; }
            public string folder { get; set; }
            public string status { get; set; }
            public int rank { get; set; }
            public bool switchable { get; set; }
            public bool enabled { get; set; }
            public string[] notes { get; set; }
        }

        public sealed class Conflict
        {
            public string @virtual { get; set; }
            public string winner { get; set; }
            public string[] overridden { get; set; }
        }

        public string schema { get; set; }
        public string loader { get; set; }
        public bool held_off { get; set; }
        public Item[] mods { get; set; }
        public Conflict[] conflicts { get; set; }
        public string[] diagnostics { get; set; }

        internal static DirectModReport Read(string json)
        {
            var report = new JavaScriptSerializer { RecursionLimit = 12 }.Deserialize<DirectModReport>(json);
            if (report?.schema != "openrage-loader-report/1" || report.loader != "enginehook" ||
                report.mods == null || report.diagnostics == null || report.conflicts == null ||
                report.mods.Any(m => m?.status == null || m.id == null || m.notes == null || m.rank < 0) ||
                report.conflicts.Any(c => c?.overridden == null))
                throw new InvalidDataException("Unrecognized Direct mods report. Refresh the list with the current runner.");
            report.mods = report.mods.OrderBy(m => m.rank == 0 ? int.MaxValue : m.rank).ToArray();
            return report;
        }
    }

    internal sealed partial class FullRenderer
    {
        internal static string ModFolder(Store store, Values settings)
        {
            string path = Path.Combine(store.Root, "native-data", "mods");
            Plain(path);
            Paths.CheckOutput(path);
            string game = settings["GameDir"];
            if (!string.IsNullOrWhiteSpace(game) && (Includes(game, path) || Includes(path, game)))
                throw new IOException("Keep Direct mods outside the game folder.");
            return path;
        }

        internal static string ModCommand(string action, string id)
        {
            if (id == null && (action == "list" || action == "resume")) return "direct-mods " + action;
            if (action is "enable" or "disable" or "earlier" or "later" &&
                Regex.IsMatch(id ?? "", @"\A[a-z0-9._][a-z0-9._-]{0,4095}\z"))
                return "direct-mods " + action + " " + id;
            throw new InvalidDataException("Invalid Direct mod selection. Refresh the list.");
        }

        internal static DirectModReport ReviewMods(Store store, Values settings, string action, string id)
        {
            string folder = ModFolder(store, settings);
            if (action == "last")
            {
                string report = Path.Combine(folder, ".enginehook", "report.json");
                Plain(report);
                if (!File.Exists(report)) throw new IOException("There is no Direct mods start report yet.");
                if (new FileInfo(report).Length > 2 << 20) throw new IOException("The report is too large. Open report.json in the .enginehook folder.");
                return DirectModReport.Read(File.ReadAllText(report));
            }
            Runtime.CheckIdle();
            CheckProcessor();
            string home = Path.GetDirectoryName(folder);
            var start = Child(Binary(store), ModCommand(action, id), home, null);
            start.WorkingDirectory = store.Root;
            if (!string.IsNullOrWhiteSpace(settings["GameDir"])) start.EnvironmentVariables["ENGINEHOOK_GAME_DIR"] = settings["GameDir"];
            using var process = Process.Start(start);
            process.StandardInput.Close();
            var error = process.StandardError.ReadToEndAsync();
            string result = process.StandardOutput.ReadToEnd();
            process.WaitForExit();
            string message = error.GetAwaiter().GetResult().Trim();
            if (process.ExitCode != 0) throw new IOException(message.Length == 0 ? "The Direct mods check failed." : message);
            return DirectModReport.Read(result);
        }
    }

    internal partial class Shell
    {
        DirectModReport directReport;
        Store directReportStore;
        bool lastModStart;
        TextBlock directModsStatus;
        Button disableVise;

        string DirectModsStatus() =>
            Settings["ModMenu"] == "On" ? "Paused while the VISE loader is on. Turning it off also stops its menus, plugins and scripts."
            : "Experimental. On the next Direct Play, load enabled data files from trusted folders or ZIPs. Whole-file and streaming replacements are unsupported.";

        void DirectModsSection()
        {
            Heading("Direct mods");
            Line();
            if (!DirectMode)
            {
                directModsStatus = null;
                var toggle = ModSwitch("DirectDataMods", "Direct data mods", Settings["DirectDataMods"] == "On", _ => false);
                toggle.IsEnabled = false;
                Row("Direct data mods", "Choose Direct storage in System to use data mods.", toggle);
                return;
            }
            var switches = new StackPanel { Orientation = Orientation.Horizontal };
            disableVise = ButtonFor("Turn off VISE", () =>
            {
                Edit(Option.ByKey["ModMenu"], "Off");
                Draw(true);
            }, "TextButton");
            AutomationProperties.SetAutomationId(disableVise, "DirectModsDisableVise");
            disableVise.Visibility = Settings["ModMenu"] == "On" ? Visibility.Visible : Visibility.Collapsed;
            switches.Children.Add(disableVise);
            switches.Children.Add(OptionToggle("DirectDataMods", "Direct data mods"));
            directModsStatus = Row("Direct data mods", DirectModsStatus(), switches);
            AutomationProperties.SetAutomationId(directModsStatus, "DirectModsStatus");
            var tools = new StackPanel { Orientation = Orientation.Horizontal };
            var open = ButtonFor("Folder", () => Open("direct-mods"), "TextButton", "Open", true);
            tools.Children.Add(open);
            tools.Children.Add(ButtonFor("Last start", () => ReviewDirectMods("last"), "TextButton"));
            var review = ButtonFor("Refresh", () => ReviewDirectMods("list"));
            AutomationProperties.SetAutomationId(review, "DirectModsReview");
            tools.Children.Add(review);
            Row(@"native-data\mods", @"Use one folder or ZIP per mod, such as Rain\data\common\. Refresh after changes. Later mods win shared files.", tools);
            if (directReportStore != Files || directReport == null) return;
            var report = directReport;
            string caption = lastModStart ? "Last start report" : "Load order preview";
            string notes = string.Join("\n", report.diagnostics);
            if (lastModStart) notes = "Saved when the loader checked mods. Refresh to edit the current list.\n" + notes;
            else if (report.held_off) notes = "An earlier session ended unexpectedly. Mods stay off until you resume them.\n" + notes;
            else if (report.mods.Length == 0) notes = "No Direct mods found.\n" + notes;
            else notes = "The preview assumes data mods are on. Dependencies can override a move.\n" + notes;
            Row(caption, notes.Trim(), report.held_off && !lastModStart
                ? ButtonFor("Resume", () => ReviewDirectMods("resume"))
                : LabelText(report.mods.Length.ToString(), 14, "Muted"));
            int active = report.mods.Count(m => m.rank > 0);
            foreach (var mod in report.mods)
            {
                var controls = new StackPanel { Orientation = Orientation.Horizontal };
                if (!lastModStart && !report.held_off && mod.switchable)
                {
                    if (mod.rank > 0 && active > 1)
                    {
                        var up = ButtonFor("Earlier", () => ReviewDirectMods("earlier", mod.id), "TextButton");
                        var down = ButtonFor("Later", () => ReviewDirectMods("later", mod.id), "TextButton");
                        up.IsEnabled = mod.rank > 1;
                        down.IsEnabled = mod.rank < active;
                        controls.Children.Add(up);
                        controls.Children.Add(down);
                    }
                    controls.Children.Add(ModSwitch("DirectMod:" + mod.id, mod.name, mod.enabled, on =>
                    {
                        ReviewDirectMods(on ? "enable" : "disable", mod.id);
                        return false; // Only a fresh native report confirms the change.
                    }));
                }
                string name = (mod.rank > 0 ? mod.rank + ". " : "") + mod.name;
                string detail = mod.folder + "  ·  " + mod.status.Replace('_', ' ');
                Row(name, (detail + "\n" + string.Join("\n", mod.notes)).Trim(), controls);
            }
            foreach (var file in report.conflicts)
                Row(file.@virtual, file.winner + " overrides " + string.Join(", ", file.overridden), LabelText("Conflict", 14, "Muted"));
        }

        async void ReviewDirectMods(string action, string id = null)
        {
            if (Busy || Running || Preparing) return;
            if (action == "resume" && !await Ask("Resume Direct mods?",
                "The previous session ended unexpectedly. The enabled mods will be tried again on your next Direct Play.", "Resume")) return;
            var store = Files;
            var settings = new Values(Settings);
            bool retry = confirming != null || retrySetup;
            SetBusy(true);
            try
            {
                await StopCheck();
                directReport = await Task.Run(() => FullRenderer.ReviewMods(store, settings, action, id));
                directReportStore = store;
                lastModStart = action == "last";
                if (Current == Section.Mods && store == Files) Draw(true);
                HideNotice();
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); if (retry) BeginCheck(recall: true); }
        }
    }
}
