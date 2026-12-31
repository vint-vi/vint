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
            Heading("Ready-made setups");
            Line();
            Row("Recommended settings", "Apply display, shader and Runtime settings for " + Machine.Gpu + ".", ButtonFor("Review", Recommend));
            Row("4K Native AA", "Use PS5 Pro graphics with Smooth pacing and expanded F9.", ButtonFor("Review", IndoorNative));
            Row("1440p Quality", "Use the RX 9070 XT house walk picture settings.", ButtonFor("Review", IndoorQuality));
            Heading("Share and reset");
            Line();
            Row("Share settings", "Export a portable .vint.ini without paths, crash preferences or advanced switches.",
                ButtonFor("Export", Export));
            Row("Import settings", "Read settings from a VINT INI file.", ButtonFor("Import", Import));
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
                Option.ByKey["UpscaleQuality"].Caption(plan.Preset) + ", " + plan.Rate + " FPS. " +
                "Also sets frame generation off, Anti-Lag 2 on, borderless mode, smooth compilation, automatic streaming memory, default compatibility settings and the recommended Runtime options.";
            if (await Ask("Apply hardware recommendations?", summary, "Apply"))
            {
                Settings = proposed; Changed(); Draw(true);
                Notify("Applied the recommended settings.");
            }
        }

        async void IndoorNative()
        {
            if (!await Ask("Apply 4K Native AA?",
                "Apply PS5 Pro defaults for streaming, shadows, reflections, global illumination, volumetrics, particles and hair. Use 3840 × 2160, FSR 4.1 Native AA, a 60 FPS cap, Smooth pacing, expanded F9, complete shader compilation and 0.2 sharpening. Turn off frame generation, Ray Regeneration, ultrawide, motion blur and vignette. Keep add-ons, folders and advanced switches.", "Apply")) return;
            Preferences.IndoorNative(Settings);
            Changed(); Draw(true);
            Notify("Applied 4K Native AA.");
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
            bool onlyFull = page.HasValue && FullSelected;
            string message = onlyFull && page == Section.World
                ? "Restore the full renderer’s PS5 Pro profile, its graphics choices and this page’s shared settings. Normal VINT keeps its profile and detail choices." :
                onlyFull ? "Reset this page's full renderer settings. Normal-only choices stay unchanged." :
                page.HasValue ? "Restore the original choices for this page." :
                "Restore all gameplay settings and clear advanced switches. Keep your renderer, storage mode, profiles, colour, folders and local preferences.";
            if (!await Ask("Reset " + scope + "?", message, "Reset")) return;
            var defaults = Preferences.Defaults();
            foreach (var opt in Option.All.Where(x => page.HasValue
                ? x.Page == page.Value && x.Key != "FullRenderer" && (!onlyFull || !FullRenderer.NormalOnly(x)) : x.Portable))
            {
                if (onlyFull && (opt.Key == "Console" || FullRenderer.LocalTitleOption(opt.Key)))
                {
                    FullRenderer.RecordEdit(Settings, opt.Key, defaults[opt.Key]);
                    continue;
                }
                Settings[opt.Key] = defaults[opt.Key];
                if (onlyFull || !page.HasValue) FullRenderer.RecordEdit(Settings, opt.Key);
            }
            if (!page.HasValue)
            {
                foreach (var opt in NativeGraphics.Options) FullRenderer.RecordEdit(Settings, opt.Key, opt.Values[0]);
                Settings["Extra"] = ""; Settings["Profile"] = defaults["Profile"];
            }
            Changed(); Draw(true);
            Notify("Restored defaults.");
        }

        async void Export()
        {
            try
            {
                var dialog = new SaveFileDialog { Filter = "VINT settings (*.vint.ini)|*.vint.ini", FileName = "my-settings.vint.ini", AddExtension = true };
                string destination;
                if (usingPad)
                {
                    var folder = await ChooseFolder("Export settings", Files.Root);
                    if (folder == null) return;
                    destination = Path.Combine(folder,dialog.FileName);
                    if (File.Exists(destination) && !await Ask("Replace existing settings?",destination,"Replace")) return;
                }
                else
                {
                    if (dialog.ShowDialog(this) != true) return;
                    destination = dialog.FileName;
                }
                if (string.Equals(Files.Ini, destination, StringComparison.OrdinalIgnoreCase))
                    throw new InvalidOperationException("Choose a file other than your active launcher settings.");
                var data = Preferences.Export(Settings).Serialize();
                await Task.Run(() => Store.Write(destination, data));
                Notify("Settings exported.");
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        async void Import()
        {
            try
            {
                var dialog = new OpenFileDialog { Filter = "VINT settings (*.ini)|*.ini", CheckFileExists = true };
                var source = usingPad ? await ChooseFolder("Import settings", Files.Root, true) :
                    dialog.ShowDialog(this) == true ? dialog.FileName : null;
                if (source == null) return;
                var changes = await Task.Run(() => Preferences.Import(File.ReadAllText(source)));
                if (changes.Count == 0) throw new InvalidDataException("No matching settings in this file.");
                if (!await Ask("Import " + changes.Count + " settings?", "Replace matching choices from this file. Game and cache folders, crash preferences and advanced switches stay unchanged.", "Import")) return;
                foreach (var change in changes) Settings[change.Key] = change.Value;
                Preferences.RecordPreset(Settings, changes.Keys);
                Changed(); Draw(true); Notify("Imported " + changes.Count + " settings.");
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        void Tools()
        {
            Heading("Game and launcher", first: true);
            Line();
            Row("Game folder", Game?.Directory ?? "Select the folder containing MicrosoftGame.Config.", ButtonFor("Choose", PickGame));
            Row("Saves and backups", "Open this game’s data and automatic backups.", ButtonFor("Open folder", () => Open("data"), icon:"Open", trail:true));
            Row("Reload preferences", "Read the settings file and profile slots again.", ButtonFor("Reload", Reload));
            Row("Personal CPU optimization", "Build VINT for your gameplay using a private save copy. Requires Python 3.11+, Rust and Visual Studio C++ tools.",
                ButtonFor("Train VINT", TrainRunner));
            if (File.Exists(PersonalBuild.Backup(Files)))
                Row("Previous runner", "Swap the current and previous local builds.", ButtonFor("Restore", RestoreRunner));
            RunnerControls();
            Heading("Advanced switches");
            if (Machine.Vram == 16)
                Row("Render memory sharing", "On by default. Disable if water edges or grass show a tint at night.",
                    ButtonFor("Review", SharingOverride));
            Row("Lighting and recording", "Try the RX 9070 XT and Ryzen 9 5950X indoor settings for eight lighting shaders and command recording.",
                ButtonFor("Review", LightingTrial));
            ContentStack.Children.Add(LabelText(FullSelected ? "VINT_DATA_DIR sets the shared save location. VINT_OWNED_ADDONS overrides both content switches. VINT_DS_TRIGGER_STRENGTH accepts a percentage from 0 to 100."
                : "Enter supported VINT_ settings as NAME=value pairs separated by semicolons. Overrides take precedence on Play.",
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

        void ShaderRows()
        {
            PipelineRow();
            if (FullSelected)
            {
                Row("Full renderer", "Check the cache, prepare files and adjust full renderer graphics.", ButtonFor("Open setup", OpenFullRenderer));
                return;
            }
            var buttons = new StackPanel { Orientation = Orientation.Horizontal };
            var useDefault = ButtonFor("Auto", () => SetCache(""), "TextButton");
            useDefault.IsEnabled = Settings["CacheDir"].Length > 0;
            useDefault.Margin = new Thickness(0,0,10,0);
            buttons.Children.Add(useDefault);
            buttons.Children.Add(ButtonFor("Choose", PickCache));
            Row("Cache location", Settings["CacheDir"].Length > 0 ? Settings["CacheDir"] : "Auto uses the shared cache or an existing local cache.", buttons);
            Row("Shader cache", "Inspect precompiled shaders and pipeline files.", ButtonFor("Open folder", () => Open("cache"), icon:"Open", trail:true));
        }

        void DiagnosticRows()
        {
            Row("Logs", "Inspect local launch logs and settings summaries.", ButtonFor("Open folder", () => Open("logs"), icon:"Open", trail:true));
            if (FullSelected)
            {
                Row("Frame logs", FullRenderer.FrameLogHelp(nativeValues["frame_log_key"]),
                    FullButton("Frames", "List recordings", ShowFrameLogs));
                Row("City benchmark", "Run a warm-up and a measured flight with your current picture settings. Results cannot be compared with the standard benchmark.",
                    FullButton("Benchmark", "Run benchmark", () => Run(ActionKind.Benchmark)));
                return;
            }
            Row("Performance captures", "Use F10 → HUD or Shift+F9 to record. Press Ctrl+F9 to mark a hitch.", ButtonFor("Open folder", () => Open("profiles"), icon:"Open", trail:true));
            Row("Isolated benchmark", @"Use a new copy of bench\save with the 1440p benchmark preset. Your normal saves stay separate.",
                ButtonFor("Run benchmark", () => Run(ActionKind.Benchmark)));
        }

        async void SharingOverride()
        {
            bool remove;
            string next;
            if (!Preferences.TrySeparateMemory(Settings["Extra"], out remove, out next))
            {
                Notify("Custom memory sharing switches are already set. Your switches are unchanged.", true);
                return;
            }
            if (!await Ask(remove ? "Restore memory sharing?" : "Disable memory sharing?",
                remove ? "Restore the default for 16 GB cards on the next launch." :
                "Separate allocations can reduce tint on grass and water edges at night. They also use more VRAM. Review again to restore sharing.",
                remove ? "Restore" : "Disable")) return;
            Settings["Extra"] = next;
            Changed(); Draw(true);
            Notify(remove ? "Restored memory sharing." : "Disabled memory sharing for the next launch.");
        }

        async void LightingTrial()
        {
            bool remove;
            string next;
            if (!Preferences.TryLightingTrial(Settings["Extra"], out remove, out next))
            {
                Notify("Existing shader or recording overrides overlap this trial. Your switches are unchanged.", true);
                return;
            }
            if (!await Ask(remove ? "Remove the lighting and recording trial?" : "Try lighting and recording changes?",
                "This changes the lighting and recording switches. Picture settings stay the same. Warm up known pipelines before playing to reduce first-use stalls.",
                remove ? "Remove" : "Apply")) return;
            Settings["Extra"] = next;
            Changed(); Draw(true);
            Notify(remove ? "Removed the trial switches." : "Added the trial switches. Review again to remove them.");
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
                    else if (kind == "direct-mods")
                    {
                        folder = FullRenderer.ModFolder(Files, copy);
                        Directory.CreateDirectory(folder);
                    }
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
