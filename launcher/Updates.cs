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
        string runnerStatus;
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
            Heading("Runner updates");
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
            Row("Update on startup", "Get the standard runner from GitHub. Update the launcher and full renderer manually from matching ZIPs.", toggle);
            checkButton = ButtonFor("Check and update", () => _ = CheckRunnerAsync(false));
            AutomationProperties.SetAutomationId(checkButton, "CheckRunner");
            checkButton.IsEnabled = !Running && runnerCheck == null && EnginePresent;
            runnerNote = Row("Windows x64", runnerStatus ?? (Running ? "Finish the session before updating."
                : !EnginePresent ? @"Missing bin\vint.exe." : string.IsNullOrEmpty(Files.Version) ?
                "Local build" : "Standard runner " + Files.Version), checkButton);
        }

        void RunnerStatus(string message)
        {
            runnerStatus = message;
            if (Current != Section.Tools) return;
            // Preserve focus, selection and unsaved edits in the Advanced field.
            if (runnerNote != null) runnerNote.Text = message;
            if (checkButton != null) checkButton.IsEnabled = !Running && runnerCheck == null && EnginePresent;
        }

        internal void CancelRunnerCheck() => runnerCheck?.Cancel();

        internal async Task CheckRunnerAsync(bool startup, HttpMessageHandler handler = null, Func<string,string> versionReader = null)
        {
            if (runnerCheck != null || closed || closing || Busy || Running || !EnginePresent || answer != null ||
                (startup && !AutomaticUpdates)) return;
            var store = Files;
            using var cancel = new CancellationTokenSource();
            runnerCheck = cancel;
            RunnerStatus("Checking for a newer runner…");
            var progress = new Progress<string>(message =>
            {
                if (runnerCheck == cancel && !cancel.IsCancellationRequested && !closed) RunnerStatus(message);
            });
            bool installing = false;
            string result = "Update deferred. Check again when the launcher is idle.";
            try
            {
                using var feed = new ReleaseFeed(handler);
                var update = await Task.Run(() => RunnerUpdate.PrepareAsync(store, feed, cancel.Token, progress, versionReader));
                if (closed || closing || cancel.IsCancellationRequested || Files != store || Busy || Running ||
                    answer != null || (startup && !AutomaticUpdates)) return;
                if (update == null)
                {
                    result = "Standard runner " + store.Version + " is up to date.";
                    return;
                }

                // Play and close remain available for all network I/O. Serialize
                // only the short, local file replacement against those actions.
                installing = true;
                SetBusy(true);
                RunnerStatus("Installing VINT " + update.Version + "…");
                await Task.Run(update.Install);
                result = "Updated the runner to VINT " + update.Version + ".";
                if (Notice.Visibility != Visibility.Visible) Notify(result);
            }
            catch (InvalidDataException e) { result = e.Message; }
            catch (InvalidOperationException) when (installing) { result = "Finish the game or compilation before updating."; }
            catch (Exception) when (cancel.IsCancellationRequested) { result = "Update cancelled."; }
            catch (Exception e) when (e is HttpRequestException || e is OperationCanceledException)
            {
                result = "Couldn’t reach the latest release. You can still play offline.";
            }
            catch (UnauthorizedAccessException) { result = "Windows denied write access to the runner folder."; }
            catch (Exception) { result = "Couldn’t verify or install the update. Check again later."; }
            finally
            {
                runnerCheck = null;
                if (installing)
                {
                    store.RefreshVersion();
                    ShowVersion();
                    SetBusy(false);
                }
                if (!closed && Files == store)
                    RunnerStatus(cancel.IsCancellationRequested ? "Update cancelled." : result);
            }
        }
    }
}
