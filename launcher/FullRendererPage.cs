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
    // Background status is read-only. Foreground actions drain it before taking the renderer lock.
    internal partial class Shell
    {
        enum FullAction { Check, Verify, Prepare, WarmPipelines, Play, Benchmark, Recover, Remove, RemoveLegacy, Rebuild }
        const string VerifyTask = "Checking game files";
        const string BenchmarkTask = "City benchmark";
        const string Releases = "https://github.com/vint-vi/vint/releases";

        bool fullStarted, fullStoppable, fullStopping, closeAfterFull;
        bool legacySaves;
        FullRenderer fullJob;
        internal FullRendererStatus FullState;
        FullRendererStatus fullProgress;
        string fullError, fullLog, fullTask, saveIssue, fileCheck;
        bool fullStopped, fullSummary;
        Button setupFocus;

        bool FullPage => Current == Section.System;
        bool FullWorking => fullJob != null && !fullStarted;
        bool Preparing => FullWorking;
        bool FullReady => FullState?.Ready == true;
        string FullFolder => string.IsNullOrWhiteSpace(Settings["FullRendererFolder"])
            ? FullRenderer.DefaultFolder(Files) : Settings["FullRendererFolder"];

        void ClearFullState()
        {
            FullState = fullProgress = null;
            fullError = fullLog = saveIssue = fileCheck = null;
            fullStopped = fullSummary = resumeSetup = false;
            legacySaves = false;
        }

        void OpenFullRenderer()
        {
            Navigate(Section.System);
            FocusSetupAction();
        }

        Button FullButton(string id, string label, Action action, string style = null, string icon = null)
        {
            var button = ButtonFor(label, action, style, icon);
            AutomationProperties.SetAutomationId(button, "FullRenderer" + id);
            button.IsEnabled = !Running;
            return button;
        }

        static string Space(long bytes) => bytes > 0 && bytes < (1L << 20) ? bytes.ToString("N0") + " bytes"
            : bytes > 0 && bytes < (1L << 30) ? (bytes / 1048576.0).ToString("0.#") + " MiB"
            : (bytes / 1073741824.0).ToString("0.#") + " GiB";

        const string LooseModWarning = @"Loose DLL or ASI files in bin\mods are no longer loaded. Use compatible custom VISE plugins in Mods";

        string[] FullLimitations()
        {
            var names = new List<string>(FullRenderer.Unsupported(DisplaySettings, Machine));
            if (Settings["DirectDataMods"] == "On" && Settings["ConversionMode"] == "Direct" && Settings["ModMenu"] == "On")
                names.Add("Direct data mods are paused while the VISE loader is on");
            bool Installed(string effect) => File.Exists(Path.Combine(Files.Bin, "native", "amd_fidelityfx_" + effect + "_dx12.dll"));
            if (FullRenderer.Generate(DisplaySettings) && !Installed("framegeneration"))
                names.Add("Missing the frame generation DLL");
            if (DisplaySettings["RayRegeneration"] == "On" && !Installed("denoiser"))
                names.Add("Missing the denoiser DLL");
            try
            {
                var folder = Path.Combine(Files.Bin, "mods");
                if (Directory.Exists(folder) &&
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
            if (FullPage || FullReady) fullSummary = false;
            Preparation.Visibility = Shown(FullPage || Preparing || fullSummary && Current != Section.Overview);
            if (Preparation.Visibility != Visibility.Visible) return;
            PrepAction.Visibility = Shown(!FullPage || FullWorking || !FullReady);
            PrepProgress.Visibility = Shown(FullWorking);
            PrepSummary.Visibility = Shown(!FullWorking);
            bool installed = FullWorking || RendererPresent;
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
            bool resume = !checking && ResumeSetup;
            if (!FullPage) SetupButton(PrepAction, "Dismiss", "Dismiss", true);
            else if (FullReady) SetupButton(PrepAction, "Play", "Play", false);
            else SetupButton(PrepAction, "Prepare", resume ? "Resume" : "Prepare",
                installed && Game != null && !Running && !checking && FullState.CanPrepare);
            if (Preparation.IsKeyboardFocused && !PrepAction.IsEnabled && PrepCheck.IsEnabled)
            {
                setupFocus = null;
                PrepCheck.Focus();
            }
            PrepTitle.Text = "VINT   /   RENDERER";
            PrepStage.Text = fullError != null ? "Renderer stopped"
                : !installed ? "Renderer needed" : Game == null ? "Choose a game"
                : CheckingFirst ? "Checking your setup" : fullStopped ? "Preparation stopped" : FullReady ? "Ready to play" : checking ? "Check your setup"
                : resume ? "Resume preparation" : FullState.CanPrepare ? "Ready to prepare" : "More space needed";
            PrepSummary.Text = CheckingFirst ? checkingReason : fullError ?? (!installed ? "Choose Download renderer, or extract the full VINT package over this folder."
                : Game == null ? "Select the folder containing MicrosoftGame.Config."
                : fullStopped ? "Resume to continue where you stopped."
                : checking ? "Check game support, hardware and free space. This does not convert any files."
                : SetupDescription());
            PrepSummary.ToolTip = PrepSummary.Text;
        }

        static string SetupMessage(string message) => message switch {
            "No pipeline recipes yet. Play once to record them." => "Play once to record which graphics effects to warm up.",
            "Ready to play. Pipeline warmup is optional." => "Shader warmup is optional.",
            "Archive pieces need preparation" => "Prepare the game archives before playing.",
            "the shaders are not translated" => "Prepare the shaders for this version of the game and renderer.",
            _ => message
        };

        string SetupDescription()
        {
            string message = FullState.Message;
            if (FullReady && (string.IsNullOrWhiteSpace(message) || message == "Ready to play." ||
                message == "Preparation complete")) return SetupLine();
            return SetupMessage(message);
        }

        long RebuildBytes => FullRendererStatus.InitialBytes(Settings["ConversionMode"]);
        string PreparedFiles => DirectMode ? "Direct files" : "converted files";
        string PreparedFolder => DirectMode ? Path.Combine(FullFolder, "enginehook", "direct") : FullFolder;
        string DirectScope => DirectMode ? "This includes recognized versioned Direct folders. Full and Selective files stay in place. " : "";
        string EarlierFolder => Path.Combine(FullFolder, "enginehook");
        bool CanRemoveLegacy => DirectMode && FullReady && FullState.LegacyBytes > 0;
        bool CanRebuild => FullState?.Type == "status" &&
            FullRenderer.RebuildSpace(FullState.AvailableBytes, FullState.UsedBytes, RebuildBytes);

        static readonly Option AllQuality = new Option("FullQuality",
            "Quality level", $"Sets {NativeGraphics.PresetFields.Count()} detail settings at once. Rows you change afterwards make this Custom.",
            string.Join("|", FullRenderer.QualityLevels));

        // The selected level is a readout of the actual individual choices,
        // including F10 saves. Custom is never a preset sent to the renderer.
        Action refreshQuality;
        ComboBox QualityControl()
        {
            var combo = new ComboBox();
            bool refreshing = false;
            void Refresh()
            {
                refreshing = true;
                string selected = FullRenderer.CurrentQuality(nativeValues);
                var choices = AllQuality.Values.Select(AllQuality.Caption).ToList();
                if (selected == "Custom") choices.Insert(0, selected);
                combo.ItemsSource = choices;
                combo.SelectedItem = AllQuality.Caption(selected);
                refreshing = false;
            }
            refreshQuality = Refresh;
            Refresh();
            combo.SelectionChanged += (_, _) =>
            {
                if (refreshing || !(combo.SelectedItem is string item) || item == "Custom") return;
                string level = AllQuality.Values.Single(v => AllQuality.Caption(v) == item);
                FullRenderer.ApplyQuality(Settings, level);
                Changed();
                Draw(true);
            };
            combo.PreviewMouseWheel += ForwardWheel;
            return combo;
        }

        void ApplyConsole(string console)
        {
            FullRenderer.RecordEdit(Settings, "Console", console);
            Changed();
            Draw(true);
        }

        void RendererHeading(string group)
        {
            Button action = null;
            if (group == AllQuality.Group)
            {
                string console = DisplaySettings["Console"];
                action = ButtonFor("Use profile for all", () => ApplyConsole(console), "TextButton", "Refresh");
                AutomationProperties.SetAutomationId(action, "FullReapplyProfile");
                action.IsEnabled = console is "PS5" or "PS5 Pro" or "Series S" or "Series X";
            }
            Heading(group, action);
            ((FrameworkElement)ContentStack.Children[ContentStack.Children.Count - 1]).Tag = group;
            Line();
        }

        void RendererPage()
        {
            refreshQuality = null;
            Heading("Setup", first: true);
            Line();
            Row("Installation", RendererPresent ? "Direct reads the installed game files. Your VINT saves, settings and mods stay where they are."
                : "This installation has no renderer yet. VINT downloads the full package from GitHub and checks it before use.",
                RendererPresent ? LabelText("Installed", 14, "Muted") : FullButton("Download", "Download renderer", DownloadRenderer));
            SetupDetails();
        }

        void SetupDetails()
        {
            if (fullError != null)
            {
                var log = FullButton("Log", "Open log", OpenFullLog);
                log.Visibility = Shown(File.Exists(fullLog));
                Row("Renderer stopped", fullError, log, true);
                if (fullError == FullRenderer.UploadHelp || fullError == FullRenderer.ProcessorHelp)
                    Row("Hardware compatibility", "If this PC cannot run Direct, use an earlier release that includes the standard renderer. Extract it to its own folder and turn off updates there.",
                        FullButton("CompatibleReleases", "View releases", () =>
                        {
                            try
                            {
                                using var opened = Process.Start(new ProcessStartInfo(Releases) { UseShellExecute = true });
                            }
                            catch (Exception error) { Notify(error.Message, true); }
                        }, "TextButton"));
            }
            RendererHeading("Storage");
            DrawConversionMode();
            var folder = FullButton("Choose", "Choose", ChooseFullFolder, icon: "Folder");
            Row("Cache folder", FullFolder, folder);
            string space = FullState?.Type == "remembered" ? Space(FullState.UsedBytes) + " used at the last check." : FullState == null ? "Allow " + Space(RebuildBytes) + " of free space for initial setup."
                : Space(FullState.AvailableBytes) + " free   ·   " + Space(FullState.UsedBytes) + " used" +
                  (FullState.Ready ? "" : "   ·   " + Space(FullState.RemainingBytes) + " still needed");
            Row("Cache space", space, LabelText(Settings["ConversionMode"], 14, "Muted"));
            var details = LabelText(DirectMode
                ? "Prepare checks the archives, builds a small index and prepares shaders and known pipelines. You can stop and resume."
                : "The first conversion can take a long time and uses the CPU heavily. You can stop and resume it.",
                13.5, "Muted", wrap: true);
            details.Margin = new Thickness(0,12,0,0);
            ContentStack.Children.Add(details);
            if (Machine.Ram > 0 && Machine.Ram < 32)
                ContentStack.Children.Add(LabelText("You have " + Machine.Ram + " GB of RAM. We recommend at least 32 GB.", 14, "Error", wrap: true));

            RendererHeading("Shaders");
            PipelineRow();
        }

        void SaveAndMaintenanceRows()
        {
            RendererHeading("Saves");
            Row("Saves and backups", "Open your game saves and automatic backups.",
                ButtonFor("Open folder", () => Open("data"), icon:"Open", trail:true));
            if (saveIssue != null) ContentStack.Children.Add(LabelText(saveIssue, 14, "Error", wrap: true));
            var recover = FullButton("Import", "Recover earlier saves", () => StartFull(FullAction.Recover));
            recover.IsEnabled &= legacySaves;
            Row("VINT profile", legacySaves
                ? "An older version of this renderer has different story slots. Recover them only if you want to replace matching VINT slots."
                : "Your player, setup and story saves. VINT backs them up before Play.", recover);

            MoreGroup("Maintenance", ShowMaintenance, () => !DirectMode && Settings["TextureReaders"] != "1" ? 1 : 0);
        }

        void ShowMaintenance()
        {
            if (!DirectMode) DrawReaders();
            var verify = FullButton("Verify", "Check game files", () => StartFull(FullAction.Verify));
            verify.IsEnabled &= Game != null && RendererPresent;
            Row("Game file integrity", fileCheck ?? "Optional. Read the original archives to check for damage. This can take time and leaves the game files unchanged.", verify);
            var remove = FullButton("Remove", "Remove files", () => StartFull(FullAction.Remove));
            remove.IsEnabled &= FullState?.Type == "status" && FullState.UsedBytes > 0;
            var rebuild = FullButton("Rebuild", "Clear & rebuild", () => StartFull(FullAction.Rebuild));
            rebuild.IsEnabled &= CanRebuild;
            if (!CanRebuild && FullState?.Type == "status" && FullState.UsedBytes > 0)
                rebuild.ToolTip = "Rebuilding needs " + Space(RebuildBytes) + " including space freed by removing these files.";
            else rebuild.ToolTip = DirectMode ? "Rebuild Direct only. Full and Selective files stay in place."
                : "Permanently remove the converted files and start a new conversion.";
            ToolTipService.SetShowOnDisabled(rebuild, true);
            rebuild.Margin = new Thickness(0,6,0,0);
            var storage = new StackPanel { Width = 168 };
            storage.Children.Add(remove);
            storage.Children.Add(rebuild);
            Row("Prepared files", "Remove this mode’s files or start again with the current renderer.", storage);
            if (CanRemoveLegacy)
            {
                var legacy = FullButton("RemoveLegacy", "Remove old files", () => StartFull(FullAction.RemoveLegacy));
                Row("Earlier conversions", Space(FullState.LegacyBytes) + " in " + EarlierFolder +
                    ". Remove only if you no longer need Full or Selective.", legacy);
            }
            customViseStatus = Row("Custom VISE plugins and scripts", CustomViseStatus(),
                FullButton("Mods", "Manage mods", () => { Navigate(Section.Mods); Scroll.ScrollToTop(); }, "TextButton"));
            AutomationProperties.SetAutomationId(customViseStatus, "CustomViseStatus");
            string unavailable = string.Join("  ·  ", FullLimitations());
            if (unavailable.Length > 0)
                Row("Your unavailable choices", unavailable, unavailable == LooseModWarning
                    ? FullButton("LooseMods", "Mods settings", () => Navigate(Section.Mods), "TextButton")
                    : FullButton("Picture", "Picture settings", () => Navigate(Section.Picture), "TextButton"), true);
        }

        async void ChooseFullFolder()
        {
            if (Running || Busy) return;
            try
            {
                var path = await ChooseFolder("Choose a renderer cache folder", FullFolder);
                if (path == null) return;
                path = Path.GetFullPath(path);
                if (Game == null) Paths.CheckOutput(path);
                else new FullRenderer(Files, path).ValidateFolders(Settings, Game);
                Settings["FullRendererFolder"] = path;
                ClearFullState();
                Changed();
                Draw(true);
                BeginCheck(forget: true, reason: "Your cache folder changed. Checking.");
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
            PrepTitle.Text = "VINT   /   " + (fullTask ?? "Preparing files").ToUpperInvariant();
            var step = fullProgress;
            string stage = (step?.Stage ?? "").Replace('_', ' ').Replace('-', ' ').Trim();
            if (stage == "pieces") stage = "game archives";
            if (stage == "pipeline inspection") stage = "checking shaders";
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
            string detail = string.IsNullOrWhiteSpace(step?.Message) ? "Waiting for progress…" : SetupMessage(step.Message);
            if (step?.GroupCount > 1 && step.GroupIndex > 0 && step.GroupIndex <= step.GroupCount)
                detail = $"Group {step.GroupIndex} of {step.GroupCount}  ·  " + detail;
            if (step?.UsedBytes > 0) detail += "  ·  " + Space(step.UsedBytes) + " used";
            PrepStep.Text = !fullStopping ? detail : fullTask == VerifyTask ? "Stopping the game file check…"
                : fullTask == BenchmarkTask ? "Stopping the city benchmark…"
                : "Finishing the current item. Progress will be saved.";
            PrepStep.ToolTip = PrepStep.Text;
            if (Current == Section.Overview && setupSummary != null) setupSummary.Text = SetupLine();
            PrepBar.IsIndeterminate = !(step?.Total > 0);
            PrepBar.Value = step?.GroupFraction ?? 0;
            PrepCount.Text = step?.Total > 0 ? $"{step.Done:N0} / {step.Total:N0}" : "";
        }

        void StopFullRenderer()
        {
            if (!FullWorking || !fullStoppable || fullStopping) return;
            fullStopping = true;
            fullJob.Stop();
            UpdatePlay();
            UpdateSetupHeader();
        }

        async void StartFull(FullAction action) => await RunFullRenderer(action);

        async Task ReadFullSaves(FullRenderer renderer, Values snapshot, System.Threading.CancellationTokenSource check = null)
        {
            try
            {
                bool found = await Task.Run(() => renderer.HasLegacyProgress(snapshot));
                if (check != null && check != confirming) return;
                legacySaves = found;
                saveIssue = null;
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
            {
                if (check != null && check != confirming) return;
                legacySaves = false;
                saveIssue = e.Message;
            }
        }

        async Task<bool> RecoverEarlier(FullRenderer renderer, Values snapshot, bool firstPlay)
        {
            var dates = await Task.Run(() => renderer.SaveSummary(snapshot));
            if (closeAfterFull) return false;
            var detail = dates + "\n\nThe renderer now uses your VINT profile. Recovery backs it up, replaces matching story slots and keeps existing player and setup data. The older files stay in place.";
            if (!await Ask("Recover earlier saves?", detail, "Recover saves",
                skip: firstPlay ? "Use VINT saves" : null)) return false;
            if (skipped) return true;
            fullTask = "Recovering saves";
            UpdateSetupHeader();
            await renderer.RecoverLegacySaves(snapshot);
            await ReadFullSaves(renderer, snapshot);
            if (!firstPlay) Notify("Earlier saves recovered.");
            return true;
        }

        async Task RunFullRenderer(FullAction action)
        {
            if (Busy || Running || answer != null) return;
            if (RestartForUpdate()) return;
            if (Game == null) { PickGame(); return; }
            if (action == FullAction.Benchmark)
            {
                if (!FullReady)
                {
                    OpenFullRenderer();
                    Notify("Check setup and finish preparation before running the city benchmark.");
                    return;
                }
                if (!await Ask("Run the city benchmark?",
                    "Fly the same city route twice with your picture settings, first to warm up, then to measure 60 seconds. " +
                    "The benchmark uses private data, disables mods and lifts the frame cap and V-sync. It leaves your saves alone.\n\n" +
                    "Keep the game in focus and leave menus closed. Use Stop in the launcher to cancel.",
                    "Run benchmark")) return;
            }
            else if (!FullPage && action != FullAction.Play && action != FullAction.Prepare) OpenFullRenderer();
            if (action == FullAction.Prepare)
            {
                if (FullState?.CanPrepare != true) return;
                if (!await Ask("Prepare the renderer?",
                    FullFolder + "\n\n" + (FullState.Type == "remembered" ? "Free space will be checked first. " :
                        "Allow " + Space(FullState.RemainingBytes) + " more space. ") +
                    (DirectMode ? "Direct reads your original archives during play and may use more CPU time. Earlier conversions stay in place. "
                        : "This can take a long time and uses the CPU heavily. ") +
                    "Stop or close VINT to save progress and resume later. Keep the original game installed.",
                    ResumeSetup ? "Resume" : "Prepare")) return;
            }
            long confirmedBytes = 0;
            if (action == FullAction.Rebuild)
            {
                if (!CanRebuild) return;
                var checkedState = FullState;
                confirmedBytes = checkedState.UsedBytes;
                string mode = Settings["ConversionMode"], folder = FullFolder;
                if (!await Ask("Clear and rebuild " + PreparedFiles + "?",
                    PreparedFolder + "\n\nPermanently delete " + Space(confirmedBytes) + " of " + PreparedFiles +
                    ", then start " + mode + " setup again. This cannot be undone. Allow " + Space(RebuildBytes) +
                    " after clearing. " + DirectScope +
                    "Saves, settings and the original game stay in place. You can stop and resume preparation.",
                    "Clear & rebuild")) return;
                if (!CanRebuild || FullState != checkedState || FullFolder != folder || Settings["ConversionMode"] != mode)
                {
                    Notify("Setup changed. Check the folder and conversion mode again.", true);
                    return;
                }
            }
            if (action == FullAction.RemoveLegacy)
            {
                if (!CanRemoveLegacy) return;
                var checkedState = FullState;
                string folder = EarlierFolder;
                confirmedBytes = checkedState.LegacyBytes;
                if (!await Ask("Remove earlier conversions?",
                    folder + "\n\nPermanently delete " + Space(confirmedBytes) + " of Full and Selective files from the earlier storage folders and their recognized versions. " +
                    "This cannot be undone. Switching back will require preparation again. Direct files, saves, settings and the original game stay in place.",
                    "Remove old files")) return;
                if (!CanRemoveLegacy || FullState != checkedState || FullState.LegacyBytes != confirmedBytes || EarlierFolder != folder)
                {
                    Notify("Setup changed. Check the folder and conversion mode again.", true);
                    return;
                }
            }
            if (action == FullAction.Remove)
            {
                if (FullState?.Type != "status" || FullState.UsedBytes <= 0) return;
                var checkedState = FullState;
                confirmedBytes = checkedState.UsedBytes;
                string folder = PreparedFolder;
                if (!await Ask("Remove " + PreparedFiles + "?",
                    folder + "\n\nRemove " + Space(confirmedBytes) + " of " + PreparedFiles +
                    ". You will need to prepare them again before using this mode. " +
                    DirectScope + "Saves and settings stay in place.", "Remove files")) return;
                if (FullState != checkedState || PreparedFolder != folder) return;
            }
            if (action == FullAction.Play)
            {
                if (!FullReady) return;
                ReloadNative();
                ProjectNative();
                var unsupported = FullLimitations().Where(item => item.StartsWith("Missing ", StringComparison.Ordinal)).ToArray();
                if (unsupported.Length > 0 && !await Ask("Play without these settings?",
                    DisplaySettings["Console"] + " is the starting profile. Supported overrides and saved F10 edits still apply.\n\n" +
                    "•  " + string.Join("\n•  ", unsupported), "Play game")) return;
                if (!await ConfirmPlay()) return;
            }
            CancelRunnerCheck();
            HideNotice();
            Running = true;
            var snapshot = new Values(Settings);
            var previousState = WindowState;
            bool played = false;
            Task startedReceipt = Task.CompletedTask;
            try
            {
                var renderer = new FullRenderer(Files, FullFolder);
                fullJob = renderer;
                fullError = fullLog = null;
                fullStopped = false;
                fullProgress = null;
                fullTask = action switch {
                    FullAction.Check => "Checking setup",
                    FullAction.Verify => VerifyTask,
                    FullAction.RemoveLegacy => "Removing earlier conversions",
                    FullAction.Rebuild => "Checking before rebuild",
                    FullAction.Prepare => "Preparing files",
                    FullAction.WarmPipelines => "Shader warmup",
                    FullAction.Play => "Preparing to play",
                    FullAction.Benchmark => BenchmarkTask,
                    FullAction.Remove => "Removing " + PreparedFiles,
                    _ => "Checking saves"
                };
                if (PageHost.IsKeyboardFocusWithin)
                {
                    setupFocus = PrepAction;
                    Preparation.Focus();
                }
                SetBusy(false);
                if (Current == Section.Overview) Draw(true);
                UpdateSetupHeader();
                await StopCheck();
                if (!await Flush() || closeAfterFull) return;
                if (action == FullAction.Rebuild || action == FullAction.Remove)
                    await FullRenderer.ForgetAsync(Files);
                Status.Text = fullTask;
                if (action == FullAction.Rebuild)
                {
                    void Report(string title)
                    {
                        Status.Text = fullTask = title;
                        UpdateSetupHeader();
                    }
                    FullState = await FullRenderer.ClearForRebuild(confirmedBytes, RebuildBytes,
                        () => renderer.Status(snapshot, Machine), async expected =>
                        {
                            Report("Clearing files");
                            var removed = await renderer.Remove(snapshot, expected, rebuild: true);
                            FullState = null;
                            Report("Checking cleared folder");
                            return removed;
                        }, () => closeAfterFull);
                    if (closeAfterFull) return;
                    Report("Preparing files");
                }
                if (action == FullAction.Remove)
                {
                    var removed = await renderer.Remove(snapshot, confirmedBytes);
                    ClearFullState();
                    Notify("Removed " + Space(removed) + " of " + PreparedFiles + ".");
                    return;
                }
                if (action == FullAction.RemoveLegacy)
                {
                    await renderer.RemoveLegacy(snapshot, confirmedBytes);
                    FullState = await renderer.Status(snapshot, Machine);
                    Notify("Removed " + Space(confirmedBytes) + " of earlier conversions.");
                    return;
                }
                if (action == FullAction.Recover)
                {
                    await RecoverEarlier(renderer, snapshot, false);
                    return;
                }
                if (action == FullAction.Check)
                {
                    FullState = await renderer.Status(snapshot, Machine);
                    await renderer.RememberAsync(snapshot, Machine, FullState);
                    await ReadFullSaves(renderer, snapshot);
                    return;
                }
                if (action == FullAction.Play)
                {
                    await ReadFullSaves(renderer, snapshot);
                    if (closeAfterFull) return;
                    if (saveIssue != null) throw new IOException(saveIssue);
                    if (legacySaves && !renderer.ReviewedLegacy(snapshot))
                    {
                        if (!await RecoverEarlier(renderer, snapshot, true)) return;
                        renderer.MarkReviewed(snapshot);
                    }
                    fullTask = "Preparing to play";
                }
                if (closeAfterFull) return;
                var display = new PreparationDisplay();
                var progress = new Progress<FullRendererStatus>(step =>
                {
                    if (step == null || fullJob != renderer || fullStarted || closed) return;
                    if (action == FullAction.Play && step.Type == "started")
                    {
                        fullStarted = played = true;
                        startedReceipt = renderer.RememberAsync(snapshot, Machine, renderer.LastCheck);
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
                UpdatePlay();
                UpdateSetupHeader();
                if (action == FullAction.Benchmark)
                {
                    var result = await renderer.Benchmark(snapshot, Machine, progress);
                    if (closeAfterFull || closed) return;
                    fullStoppable = false;
                    UpdateSetupHeader();
                    if (result.Type == "stopped") Notify("Benchmark stopped.");
                    else if (await Ask("City benchmark report", result.Message + "\n\n" + result.Log, "Open report"))
                        OpenRecording(renderer.BenchmarkFile(result.Log));
                    return;
                }
                if (action == FullAction.Verify)
                {
                    fileCheck = null;
                    var result = await renderer.VerifyFiles(snapshot, Machine, progress);
                    fileCheck = result?.Type switch {
                        "verified" => "Streamed archive data passed the file check.",
                        "stopped" => "File check stopped. Start again to check all streamed archive data.",
                        _ => throw new IOException("The game file check did not finish.")
                    };
                    if (!closeAfterFull) Notify(fileCheck);
                    return;
                }
                if (action == FullAction.Prepare || action == FullAction.Rebuild || action == FullAction.WarmPipelines)
                {
                    var result = action == FullAction.WarmPipelines
                        ? await renderer.WarmPipelines(snapshot, Machine, progress)
                        : await renderer.Prepare(snapshot, Machine, progress);
                    if (result.Type != "stopped")
                    {
                        FullState = result;
                        await renderer.RememberAsync(snapshot, Machine, result);
                        await ReadFullSaves(renderer, snapshot);
                        return;
                    }
                }
                else if (await renderer.Play(snapshot, Machine, progress) == 0)
                {
                    if (!closed)
                    {
                        await ReadFullSaves(renderer, snapshot);
                        played = true;
                        if (!closed) Notify("Game closed.");
                    }
                    return;
                }
                fullStopped = true;
                if (action == FullAction.Prepare || action == FullAction.Rebuild)
                {
                    var paused = new FullRendererStatus { Type = "stopped", UsedBytes = FullState?.UsedBytes ?? 0 };
                    await renderer.RememberAsync(snapshot, Machine, paused);
                    resumeSetup = true;
                }
            }
            catch (Exception e)
            {
                if (action == FullAction.Play && fullJob?.LastCheck is FullRendererStatus state && !state.Ready)
                {
                    FullState = state;
                    fullError = null;
                    await fullJob.RememberAsync(snapshot, Machine, state);
                    OpenFullRenderer();
                    return;
                }
                fullError = e.Message;
                fullLog = fullJob?.LogPath;
                if (action != FullAction.Benchmark) FullState = null;
            }
            finally
            {
                await startedReceipt;
                if (fullStarted && WindowState == WindowState.Minimized && !closed) WindowState = previousState;
                fullJob = null;
                Running = fullStarted = fullStoppable = fullStopping = false;
                if (!closed)
                {
                    SetBusy(false);
                    if (revision == persisted) Status.Text = "Settings loaded";
                    fullSummary = !FullPage && !closeAfterFull && (!FullReady || fullError != null) &&
                        (fullError != null || action == FullAction.Check || action == FullAction.Prepare ||
                            action == FullAction.Rebuild || action == FullAction.WarmPipelines || fullStopped);
                    ReloadNative();
                    Draw(true);
                    if (!closeAfterFull && (played || fullStopped || action == FullAction.Remove))
                        BeginCheck(recall: fullStopped || played);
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
