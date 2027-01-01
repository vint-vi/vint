using System;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Threading;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        CancellationTokenSource confirming;
        Task lastCheck = Task.CompletedTask;
        bool pendingPlay, resumeSetup, retrySetup;
        string checkingReason, lastEffects;

        string EffectSignature() => string.Join("|", nativeValues["effect_depth_of_field"], nativeValues["effect_vignette"],
            nativeValues["effect_dark_edges"], nativeValues["effect_heat_haze"]);

        void WatchEffects()
        {
            if (Game == null || !RendererPresent || Running || firstLoad || lastEffects == null) return;
            if (lastEffects != EffectSignature())
                BeginCheck(recall: true, reason: "Your screen effects changed. Checking.");
        }

        bool TakePlay(bool ready)
        {
            bool start = pendingPlay && ready && answer == null && !Busy && !Running && !closing && !closed;
            pendingPlay = false;
            return start;
        }
        readonly DispatcherTimer checkRetry = new DispatcherTimer { Interval = TimeSpan.FromSeconds(30) };

        void RetryCheck(object sender, EventArgs args)
        {
            checkRetry.Stop();
            if (!retrySetup || closed || closing) return;
            if (Busy || Running || answer != null) { checkRetry.Start(); return; }
            BeginCheck();
        }

        Task StopCheck()
        {
            pendingPlay = retrySetup = false;
            checkRetry.Stop();
            confirming?.Cancel();
            confirming = null;
            return lastCheck;
        }

        void BeginCheck(bool recall = false, bool forget = false, string reason = null)
        {
            Task prior = StopCheck();
            if (closed || closing || Files == null || Settings == null || Running) return;
            if (!forget && (Game == null || !RendererPresent)) return;
            lastEffects = EffectSignature();
            if (recall) ClearFullState();
            var next = confirming = new CancellationTokenSource();
            checkingReason = reason ?? "Checking your setup…";
            lastCheck = ConfirmSetup(prior, next, recall, forget);
            RefreshSetup();
        }

        void RefreshSetup()
        {
            if (closed || closing || Settings == null) return;
            if (FullPage) Draw(true);
            else
            {
                UpdatePlay();
                UpdateSetupHeader();
            }
        }

        async Task ConfirmSetup(Task prior, CancellationTokenSource next, bool recall, bool forget)
        {
            bool start = false;
            try
            {
                await Task.Yield();
                await prior;
                if (forget) await FullRenderer.ForgetAsync(Files);
                if (next != confirming || Game == null || !RendererPresent || closed) return;
                var copy = new Values(Settings);
                var renderer = new FullRenderer(Files, FullFolder);
                if (recall)
                {
                    var saved = await renderer.RecallAsync(copy, Machine);
                    if (next != confirming || closed) return;
                    FullState = saved.State;
                    resumeSetup = saved.Resume;
                    if (saved.Reason.Length > 0) checkingReason = saved.Reason;
                    RefreshSetup();
                }
                var result = await renderer.QuietStatusAsync(copy, Machine, next.Token);
                if (next != confirming || closed) return;
                if (result.State != null)
                {
                    await ReadFullSaves(renderer, copy, next);
                    if (next != confirming || closed) return;
                    FullState = result.State;
                    resumeSetup = result.Resume;
                    fullError = null;
                    fullStopped = false;
                    start = TakePlay(FullReady);
                }
                else if (!string.IsNullOrEmpty(result.Problem))
                {
                    fullError = result.Problem;
                    FullState = null;
                }
                else retrySetup = true;
            }
            catch (OperationCanceledException) { }
            catch (Exception) { if (next == confirming) retrySetup = true; }
            finally
            {
                if (next == confirming)
                {
                    confirming = null;
                    pendingPlay = false;
                    if (!closed && !closing)
                    {
                        if (retrySetup) checkRetry.Start();
                        RefreshSetup();
                    }
                }
                next.Dispose();
            }
            if (start) Play();
        }

        bool MayPrepare => FullState?.CanPrepare == true && fullError == null;
        bool CheckingFirst => confirming != null && !FullReady && !MayPrepare;
        bool ResumeSetup => MayPrepare && (resumeSetup || fullStopped);
        string SetupLine()
        {
            if (Game == null) return "Select the folder containing MicrosoftGame.Config.";
            if (!RendererPresent) return "Download the renderer once to finish this installation.";
            if (Preparing) return fullProgress == null ? fullTask ?? "Preparing your files…" : PrepStage.Text + "  ·  " + PrepStep.Text;
            if (fullError != null) return fullError;
            if (FullReady)
            {
                string fps = nativeValues["fps_cap"] switch {
                    "uncapped" => "Uncapped", "auto" => "Display refresh rate", "" => "60 FPS", var cap => cap + " FPS"
                };
                string resolution = nativeValues["wide_output"] is "" or "off" ? nativeValues["internal_resolution"] : nativeValues["wide_output"];
                string upscaler = nativeValues["upscaler"] switch { "fsr" => "FSR 4", "rockstar" => "Game", _ => "Native" };
                return Settings["ConversionMode"] + "  ·  " + resolution + "  ·  " + upscaler + "  ·  " + fps;
            }
            if (CheckingFirst) return checkingReason;
            if (FullState == null) return "Open setup to check your game files and cache.";
            if (!MayPrepare) return FullState.Message;
            if (ResumeSetup && FullState.UsedBytes == 0) return "Continue where you stopped.";
            if (ResumeSetup) return Space(FullState.UsedBytes) + " already prepared. Continue where you stopped.";
            if (FullState.UsedBytes > 0) return "The prepared files need updating. Prepare them again before playing.";
            return "Prepare once before playing. Allow " + Space(FullState.RemainingBytes) + " of free space.";
        }
    }
}
