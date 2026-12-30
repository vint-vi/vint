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
        enum FullAction { Check, Prepare, WarmPipelines, Play, CopyIn, CopyBack, Remove, Rebuild }

        bool fullDetails, fullStarted, fullStoppable, fullStopping, closeAfterFull;
        bool standardSaves, nativeSaves;
        FullRenderer fullJob;
        internal FullRendererStatus FullState;
        FullRendererStatus fullProgress;
        string fullError, fullLog, fullTask, saveIssue;
        bool fullStopped, fullSummary;
        Button setupFocus;

        bool FullPage => fullDetails && Current == Section.Experiments && FullSelected;
        bool FullSelected => Settings?["FullRenderer"] == "On";
        bool FullWorking => fullJob != null && !fullStarted;
        bool Preparing => FullWorking || standardWarmup != null;
        bool FullReady => FullState?.Ready == true;
        string FullFolder => string.IsNullOrWhiteSpace(Settings["FullRendererFolder"])
            ? FullRenderer.DefaultFolder(Files) : Settings["FullRendererFolder"];

        void ClearFullState()
        {
            FullState = fullProgress = null;
            fullError = fullLog = saveIssue = null;
            fullStopped = fullSummary = false;
            standardSaves = nativeSaves = false;
        }

        void OpenFullRenderer()
        {
            Navigate(Section.Experiments, true);
            FocusSetupAction();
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

        const string LooseModWarning = @"Loose DLL or ASI files in bin\mods require the normal renderer";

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
                var folder = Path.Combine(Files.Bin, "mods");
                if (Settings["Mods"] == "On" && Directory.Exists(folder) &&
                    Directory.EnumerateFiles(folder).Any(f => new[] { ".dll", ".asi" }.Contains(Path.GetExtension(f), StringComparer.OrdinalIgnoreCase)))
                    names.Add(LooseModWarning);
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
            {
                names.Add("Installed mods could not be checked");
            }
            return names.Distinct(StringComparer.OrdinalIgnoreCase).ToArray();
        }

        void FocusSetupAction()
        {
            if (PrepAction.IsEnabled) PrepAction.Focus();
            else if (PrepCheck.IsEnabled) PrepCheck.Focus();
            else Preparation.Focus();
        }

        void CheckOrDetails()
        {
            if (!FullPage) OpenFullRenderer();
            else if (Game == null) PickGame();
            else StartFull(FullAction.Check);
        }

        void SetupAction()
        {
            if (FullWorking) StopFullRenderer();
            else if (!FullPage)
            {
                fullSummary = false;
                Preparation.Visibility = Visibility.Collapsed;
                tabs[Current == Section.Search ? previous : Current].Focus();
            }
            else if (FullReady) Play();
            else StartFull(FullAction.Prepare);
        }

        void SetupButton(Button button, string id, string label, bool enabled)
        {
            if (!enabled && button.IsKeyboardFocused)
            {
                // Restore only if the user hasn't moved focus in the meantime.
                setupFocus = button;
                Preparation.Focus();
            }
            button.Content = label;
            AutomationProperties.SetAutomationId(button, "FullRenderer" + id);
            button.IsEnabled = enabled;
            if (enabled && setupFocus == button)
            {
                if (Preparation.IsKeyboardFocused) button.Focus();
                setupFocus = null;
            }
        }

        void UpdateSetupHeader()
        {
            // Keep the result in place while reading another page. The player
            // can dismiss it or return to setup without losing the page offset.
            if (FullPage || !FullSelected) fullSummary = false;
            Preparation.Visibility = Shown(FullPage || Preparing || fullSummary);
            PrepCheck.Visibility = PrepAction.Visibility = Shown(standardWarmup == null);
            if (standardWarmup != null) { ShowStandardWarmup(); return; }
            if (Preparation.Visibility != Visibility.Visible) return;
            PrepProgress.Visibility = Shown(FullWorking);
            PrepSummary.Visibility = Shown(!FullWorking);
            bool installed = FullWorking || FullRenderer.Enabled(Files);
            if (!FullPage) SetupButton(PrepCheck, "Details", "Details", true);
            else if (Game == null) SetupButton(PrepCheck, "Game", "Folder", !Running);
            else SetupButton(PrepCheck, "Check", "Check", installed && !Running);

            if (FullWorking)
            {
                if (fullStoppable)
                    SetupButton(PrepAction, "Stop", fullStopping ? "Stopping…" : "Stop", !fullStopping);
                else SetupButton(PrepAction, "Pending", FullReady ? "Play game" : "Prepare", false);
                ShowFullProgress();
                return;
            }

            bool checking = FullState == null || fullError != null;
            bool resume = !checking && FullState.CanPrepare && FullState.UsedBytes > 0;
            if (!FullPage) SetupButton(PrepAction, "Dismiss", "Dismiss", true);
            else if (FullReady) SetupButton(PrepAction, "Play", "Play game", installed && Game != null && !Running);
            else SetupButton(PrepAction, "Prepare", resume ? "Resume" : "Prepare",
                installed && Game != null && !Running && !checking && FullState.CanPrepare);
            if (Preparation.IsKeyboardFocused && !PrepAction.IsEnabled && PrepCheck.IsEnabled)
            {
                setupFocus = null;
                PrepCheck.Focus();
            }
            PrepTitle.Text = "ENGINEHOOK   /   EXPERIMENTAL";
            PrepStage.Text = fullError != null ? "Full renderer stopped"
                : !installed ? "Package incomplete" : Game == null ? "Choose a game"
                : fullStopped ? "Preparation stopped" : FullReady ? "Ready to play" : checking ? "Check your setup"
                : resume ? "Resume preparation" : FullState.CanPrepare ? "Ready to prepare" : "More space needed";
            PrepSummary.Text = fullError ?? (!installed ? @"Install the VINT package with bin\native\vint-native.exe."
                : Game == null ? "Select the folder containing MicrosoftGame.Config."
                : fullStopped ? "Check setup to resume from the last saved item."
                : checking ? "Check game support, hardware and free space. This does not convert any files."
                : FullState.Message);
            PrepSummary.ToolTip = PrepSummary.Text;
        }

        long RebuildBytes => FullRendererStatus.InitialBytes(Settings["ConversionMode"] == "Selective");
        bool CanRebuild => FullState?.Type == "status" &&
            FullRenderer.RebuildSpace(FullState.AvailableBytes, FullState.UsedBytes, RebuildBytes);

        void SetupDetails()
        {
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
            PipelineRow();
            DrawConversionMode();
            var folder = FullButton("Choose", "Choose", ChooseFullFolder, icon: "Folder");
            Row("Cache folder", FullFolder, folder);
            string space = FullState == null ? "Allow " + Space(RebuildBytes) + " of free space for the first conversion."
                : Space(FullState.AvailableBytes) + " free   ·   " + Space(FullState.UsedBytes) + " used   ·   " +
                  Space(FullState.RemainingBytes) + " still needed";
            var remove = FullButton("Remove", "Remove files", () => StartFull(FullAction.Remove));
            remove.IsEnabled &= FullState?.UsedBytes > 0;
            var rebuild = FullButton("Rebuild", "Clear & rebuild", () => StartFull(FullAction.Rebuild));
            rebuild.IsEnabled &= CanRebuild;
            if (!CanRebuild && FullState?.UsedBytes > 0)
                rebuild.ToolTip = "Rebuilding needs " + Space(RebuildBytes) + " including space freed by removing these files.";
            else rebuild.ToolTip = "Permanently remove the converted files and start a new conversion.";
            ToolTipService.SetShowOnDisabled(rebuild, true);
            rebuild.Margin = new Thickness(0,6,0,0);
            var storage = new StackPanel { Width = 168 };
            storage.Children.Add(remove);
            storage.Children.Add(rebuild);
            Row("Storage", space, storage);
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
            Row("VISE and Kerosene", "Insert opens VISE and F7 opens Kerosene. With either menu active, use F10 for graphics.",
                LabelText(Settings["ModMenu"] == "On" ? "Loader on" : "Loader off", 14, "Muted"));
            customViseStatus = Row("Custom VISE plugins and scripts", CustomViseStatus(),
                FullButton("Mods", "Manage mods", () => { Navigate(Section.Mods); Scroll.ScrollToTop(); }, "TextButton"));
            AutomationProperties.SetAutomationId(customViseStatus, "CustomViseStatus");
            string unavailable = string.Join("  ·  ", FullLimitations());
            if (unavailable.Length > 0)
                Row("Your unavailable choices", unavailable, unavailable == LooseModWarning
                    ? FullButton("LooseMods", "Mods settings", () => Navigate(Section.Mods), "TextButton")
                    : FullButton("Picture", "Picture settings", () => Navigate(Section.Picture), "TextButton"), true);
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
                Draw(true);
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
            if (!FullWorking) return;
            PrepTitle.Text = "ENGINEHOOK   /   " + (fullTask ?? "Preparing files").ToUpperInvariant();
            var step = fullProgress;
            string stage = (step?.Stage ?? "").Replace('_', ' ').Replace('-', ' ').Trim();
            if (stage.Length > 0) stage = char.ToUpperInvariant(stage[0]) + stage.Substring(1);
            bool stages = step?.HasStages == true;
            PrepStage.Text = stages ? $"Stage {step.StageIndex} of {step.StageCount}   ·   {stage}"
                : stage.Length > 0 ? stage : "Checking files…";
            PrepSegments.Visibility = Shown(stages);
            if (stages)
            {
                if (PrepSegments.Children.Count != step.StageCount)
                {
                    PrepSegments.Children.Clear();
                    for (int i = 0; i < step.StageCount; i++)
                    {
                        var segment = new ProgressBar { Style = StyleOf("PreparationBar"),
                            Margin = new Thickness(2,0,2,0), Foreground = BrushOf("Accent") };
                        AutomationProperties.SetName(segment, $"Stage {i + 1} of {step.StageCount}");
                        PrepSegments.Children.Add(segment);
                    }
                }
                int index = 1;
                foreach (ProgressBar segment in PrepSegments.Children)
                {
                    segment.Value = index < step.StageIndex ? 1 : index == step.StageIndex ? step.StageFraction : 0;
                    index++;
                }
            }
            string detail = string.IsNullOrWhiteSpace(step?.Message) ? "Waiting for progress…" : step.Message;
            if (step?.GroupCount > 1 && step.GroupIndex > 0 && step.GroupIndex <= step.GroupCount)
                detail = $"Group {step.GroupIndex} of {step.GroupCount}  ·  " + detail;
            if (step?.UsedBytes > 0) detail += "  ·  " + Space(step.UsedBytes) + " used";
            PrepStep.Text = fullStopping ? "Finishing the current item. Progress will be saved." : detail;
            PrepStep.ToolTip = PrepStep.Text;
            PrepBar.IsIndeterminate = !(step?.Total > 0);
            PrepBar.Value = step?.GroupFraction ?? 0;
            PrepCount.Text = step?.Total > 0 ? $"{step.Done:N0} / {step.Total:N0}" : "";
        }

        void StopFullRenderer()
        {
            if (!FullWorking || !fullStoppable || fullStopping) return;
            fullStopping = true;
            fullJob.Stop();
            UpdateSetupHeader();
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
            UpdateSetupHeader();
            await renderer.CopySaves(snapshot, back);
            await ReadFullSaves(renderer, snapshot);
            if (!firstPlay) Notify("Save files copied.");
            return true;
        }

        async Task RunFullRenderer(FullAction action)
        {
            if (Busy || Running || answer != null || !FullSelected) return;
            if (RestartForUpdate()) return;
            if (Game == null) { PickGame(); return; }
            if (!FullPage) OpenFullRenderer();
            if (action == FullAction.Prepare)
            {
                if (FullState?.CanPrepare != true) return;
                if (!await Ask("Prepare the full renderer?",
                    FullFolder + "\n\nAllow " + Space(FullState.RemainingBytes) + " more space. This can take a long time and uses the CPU heavily. Stop or close VINT to save progress and resume later. Keep the original game installed.",
                    FullState.UsedBytes > 0 ? "Resume" : "Prepare files")) return;
            }
            long rebuildSize = 0;
            if (action == FullAction.Rebuild)
            {
                if (!CanRebuild) return;
                var checkedState = FullState;
                rebuildSize = checkedState.UsedBytes;
                string mode = Settings["ConversionMode"], folder = FullFolder;
                if (!await Ask("Clear and rebuild converted files?",
                    folder + "\n\nPermanently delete " + Space(rebuildSize) + " of converted files, then start a new " +
                    mode + " conversion. This cannot be undone. Allow " + Space(RebuildBytes) +
                    " after clearing. Saves, settings and the original game stay in place. You can stop and resume the new conversion.",
                    "Clear & rebuild")) return;
                if (!CanRebuild || FullState != checkedState || FullFolder != folder || Settings["ConversionMode"] != mode)
                {
                    Notify("Setup changed. Check the folder and conversion mode again.", true);
                    return;
                }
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
                fullStopped = false;
                fullProgress = null;
                fullTask = action switch {
                    FullAction.Check => "Checking setup",
                    FullAction.Rebuild => "Checking before rebuild",
                    FullAction.Prepare => "Preparing files",
                    FullAction.WarmPipelines => "Warming up pipelines",
                    FullAction.Play => "Preparing to play",
                    FullAction.Remove => "Removing converted files",
                    _ => "Checking saves"
                };
                if (PageHost.IsKeyboardFocusWithin)
                {
                    setupFocus = PrepAction;
                    Preparation.Focus();
                }
                SetBusy(false);
                UpdateSetupHeader();
                if (!await Flush() || closeAfterFull) return;
                Status.Text = fullTask;
                if (action == FullAction.Rebuild)
                {
                    void Report(string title)
                    {
                        Status.Text = fullTask = title;
                        UpdateSetupHeader();
                    }
                    FullState = await FullRenderer.ClearForRebuild(rebuildSize, RebuildBytes,
                        () => renderer.Status(snapshot, Machine), async expected =>
                        {
                            Report("Clearing files");
                            var removed = await renderer.Remove(snapshot, expected);
                            FullState = null;
                            Report("Checking cleared folder");
                            return removed;
                        }, () => closeAfterFull);
                    if (closeAfterFull) return;
                    Report("Preparing files");
                }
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
                var display = new PreparationDisplay();
                var progress = new Progress<FullRendererStatus>(step =>
                {
                    if (step == null || fullJob != renderer || fullStarted || closed) return;
                    if (action == FullAction.Play && step.Type == "started")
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
                    display.Update(step, ShowFullProgress, Files.Logs);
                });
                fullStoppable = true;
                UpdateSetupHeader();
                if (action == FullAction.Prepare || action == FullAction.Rebuild || action == FullAction.WarmPipelines)
                {
                    var result = action == FullAction.WarmPipelines
                        ? await renderer.WarmPipelines(snapshot, Machine, progress)
                        : await renderer.Prepare(snapshot, Machine, progress);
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
                fullStopped = true;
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
                    fullSummary = !FullPage && FullSelected && !closeAfterFull &&
                        (fullError != null || action == FullAction.Check || action == FullAction.Prepare ||
                            action == FullAction.Rebuild || action == FullAction.WarmPipelines || fullStopped);
                    Draw(true);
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
