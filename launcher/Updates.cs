using System;
using System.IO;
using System.Net.Http;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        CancellationTokenSource runnerCheck;
        Button checkButton;
        TextBlock runnerNote;
        string runnerStatus, updatedLauncher;
        bool closed;
        internal bool AutomaticUpdates => string.Equals(Settings["AutoUpdate"], "On", StringComparison.OrdinalIgnoreCase);

        void ShowVersion()
        {
            BuildLabel.Text = string.IsNullOrWhiteSpace(Files.Version) ? "VINT Launcher" : "VINT  " + Files.Version;
            BuildLabel.ToolTip = BuildLabel.Text;
            BuildLabel.TextTrimming = TextTrimming.CharacterEllipsis;
        }

        void RunnerControls()
        {
            Heading("VINT updates");
            Line();
            var toggle = new ToggleButton { Style = StyleOf("Switch"), IsChecked = AutomaticUpdates };
            AutomationProperties.SetAutomationId(toggle, "AutoUpdate");
            AutomationProperties.SetName(toggle, "Update on startup");
            toggle.Click += (_, _) =>
            {
                Settings["AutoUpdate"] = toggle.IsChecked == true ? "On" : "Off";
                if (!AutomaticUpdates) CancelRunnerCheck();
                Changed();
            };
            Row("Update on startup", "Update VINT, the launcher and installed renderer files from GitHub. Keep your settings, saves, mods and converted files.", toggle);
            checkButton = ButtonFor(updatedLauncher != null ? "Restart launcher" : "Check and update", () =>
            {
                if (!RestartForUpdate()) _ = CheckRunnerAsync(false);
            });
            AutomationProperties.SetAutomationId(checkButton, "CheckRunner");
            checkButton.IsEnabled = CanCheckUpdate;
            runnerNote = Row("Windows x64", runnerStatus ?? (Running ? "Finish the session before updating."
                : !RendererPresent ? @"Missing bin\native\vint-native.exe. Choose Download renderer." : string.IsNullOrEmpty(Files.Version) ?
                "Local build" : "Installed package " + Files.PackageVersion), checkButton);
        }

        bool CanCheckUpdate => !Running && runnerCheck == null && (RendererPresent || updatedLauncher != null);

        void RunnerStatus(string message)
        {
            runnerStatus = message;
            if (Current != Section.Tools) return;
            // Preserve focus, selection and unsaved edits in the Advanced field.
            if (runnerNote != null) runnerNote.Text = message;
            if (checkButton != null) checkButton.IsEnabled = CanCheckUpdate;
        }

        bool RestartForUpdate()
        {
            if (updatedLauncher == null) return false;
            if (!Busy && !Running && answer == null) _ = OfferRestart();
            return true;
        }

        async Task OfferRestart()
        {
            if (!await Ask("Restart VINT?", "The update is installed. Restart the launcher before using the new files.", "Restart")) return;
            commitRate?.Invoke();
            SetBusy(true);
            try
            {
                if (!await Flush()) return;
                string path = PackageFiles.PathAt(Files.Root, PackageFiles.Launcher);
                using var input = File.OpenRead(path);
                if (RunnerAsset.Hash(input) != updatedLauncher) throw new InvalidDataException();
                using var process = System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(path)
                    { WorkingDirectory = Files.Root, UseShellExecute = false });
                if (process == null) throw new IOException();
                closeWhenClean = true;
                Close();
            }
            catch (Exception) { Notify("Couldn’t restart VINT. Reopen the updated launcher manually.", true); }
            finally { if (!closed) SetBusy(false); }
        }

        // Only an explicit download can repair an old package without a renderer.
        void DownloadRenderer()
        {
            if (Busy || Running || answer != null || RestartForUpdate()) return;
            Navigate(Section.Tools);
            _ = CheckRunnerAsync(false, downloadRenderer: true);
        }

        internal void CancelRunnerCheck() => runnerCheck?.Cancel();

        internal async Task CheckRunnerAsync(bool startup, HttpMessageHandler handler = null,
            Func<string,string> versionReader = null, bool downloadRenderer = false)
        {
            if (updatedLauncher != null || runnerCheck != null || closed || closing || Busy || Running || answer != null ||
                (!RendererPresent && !downloadRenderer) ||
                (startup && !AutomaticUpdates)) return;
            var store = Files;
            using var cancel = new CancellationTokenSource();
            runnerCheck = cancel;
            RunnerStatus(RendererPresent ? "Checking for a newer VINT package…" : "Checking for the renderer…");
            var progress = new Progress<string>(message =>
            {
                if (runnerCheck == cancel && !cancel.IsCancellationRequested && !closed) RunnerStatus(message);
            });
            bool installing = false;
            string result = "Update deferred. Check again when the launcher is idle.";
            try
            {
                using var feed = new ReleaseFeed(handler);
                using var update = await Task.Run(() => RunnerUpdate.PrepareAsync(store, feed, cancel.Token, progress, versionReader));
                if (closed || closing || cancel.IsCancellationRequested || Files != store || Busy || Running ||
                    answer != null || (startup && !AutomaticUpdates)) return;
                if (update == null)
                {
                    result = "VINT " + store.PackageVersion + " is up to date.";
                    return;
                }

                // Play and close remain available for all network I/O. Serialize
                // only the short, local file replacement against those actions.
                installing = true;
                SetBusy(true);
                RunnerStatus("Installing VINT " + update.Version + "…");
                await StopCheck();
                await Task.Run(update.Install);
                RendererPresent = FullRenderer.Enabled(store);
                ClearFullState();
                BeginCheck(recall: true);
                updatedLauncher = update.LauncherDigest;
                if (checkButton != null) checkButton.Content = "Restart launcher";
                result = "Updated VINT to " + update.Version + ". Reopen the launcher to use the new version.";
                if (Notice.Visibility != Visibility.Visible) Notify(result);
            }
            catch (InvalidDataException e) { result = e.Message; }
            catch (InvalidOperationException) when (installing) { result = "Finish the game or preparation before updating."; }
            catch (Exception) when (cancel.IsCancellationRequested) { result = "Update cancelled."; }
            catch (Exception e) when (e is HttpRequestException || e is OperationCanceledException)
            {
                result = "Couldn’t reach the latest release. You can still play offline.";
            }
            catch (UnauthorizedAccessException) { result = "Windows denied write access to the VINT folder."; }
            catch (Exception) { result = "Couldn’t verify or install the update. Check again later."; }
            finally
            {
                runnerCheck = null;
                if (installing)
                {
                    try { store.RefreshVersion(); ShowVersion(); }
                    catch (Exception e) when (e is IOException || e is UnauthorizedAccessException)
                    { result = "Couldn’t read the package version. Reopen the launcher."; }
                    finally { SetBusy(false); }
                }
                if (!closed && Files == store)
                    RunnerStatus(cancel.IsCancellationRequested ? "Update cancelled." : result);
            }
        }
    }
}
