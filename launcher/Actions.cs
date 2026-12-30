using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Interop;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        async void Detect()
        {
            if (Busy) return;
            SetBusy(true);
            Status.Text = "Detecting hardware…";
            try
            {
                Machine = await Task.Run(Hardware.Detect);
                Draw(true); Notify("Hardware details updated.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); Status.Text = "Settings loaded"; }
        }

        async void PickGame()
        {
            if (Busy || Running) return;
            try
            {
                string path = await ChooseFolder("Choose the folder containing MicrosoftGame.Config", Settings["GameDir"]);
                if (path == null) return;
                SetBusy(true);
                var title = await Task.Run(() => Launcher.Title.Read(path));
                ClearFullState();
                Game = title; Settings["GameDir"] = title.Directory; gameError = null;
                HideNotice();
                Changed(); Draw(true);
                if (await Flush()) Notify("Game folder updated.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); }
        }

        async void PickCache()
        {
            if (Running) { Notify("Finish the current session before changing the cache.", true); return; }
            try
            {
                var path = await ChooseFolder("Choose the cache folder", Settings["CacheDir"]);
                if (path != null) SetCache(path);
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        async void SetCache(string path)
        {
            if (Busy || Running) return;
            SetBusy(true);
            try
            {
                if (path.Length > 0) await Task.Run(() => Paths.CheckOutput(path));
                Settings["CacheDir"] = path; Changed(); Draw(true);
                if (await Flush()) Notify("Cache location updated. Existing files stay in place.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); }
        }

        void Play()
        {
            if (Busy || Running || Settings == null || answer != null) return;
            commitRate?.Invoke();
            if (Game == null) PickGame();
            else Run(ActionKind.Play);
        }

        internal async Task<bool> ConfirmPlay()
        {
            if (answer != null) return false;
            if (Settings["MenuGuide"] == "Off") return true;
            HideGuide.IsChecked = false;
            var confirmation = Ask("In-game shortcuts",
                "Use the D-pad or left stick to move, A / Cross to select and B / Circle to go back.", "Play game", true);
            if (!await confirmation) return false;
            if (HideGuide.IsChecked == true)
            {
                Settings["MenuGuide"] = "Off";
                Changed();
                Draw(true);
            }
            return true;
        }

        // Play goes on, Compile prepares the shaders and then plays, null stops.
        internal async Task<ActionKind?> OfferCompile(CacheState state)
        {
            if (state == CacheState.Compiled) return ActionKind.Play;
            if (answer != null) return null;
            if (state == CacheState.Empty)
                return await Ask("First start",
                    "The shader cache is empty. VINT learns the game's shaders at this first start and prepares them as it loads. "
                    + "For the best experience, let the shader count finish before you load a save. "
                    + "Afterwards, use Warm up pipelines on Overview or under System → Shaders.", "Play game")
                    ? ActionKind.Play : (ActionKind?)null;
            var choice = Ask("Compile shaders first?",
                "The shader cache is clear. We recommend compiling everything before the game starts for the best experience. "
                + "Playing without it can cause long freezes. Compiling can take a while, and the game starts when it finishes.",
                "Compile and play", skip: "Play without compiling");
            if (!await choice) return null;
            return skipped ? ActionKind.Play : ActionKind.Precompile;
        }

        // Problems with the folder or settings are reported by the launch itself.
        async Task<CacheState> ReadCacheState()
        {
            var copy = new Values(Settings);
            try { return await Task.Run(() => new Runtime(Files, copy, Machine, false).CacheState); }
            catch (Exception) { return CacheState.Compiled; }
        }

        async void Run(ActionKind kind)
        {
            bool playAfter = false;
            if (answer != null || closing || closed) return;
            if (Busy || Running) { Notify("Wait for the current session to finish."); return; }
            if (RestartForUpdate()) return;
            if (Game == null) { Notify("Choose the game folder first.", true); return; }
            if (FullSelected)
            {
                if (kind == ActionKind.Play && !FullReady) OpenFullRenderer();
                else if (kind == ActionKind.Play) await RunFullRenderer(FullAction.Play);
                else if (kind == ActionKind.Precompile) await RunFullRenderer(FullAction.WarmPipelines);
                else Notify("The isolated benchmark uses the normal renderer. Turn off Full renderer first.", true);
                return;
            }
            bool benchmark = kind == ActionKind.Benchmark;
            if (benchmark && !await Ask("Run an isolated benchmark?",
                @"Run one 1440p lap at 60 FPS using a fresh copy of bench\save. The watcher closes the game after the lap or after 25 minutes. Your saves and settings stay separate.", "Run benchmark")) return;
            if (kind == ActionKind.Play)
            {
                SetBusy(true);
                CacheState state;
                try { state = await ReadCacheState(); }
                finally { SetBusy(false); }
                var next = await OfferCompile(state);
                if (next == null) return;
                kind = next.Value;
                playAfter = kind == ActionKind.Precompile;
            }
            if (kind != ActionKind.Precompile && !await ConfirmPlay()) return;
            CancelRunnerCheck();
            SetBusy(true);
            Status.Text = "Preparing…";
            Task<int> warmupChild = null;
            HideNotice();
            try
            {
                if (!await Flush()) return;
                await Task.Run(() => { Runtime.CheckReady(Files); Files.RefreshVersion(); });
                ShowVersion();
                var snapshot = new Values(Settings);
                var edited = EditedKeys();
                var runtime = await Task.Run(() =>
                {
                    Machine.ReadDisplay();
                    return benchmark ? Benchmark.Prepare(Files, snapshot, Machine)
                        : new Runtime(Files, snapshot, Machine, kind == ActionKind.Play, edited);
                });
                if (!benchmark && kind != ActionKind.Precompile)
                {
                    await Task.Run(() => Files.Save(snapshot));
                    Settings = snapshot;
                }
                bool compile = kind == ActionKind.Precompile;
                var completion = await Task.Factory.StartNew(() => runtime.Begin(compile),
                    CancellationToken.None, TaskCreationOptions.DenyChildAttach, TaskScheduler.Default);
                if (kind == ActionKind.Play) lastSync = new Values(Settings);
                if (compile)
                {
                    warmupChild = completion;
                    standardWarmup = new PipelineProgress();
                    playAfterWarmup = playAfter;
                }
                Running = true;
                SetBusy(false);
                Draw(true);
                Status.Text = compile ? "Warming up pipelines…" : "Game running";
                var previousState = WindowState;
                if (!compile) WindowState = WindowState.Minimized;
                int exit = compile ? await WatchStandardWarmup(completion, runtime.PrecompileLog) : await completion;
                string warmupResult = standardWarmup?.Result(exit);
                standardWarmup = null;
                Running = false;
                if (!compile && WindowState == WindowState.Minimized) WindowState = previousState;
                Draw(true);
                if (kind == ActionKind.Play && exit == Runtime.RestartExit)
                {
                    // The runner has closed all save files. Play imports F10 first.
                    _ = Dispatcher.BeginInvoke(new Action(Play));
                }
                else if (benchmark) Notify("Benchmark stopped. Check Logs for the result or any errors.");
                else if (compile && playAfter && exit == 0 && !closeAfterWarmup)
                    _ = Dispatcher.BeginInvoke(new Action(Play));
                else if (compile) Notify(warmupResult, exit != 0 && exit != 3);
                else if (exit == 0)
                {
                    Notify("Game closed.");
                    RefreshGame();
                }
                else Notify("VINT exited with code " + exit + ". Open Logs in Tools for details.", true);
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally
            {
                // A failed redraw or log read cannot release the interlock
                // while the runner still owns its cache and process handles.
                if (warmupChild != null && !warmupChild.IsCompleted)
                    await Task.WhenAny(warmupChild);
                Running = false;
                bool redraw = standardWarmup != null;
                standardWarmup = null;
                SetBusy(false);
                if (redraw) Draw(true);
                if (revision == persisted) Status.Text = "Settings loaded";
                if (closeAfterWarmup)
                {
                    closeAfterWarmup = false;
                    _ = Dispatcher.BeginInvoke(new Action(Close));
                }
            }
        }
    }

    // Vista-style native picker supports a path bar, selection and keyboard pasting.
    internal static class FolderPicker
    {
        [ComImport, Guid("D57C7288-D4AD-4768-BE02-9D969532D960"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        interface IFileOpenDialog
        {
            [PreserveSig] int Show(IntPtr owner);
            void SetFileTypes(); void SetFileTypeIndex(); void GetFileTypeIndex(); void Advise(); void Unadvise();
            void SetOptions(uint options);
            void GetOptions(out uint options);
            void SetDefaultFolder();
            void SetFolder(IShellItem item);
            void GetFolder(); void GetCurrentSelection(); void SetFileName(); void GetFileName();
            void SetTitle([MarshalAs(UnmanagedType.LPWStr)] string title);
            void SetOkButtonLabel(); void SetFileNameLabel();
            void GetResult(out IShellItem item);
        }

        [ComImport, Guid("43826D1E-E718-42EE-BC55-A1E261C37BFE"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        interface IShellItem
        {
            void BindToHandler(); void GetParent();
            void GetDisplayName(uint type, [MarshalAs(UnmanagedType.LPWStr)] out string path);
        }

        [DllImport("shell32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        static extern int SHCreateItemFromParsingName(string path, IntPtr context, ref Guid iid, out IShellItem item);

        internal static string Choose(Window owner, string title, string directory)
        {
            var type = Type.GetTypeFromCLSID(new Guid("DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7"), true);
            var picker = (IFileOpenDialog)Activator.CreateInstance(type);
            IShellItem start = null, result = null;
            try
            {
                picker.GetOptions(out var flags);
                picker.SetOptions(flags | 0x20 | 0x40 | 0x800); // folder, filesystem, existing path
                picker.SetTitle(title);
                var iid = typeof(IShellItem).GUID;
                if (!string.IsNullOrEmpty(directory) && Directory.Exists(directory)
                    && SHCreateItemFromParsingName(directory, IntPtr.Zero, ref iid, out start) == 0)
                    picker.SetFolder(start);
                int hr = picker.Show(new WindowInteropHelper(owner).Handle);
                if (hr == unchecked((int)0x800704C7)) return null;
                Marshal.ThrowExceptionForHR(hr);
                picker.GetResult(out result);
                result.GetDisplayName(0x80058000, out var path);
                return path;
            }
            finally
            {
                if (start != null) Marshal.ReleaseComObject(start);
                if (result != null) Marshal.ReleaseComObject(result);
                Marshal.ReleaseComObject(picker);
            }
        }
    }
}
