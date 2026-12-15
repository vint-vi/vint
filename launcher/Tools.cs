using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using Microsoft.Win32;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        void Profiles()
        {
            Heading("Saved setups", first: true);
            Line();
            if (slots == null)
            {
                Row("Couldn’t open profiles", slotsError, ButtonFor("Reload", () => Initialise(rootFolder)), true);
            }
            else
            {
                for (int number = 1; number <= 5; number++)
                {
                    int index = number;
                    slots.TryGetValue("Slot" + index, out var profile);
                    string note = "Empty slot";
                    if (profile != null)
                    {
                        string when = DateTime.TryParse(profile.Saved, out var saved) ? saved.ToString("d MMM yyyy, HH:mm") : "Saved setup";
                        note = when;
                        if (profile.Settings != null && profile.Settings.TryGetValue("Resolution", out var resolution)
                            && profile.Settings.TryGetValue("Upscaler", out var upscaler) && !twoColumns)
                            note += "   ·   " + (resolution == "Profile" ? "Auto" : resolution) + "   ·   " + (upscaler == "Profile" ? "Auto" : upscaler);
                    }
                    var actions = new StackPanel { Orientation = Orientation.Horizontal };
                    var load = ButtonFor("Load", () => LoadSlot(index, profile), "TextButton");
                    load.IsEnabled = profile != null;
                    load.Margin = new Thickness(0,0,12,0);
                    var save = ButtonFor("Save", () => SaveSlot(index, profile != null));
                    AutomationProperties.SetName(load, "Load slot " + index);
                    AutomationProperties.SetName(save, "Save slot " + index);
                    actions.Children.Add(load); actions.Children.Add(save);
                    Row("Slot " + index, note, actions);
                }
            }
            Heading("Preferences");
            Line();
            Row("Recommended settings", "Apply display and shader settings for " + Machine.Gpu + ".", ButtonFor("Review", Recommend));
            Row("1440p Quality", "Use the RX 9070 XT house walk picture settings.", ButtonFor("Review", IndoorQuality));
            Row("Share settings", "Export a portable .vint.ini without paths, crash preferences or advanced switches.",
                ButtonFor("Export", Export));
            Row("Import settings", "Read settings from a VINT or Classic INI file.", ButtonFor("Import", Import));
            Row("Reset settings", "Keep your folders, colour and saved profiles.", ButtonFor("Reset", () => Reset(null)));
        }

        async void SaveSlot(int number, bool occupied)
        {
            if (occupied && !await Ask("Replace slot " + number + "?", "This replaces the saved setup with your current choices, including advanced switches.", "Replace")) return;
            SetBusy(true);
            try
            {
                var copy = new Values(Settings);
                slots = await Task.Run(() => Files.SaveSlot(number, copy));
                Draw(true);
                Notify("Saved your current setup to slot " + number + ".");
            }
            catch (Exception e) { Notify(e.Message, true, true); }
            finally { SetBusy(false); }
        }

        async void LoadSlot(int number, Slot slot)
        {
            if (slot == null) return;
            if (!await Ask("Load slot " + number + "?", "Replace your current settings and advanced switches with this profile. Your game and cache folders stay the same.", "Load"))
                return;
            try
            {
                slot.Apply(Settings, true);
                Changed(); Draw(true);
                Notify("Loaded slot " + number + ".");
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        async void Recommend()
        {
            var proposed = new Values(Settings);
            Preferences.Recommend(proposed, Machine);
            var plan = new LaunchPlan(Files, proposed, Machine);
            string summary = plan.Console + ", " + plan.Resolution + ", " + plan.Upscaler + " " +
                (plan.RenderQuality == "Monitor" ? "Auto" : plan.RenderQuality) + ", " + plan.Rate + " FPS. " +
                "Also sets frame generation off, Anti-Lag 2 on, borderless mode, smooth compilation, automatic streaming memory and default compatibility settings.";
            if (await Ask("Apply hardware recommendations?", summary, "Apply"))
            {
                Settings = proposed; Changed(); Draw(true);
                Notify("Applied the recommended settings.");
            }
        }

        async void IndoorQuality()
        {
            if (!await Ask("Apply 1440p Quality?",
                "Use 2560 × 1440, FSR 4.1 Quality, a 60 FPS cap, complete shader compilation and 0.2 sharpening. Turn off frame generation, Ray Regeneration, ultrawide, motion blur and vignette. Keep add-ons, folders and advanced switches.", "Apply")) return;
            Preferences.IndoorQuality(Settings);
            Changed(); Draw(true);
            Notify("Applied 1440p Quality.");
        }

        async void Reset(Section? page)
        {
            var scope = page.HasValue ? Label(page.Value) : "all settings";
            string message = page.HasValue ? "Restore the original choices for this page." :
                "Restore all gameplay settings and clear advanced switches. Keep your profiles, colour, folders and Classic preferences.";
            if (!await Ask("Reset " + scope + "?", message, "Reset")) return;
            var defaults = Preferences.Defaults();
            foreach (var opt in Option.All.Where(x => page.HasValue ? x.Page == page.Value : x.Portable))
                Settings[opt.Key] = defaults[opt.Key];
            if (!page.HasValue) { Settings["Extra"] = ""; Settings["Profile"] = defaults["Profile"]; }
            Changed(); Draw(true);
            Notify("Restored defaults.");
        }

        async void Export()
        {
            try
            {
                var dialog = new SaveFileDialog { Filter = "VINT settings (*.vint.ini)|*.vint.ini", FileName = "my-settings.vint.ini", AddExtension = true };
                if (dialog.ShowDialog(this) != true) return;
                if (string.Equals(Files.Ini, dialog.FileName, StringComparison.OrdinalIgnoreCase))
                    throw new InvalidOperationException("Choose a file other than your active launcher settings.");
                var data = Preferences.Export(Settings).Serialize();
                await Task.Run(() => Store.Write(dialog.FileName, data));
                Notify("Settings exported.");
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        async void Import()
        {
            try
            {
                var dialog = new OpenFileDialog { Filter = "VINT settings (*.ini)|*.ini", CheckFileExists = true };
                if (dialog.ShowDialog(this) != true) return;
                var changes = await Task.Run(() => Preferences.Import(File.ReadAllText(dialog.FileName)));
                if (changes.Count == 0) throw new InvalidDataException("No matching settings in this file.");
                if (!await Ask("Import " + changes.Count + " settings?", "Replace matching choices from this file. Game and cache folders, crash preferences and advanced switches stay unchanged.", "Import")) return;
                foreach (var change in changes) Settings[change.Key] = change.Value;
                Changed(); Draw(true); Notify("Imported " + changes.Count + " settings.");
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        void Tools()
        {
            Heading("Game files", first: true);
            Line();
            Row("Game folder", Game?.Directory ?? "Select the folder containing MicrosoftGame.Config.", ButtonFor("Choose", PickGame));
            Row("Saves and backups", "Open this game’s data and automatic backups.", ButtonFor("Open folder", () => Open("data"), icon:"Open", trail:true));
            Row("Logs", "Inspect local launch logs and settings summaries.", ButtonFor("Open folder", () => Open("logs"), icon:"Open", trail:true));
            Row("Performance captures", "Use F10 → HUD or Shift+F9 to record. Press Ctrl+F9 to mark a hitch.", ButtonFor("Open folder", () => Open("profiles"), icon:"Open", trail:true));
            RunnerControls();
            Heading("VISE");
            Line();
            Row("ASI plugins", @"Place trusted .asi files in bin\plugins. Enable VISE in System.", ButtonFor("Open folder", () => Open("plugins"), icon:"Open", trail:true));
            Row("Luau scripts", @"Edit No Filter or add scripts in bin\scripts.", ButtonFor("Open folder", () => Open("scripts"), icon:"Open", trail:true));
            Row("File overrides", @"Place VISE file overrides in bin\mods, including the stream folder.", ButtonFor("Open folder", () => Open("mods"), icon:"Open", trail:true));
            Heading("Shaders");
            Line();
            var buttons = new StackPanel { Orientation = Orientation.Horizontal };
            var useDefault = ButtonFor("Auto", () => SetCache(""), "TextButton");
            useDefault.IsEnabled = Settings["CacheDir"].Length > 0;
            useDefault.Margin = new Thickness(0,0,10,0);
            buttons.Children.Add(useDefault);
            buttons.Children.Add(ButtonFor("Choose", PickCache));
            Row("Cache location", Settings["CacheDir"].Length > 0 ? Settings["CacheDir"] : "Auto uses the shared cache or an existing local cache.", buttons);
            Row("Shader cache", "Inspect precompiled shaders and pipeline files.", ButtonFor("Open folder", () => Open("cache"), icon:"Open", trail:true));
            Row("Precompile shaders", "Build pipelines using your current graphics settings.", ButtonFor("Compile", () => Run(ActionKind.Precompile)));
            Heading("Diagnostics");
            Line();
            Row("Isolated benchmark", @"Use a new copy of bench\save with the Classic benchmark preset. Your normal saves stay separate.",
                ButtonFor("Run benchmark", () => Run(ActionKind.Benchmark)));
            Row("Reload preferences", "Read the settings file and profile slots again.", ButtonFor("Reload", Reload));
            Row("Classic tools", "Access add-on setup, tuning, translations, save management and repair tools.",
                ButtonFor("Open Classic", () => Run(ActionKind.Classic), icon:"Open", trail:true));
            Heading("Advanced switches");
            ContentStack.Children.Add(LabelText("Enter supported VINT_ settings as NAME=value pairs separated by semicolons. Overrides take precedence on Play.",
                13.5, "Muted", null, true));
            var text = new TextBox { Text = Settings["Extra"], Margin = new Thickness(0,12,0,0), TextWrapping = TextWrapping.Wrap,
                MinHeight = 70, MaxHeight = 170, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, VerticalContentAlignment = VerticalAlignment.Top };
            AutomationProperties.SetName(text, "Advanced launch switches");
            text.TextChanged += (_, _) =>
            {
                Settings["Extra"] = Preferences.CleanExtra(text.Text.Replace("\r","").Replace("\n",";"));
                Changed();
            };
            ContentStack.Children.Add(text);
        }

        async void Reload()
        {
            if (revision == persisted || await Ask("Reload preferences?", "Any unsaved changes will be discarded.", "Reload")) Initialise(rootFolder);
        }

        async void Open(string kind)
        {
            try
            {
                var copy = new Values(Settings);
                string path = await Task.Run(() =>
                {
                    string folder;
                    if (kind == "logs") folder = Files.Logs;
                    else if (kind == "profiles")
                    {
                        folder = Path.Combine(Files.Logs, "profiles");
                        Paths.CheckOutput(folder);
                        Directory.CreateDirectory(folder);
                    }
                    else if (kind == "plugins" || kind == "scripts" || kind == "mods")
                    {
                        folder = Path.Combine(Files.Bin, kind);
                        Paths.CheckOutput(folder);
                        Directory.CreateDirectory(folder);
                    }
                    else if (kind == "cache") folder = Files.Cache(copy);
                    else if (Game != null) folder = Path.Combine(new Runtime(Files, copy, Machine, false).Data, Game.Id);
                    else throw new InvalidOperationException("Choose your game folder first.");
                    if (!Directory.Exists(folder)) throw new DirectoryNotFoundException("Folder unavailable. It will be created when needed on a future launch.");
                    return folder;
                });
                using var opened = Process.Start(new ProcessStartInfo { FileName = path, UseShellExecute = true, Verb = "open" });
            }
            catch (Exception e) { Notify(e.Message, true); }
        }
    }
}
