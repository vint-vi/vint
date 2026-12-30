using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;

namespace Vint.Launcher
{
    // A detail view of Experiments, with the same rail, keyboard and pad controls.
    // Only an explicit Check, Prepare, Play or file action can start a child.
    internal partial class Shell
    {
        enum FullAction { Check, Prepare, Play, CopyIn, CopyBack, Remove }

        bool fullDetails, fullStarted, fullStoppable, fullStopping, closeAfterFull;
        bool standardSaves, nativeSaves;
        FullRenderer fullJob;
        internal FullRendererStatus FullState;
        FullRendererStatus fullProgress;
        string fullError, fullLog, fullTask, saveIssue;
        TextBlock fullStep;
        ProgressBar fullBar;

        bool FullPage => fullDetails && Current == Section.Experiments && FullSelected;
        bool FullSelected => Settings?["FullRenderer"] == "On";
        bool FullWorking => fullJob != null && !fullStarted;
        bool FullReady => FullState?.Ready == true;
        string FullFolder => string.IsNullOrWhiteSpace(Settings["FullRendererFolder"])
            ? FullRenderer.DefaultFolder(Files) : Settings["FullRendererFolder"];

        void ClearFullState()
        {
            FullState = fullProgress = null;
            fullError = fullLog = saveIssue = null;
            standardSaves = nativeSaves = false;
        }

        void OpenFullRenderer()
        {
            Navigate(Section.Experiments, true);
            ContentStack.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
        }

        void UseStandardRenderer()
        {
            if (Running || Busy) return;
            Settings["FullRenderer"] = "Off";
            ClearFullState();
            Changed();
            Navigate(Section.Overview);
            Notify("Normal renderer selected.");
        }

        Button FullButton(string id, string label, Action action, string style = null, string icon = null)
        {
            var button = ButtonFor(label, action, style, icon);
            AutomationProperties.SetAutomationId(button, "FullRenderer" + id);
            button.IsEnabled = !Running;
            return button;
        }

        static string Space(long bytes) => (bytes / 1073741824.0).ToString("0.#") + " GiB";

        string[] FullLimitations()
        {
            var names = new List<string>(FullRenderer.Unsupported(Settings, Machine));
            bool Installed(string effect) => File.Exists(Path.Combine(Files.Bin, "native", "amd_fidelityfx_" + effect + "_dx12.dll"));
            if (FullRenderer.Generate(Settings) && !Installed("framegeneration"))
                names.Add("Missing the full renderer frame generation DLL");
            if (Settings["RayRegeneration"] == "On" && !Installed("denoiser"))
                names.Add("Missing the full renderer denoiser DLL");
            try
            {
                var mods = ModFiles;
                if (Settings["ModMenu"] == "On")
                {
                    if (mods.List(true).Concat(mods.List(false)).Any(m => m.Enabled)) names.Add("Custom VISE plugins and scripts");
                }
                var folder = Path.Combine(Files.Bin, "mods");
                if (Settings["Mods"] == "On" && Directory.Exists(folder) &&
                    Directory.EnumerateFiles(folder).Any(f => new[] { ".dll", ".asi" }.Contains(Path.GetExtension(f), StringComparer.OrdinalIgnoreCase)))
                    names.Add("Mods folder plugins");
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
            {
                names.Add("Installed mods could not be checked");
            }
            return names.Distinct(StringComparer.OrdinalIgnoreCase).ToArray();
        }

        void FullRendererPage()
        {
            bool installed = FullRenderer.Enabled(Files);
            bool checking = FullState == null || fullError != null;
            var head = new Grid();
            head.ColumnDefinitions.Add(new ColumnDefinition());
            head.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var info = new StackPanel { Margin = new Thickness(0,0,18,0), VerticalAlignment = VerticalAlignment.Center };
            string state = FullWorking ? fullTask : fullError != null ? "Check the details below"
                : !installed ? "Package incomplete" : Game == null ? "Choose a game"
                : FullReady ? "Ready to play" : checking ? "Check your setup"
                : FullState.CanPrepare ? FullState.UsedBytes > 0 ? "Resume preparation" : "Ready to prepare" : "More space needed";
            info.Children.Add(LabelText("EXPERIMENTAL   /   ENGINEHOOK", 11.5, "Accent", FontWeights.Bold));
            var title = LabelText(state, twoColumns ? 21 : 26, "Ink", FontWeights.SemiBold, true);
            title.Margin = new Thickness(0,5,0,4);
            AutomationProperties.SetAutomationId(title, "FullRendererStatus");
            info.Children.Add(title);
            string message = FullWorking ? "Checking files…" : !installed ? @"Install the VINT package with bin\native\vint-native.exe."
                : Game == null ? "Select the folder containing MicrosoftGame.Config."
                : checking ? "Check game support, hardware and free space. This does not convert any files."
                : FullState.Message;
            fullStep = LabelText(message, 14, "Muted", wrap: true);
            AutomationProperties.SetAutomationId(fullStep, "FullRendererStep");
            AutomationProperties.SetLiveSetting(fullStep, AutomationLiveSetting.Polite);
            info.Children.Add(fullStep);
            AddTo(head, info, 0);
            var actions = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            AddTo(head, actions, 1);
            if (FullWorking)
            {
                if (fullStoppable)
                {
                    var stop = FullButton("Stop", fullStopping ? "Stopping…" : "Stop", StopFullRenderer, "Primary");
                    stop.IsEnabled = !fullStopping;
                    actions.Children.Add(stop);
                }
            }
            else if (Game == null) actions.Children.Add(FullButton("Game", "Choose folder", PickGame, "Primary", "Folder"));
            else if (installed)
            {
                Button check = FullButton("Check", checking ? "Check setup" : "Check again",
                    () => StartFull(FullAction.Check), checking ? "Primary" : "TextButton", "Refresh");
                if (!checking && FullReady)
                    actions.Children.Add(FullButton("Play", "Play game", Play, "Primary", "Play"));
                else if (!checking && FullState.CanPrepare)
                    actions.Children.Add(FullButton("Prepare", FullState.UsedBytes > 0 ? "Resume" : "Prepare files",
                        () => StartFull(FullAction.Prepare), "Primary"));
                actions.Children.Add(check);
            }
            var block = new StackPanel();
            block.Children.Add(head);
            fullBar = null;
            if (FullWorking)
            {
                fullBar = new ProgressBar { Height = 6, Background = BrushOf("Soft"), Foreground = BrushOf("Accent"),
                    Margin = new Thickness(0,14,0,0), BorderThickness = new Thickness(0), IsIndeterminate = true };
                AutomationProperties.SetName(fullBar, "Preparation progress");
                block.Children.Add(fullBar);
                ShowFullProgress();
            }
            ContentStack.Children.Add(new Border { Background = BrushOf("Panel"), Padding = new Thickness(twoColumns ? 16 : 22), Child = block });

            if (fullError != null)
            {
                var log = FullButton("Log", "Open log", OpenFullLog);
                log.Visibility = Shown(File.Exists(fullLog));
                Row("Full renderer stopped", fullError, log, true);
            }
            var normal = FullButton("Normal", "Use normal renderer", UseStandardRenderer, "TextButton");
            Row("Renderer selection", "Keep the original game installed. The two renderers use separate saves.", normal);

            Heading("Converted files", FullButton("Back", "Back to Experiments", () => Navigate(Section.Experiments), "TextButton"));
            Line();
            var folder = FullButton("Choose", "Choose", ChooseFullFolder, icon: "Folder");
            Row("Cache folder", FullFolder, folder);
            string space = FullState == null ? "Allow 190 GiB of free space for the first conversion."
                : Space(FullState.AvailableBytes) + " free   ·   " + Space(FullState.UsedBytes) + " used   ·   " +
                  Space(FullState.RemainingBytes) + " still needed";
            var remove = FullButton("Remove", "Remove files", () => StartFull(FullAction.Remove));
            remove.IsEnabled &= FullState?.UsedBytes > 0;
            Row("Storage", space, remove);
            var details = LabelText("The first conversion took about 42 minutes on a Ryzen 9 5950X and uses the CPU heavily. You can stop and resume it.",
                13.5, "Muted", wrap: true);
            details.Margin = new Thickness(0,12,0,0);
            ContentStack.Children.Add(details);
            if (Machine.Ram > 0 && Machine.Ram < 32)
                ContentStack.Children.Add(LabelText("You have " + Machine.Ram + " GB of RAM. We recommend at least 32 GB.", 14, "Error", wrap: true));

            Heading("Compatibility");
            Line();
            Row("Experimental features", "FSR 2× uses FSR 4 upscaling. Frame generation and Ray Regeneration are experimental. HDR follows the primary Windows display.",
                FullButton("Display", "Display settings", () => Navigate(Section.Display), "TextButton"));
            Row("VISE and Kerosene", "Enable the bundled menus in Mods. Insert opens VISE and F7 opens Kerosene. With either menu active, use F10 for graphics. Custom plugins and scripts stay on the normal renderer.",
                FullButton("Mods", "Manage mods", () => Navigate(Section.Mods), "TextButton"));
            string unavailable = string.Join("  ·  ", FullLimitations());
            if (unavailable.Length > 0)
                Row("Your unavailable choices", unavailable, FullButton("Picture", "Picture settings", () => Navigate(Section.Picture), "TextButton"), true);
            var evidence = LabelText("At 1440p with Series X settings and FSR 4 Native AA, EngineHook measured 46.3–49.7 FPS in three flights and VINT 35.9–36.1 FPS in two on an RX 9070 XT. Effects differed. Your results may vary.",
                13.5, "Muted", wrap: true);
            evidence.Margin = new Thickness(0,12,0,0);
            ContentStack.Children.Add(evidence);

            Heading("Save copies");
            Line();
            if (saveIssue != null) ContentStack.Children.Add(LabelText(saveIssue, 14, "Error", wrap: true));
            var copy = FullButton("Import", "Copy from VINT", () => StartFull(FullAction.CopyIn));
            copy.IsEnabled &= standardSaves;
            var copyBack = FullButton("Export", "Copy back to VINT", () => StartFull(FullAction.CopyBack));
            copyBack.IsEnabled &= nativeSaves;
            Row("Normal saves", FullState == null ? "Check setup to look for existing saves."
                : standardSaves ? "Copy your progress into the full renderer." : "No normal saves found.", copy);
            Row("Full renderer saves", nativeSaves ? "Review dates before copying. The launcher backs up the destination first."
                : "The full renderer keeps its own progress.", copyBack);
        }

        async void ChooseFullFolder()
        {
            if (Running || Busy) return;
            try
            {
                var path = await ChooseFolder("Choose a folder for converted files", FullFolder);
                if (path == null) return;
                path = Path.GetFullPath(path);
                if (Game == null) Paths.CheckOutput(path);
                else new FullRenderer(Files, path).ValidateFolders(Settings, Game);
                Settings["FullRendererFolder"] = path;
                ClearFullState();
                Changed();
                Draw();
                if (await Flush()) Notify("Folder selected. Existing files stay in place.");
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        void OpenFullLog()
        {
            try
            {
                using var log = Process.Start(new ProcessStartInfo(fullLog) { UseShellExecute = true, Verb = "open" });
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        void ShowFullProgress()
        {
            if (fullStopping) { fullStep.Text = "Finishing the current item. Progress will be saved."; return; }
            if (fullProgress == null) return;
            string stage = (fullProgress.Stage ?? "").Replace('_', ' ').Replace('-', ' ');
            fullStep.Text = (stage.Length == 0 ? "" : stage + "  ·  ") + fullProgress.Message;
            if (fullBar == null) return;
            fullBar.IsIndeterminate = fullProgress.Total <= 0;
            if (fullProgress.Total > 0)
            {
                fullBar.Maximum = fullProgress.Total;
                fullBar.Value = Math.Min(fullProgress.Done, fullProgress.Total);
                fullStep.Text += $"   {fullProgress.Done:N0} / {fullProgress.Total:N0}";
            }
            if (fullProgress.UsedBytes > 0) fullStep.Text += "  ·  " + Space(fullProgress.UsedBytes) + " used";
        }

        void StopFullRenderer()
        {
            if (!FullWorking || !fullStoppable || fullStopping) return;
            fullStopping = true;
            fullJob.Stop();
            Draw();
        }

        async void StartFull(FullAction action) => await RunFullRenderer(action);

        async Task ReadFullSaves(FullRenderer renderer, Values snapshot)
        {
            try
            {
                (standardSaves, nativeSaves) = await Task.Run(() =>
                    (renderer.HasStandardSaves(snapshot), renderer.HasNativeSaves(snapshot)));
                saveIssue = null;
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
            {
                standardSaves = nativeSaves = false;
                saveIssue = e.Message;
            }
        }

        async Task<bool> ConfirmFullCopy(FullRenderer renderer, Values snapshot, bool back, bool firstPlay)
        {
            var dates = await Task.Run(() => renderer.SaveSummary(snapshot));
            if (closeAfterFull) return false;
            var detail = dates + "\n\nThe launcher backs up the destination before replacing its saves. " +
                (back ? "Saves changed in the full renderer may include weather fixes." : "The original VINT saves stay unchanged.");
            if (!await Ask(back ? "Copy saves back to VINT?" : "Copy VINT saves into the full renderer?",
                detail, "Copy saves", skip: firstPlay ? "Start fresh" : null)) return false;
            if (skipped) return true;
            fullTask = "Copying saves";
            Draw();
            await renderer.CopySaves(snapshot, back);
            await ReadFullSaves(renderer, snapshot);
            if (!firstPlay) Notify("Save files copied.");
            return true;
        }

        async Task RunFullRenderer(FullAction action)
        {
            if (Busy || Running || answer != null || !FullSelected) return;
            if (Game == null) { PickGame(); return; }
            if (!FullPage) OpenFullRenderer();
            if (action == FullAction.Prepare)
            {
                if (FullState?.CanPrepare != true) return;
                if (!await Ask("Prepare the full renderer?",
                    FullFolder + "\n\nAllow " + Space(FullState.RemainingBytes) + " more space. This can take a long time and uses the CPU heavily. Stop or close VINT to save progress and resume later. Keep the original game installed.",
                    FullState.UsedBytes > 0 ? "Resume" : "Prepare files")) return;
            }
            if (action == FullAction.Remove)
            {
                if (FullState == null || FullState.UsedBytes <= 0) return;
                if (!await Ask("Remove converted files?",
                    FullFolder + "\n\nRemove " + Space(FullState.UsedBytes) + " of converted files. You will need to prepare them again before using this renderer. Saves and settings stay in place.", "Remove files")) return;
            }
            if (action == FullAction.Play)
            {
                if (!FullReady) return;
                var unsupported = FullLimitations();
                if (unsupported.Length > 0 && !await Ask("Play without these settings?",
                    Settings["Console"] + " is the starting profile. Supported overrides and saved F10 edits still apply. These exceptions affect only the full renderer.\n\n" +
                    "•  " + string.Join("\n•  ", unsupported), "Play game")) return;
            }
            CancelRunnerCheck();
            HideNotice();
            Running = true;
            var snapshot = new Values(Settings);
            var previousState = WindowState;
            try
            {
                var renderer = new FullRenderer(Files, FullFolder);
                fullJob = renderer;
                fullError = fullLog = null;
                fullProgress = null;
                fullTask = action switch {
                    FullAction.Check => "Checking setup",
                    FullAction.Prepare => "Preparing files",
                    FullAction.Play => "Preparing to play",
                    FullAction.Remove => "Removing converted files",
                    _ => "Checking saves"
                };
                SetBusy(false);
                Draw();
                if (!await Flush() || closeAfterFull) return;
                Status.Text = fullTask;
                if (action == FullAction.Remove)
                {
                    var removed = await renderer.Remove(snapshot);
                    ClearFullState();
                    Notify("Removed " + Space(removed) + " of converted files.");
                    return;
                }
                if (action == FullAction.CopyIn || action == FullAction.CopyBack)
                {
                    await ConfirmFullCopy(renderer, snapshot, action == FullAction.CopyBack, false);
                    return;
                }
                if (action == FullAction.Check)
                {
                    FullState = await renderer.Status(snapshot, Machine);
                    await ReadFullSaves(renderer, snapshot);
                    return;
                }
                if (action == FullAction.Play)
                {
                    await ReadFullSaves(renderer, snapshot);
                    if (closeAfterFull) return;
                    if (saveIssue != null && !await Ask("Play without copying saves?", saveIssue, "Play game")) return;
                    if (standardSaves && !nativeSaves && !await ConfirmFullCopy(renderer, snapshot, false, true)) return;
                    fullTask = "Preparing to play";
                }
                if (closeAfterFull) return;
                var progress = new Progress<FullRendererStatus>(step =>
                {
                    if (fullJob != renderer || fullStarted || closed) return;
                    if (step.Type == "started")
                    {
                        fullStarted = true;
                        fullStoppable = false;
                        Status.Text = "Game running";
                        SetBusy(false);
                        Draw();
                        WindowState = WindowState.Minimized;
                        return;
                    }
                    fullProgress = step;
                    ShowFullProgress();
                });
                fullStoppable = true;
                Draw();
                ContentStack.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
                if (action == FullAction.Prepare)
                {
                    var result = await renderer.Prepare(snapshot, Machine, progress);
                    if (result.Type != "stopped")
                    {
                        FullState = result;
                        await ReadFullSaves(renderer, snapshot);
                        return;
                    }
                }
                else if (await renderer.Play(snapshot, Machine, progress) == 0)
                {
                    if (!closed)
                    {
                        await ReadFullSaves(renderer, snapshot);
                        Notify("Game closed.");
                    }
                    return;
                }
                FullState = null;
                Notify("Preparation stopped. Check setup to resume from the last saved item.");
            }
            catch (Exception e)
            {
                fullError = e.Message;
                fullLog = fullJob?.LogPath;
                FullState = null;
            }
            finally
            {
                if (fullStarted && WindowState == WindowState.Minimized && !closed) WindowState = previousState;
                fullJob = null;
                Running = fullStarted = fullStoppable = fullStopping = false;
                if (!closed)
                {
                    SetBusy(false);
                    if (revision == persisted) Status.Text = "Settings loaded";
                    if (fullError != null && !FullPage && FullSelected) OpenFullRenderer();
                    else Draw();
                    if (closeAfterFull)
                    {
                        closeAfterFull = false;
                        _ = Dispatcher.BeginInvoke(new Action(Close));
                    }
                }
            }
        }
    }
}
