using System;
using System.Diagnostics;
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
                string path = FolderPicker.Choose(this, "Choose the folder containing MicrosoftGame.Config", Settings["GameDir"]);
                if (path == null) return;
                SetBusy(true);
                var title = await Task.Run(() => Launcher.Title.Read(path));
                Game = title; Settings["GameDir"] = title.Directory; gameError = null;
                HideNotice();
                Changed(); Draw(true);
                if (await Flush()) Notify("Game folder updated.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); }
        }

        void PickCache()
        {
            if (Running) { Notify("Finish the current session before changing the cache.", true); return; }
            try
            {
                var path = FolderPicker.Choose(this, "Choose the cache folder", Settings["CacheDir"]);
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
            if (Game == null) PickGame();
            else Run(ActionKind.Play);
        }

        async void Run(ActionKind kind)
        {
            if (Busy || Running) { Notify("Wait for the current session to finish."); return; }
            if (kind != ActionKind.Classic && Game == null) { Notify("Choose the game folder first.", true); return; }
            if (kind == ActionKind.Benchmark && !await Ask("Run an isolated benchmark?",
                @"Classic tools will run their benchmark route using a fresh copy of bench\save. They can prepare missing runtime files online. The normal save directory is excluded.", "Run benchmark")) return;
            if (kind == ActionKind.Classic && !await Ask("Open Classic tools?",
                "VINT will save these settings and close this window. Classic uses PowerShell and can download add-ons.", "Open Classic")) return;
            CancelRunnerCheck();
            SetBusy(true);
            Status.Text = "Preparing…";
            HideNotice();
            try
            {
                if (!await Flush()) return;
                if (kind != ActionKind.Classic)
                {
                    await Task.Run(() => { Runtime.CheckReady(Files); Files.RefreshVersion(); });
                    ShowVersion();
                }
                var snapshot = new Values(Settings);
                Runtime runtime = null;
                if (kind == ActionKind.Play || kind == ActionKind.Precompile)
                {
                    var edited = EditedKeys();
                    var prepared = await Task.Run(() =>
                    {
                        Machine.ReadDisplay();
                        var setup = new Runtime(Files, snapshot, Machine, kind == ActionKind.Play, edited);
                        return (setup, reason: kind == ActionKind.Play ? setup.NeedsClassic() : null);
                    });
                    runtime = prepared.setup;
                    if (prepared.reason != null)
                    {
                        if (!await Ask("Use Classic for this launch?", prepared.reason +
                            " Classic can download missing files and update add-ons. Cancel to change the settings instead.", "Use Classic")) return;
                        kind = ActionKind.ManagedPlay;
                    }
                }
                await Task.Run(() => Files.Save(snapshot));
                Settings = snapshot;
                if (kind == ActionKind.Classic || kind == ActionKind.ManagedPlay || kind == ActionKind.Benchmark)
                {
                    var info = await Task.Run(() => Runtime.ClassicInfo(Files, kind));
                    using var child = Process.Start(info);
                    if (child == null) throw new InvalidOperationException("Windows could not open Classic tools.");
                    // Classic owns settings, foreground windows and its watcher from here.
                    closeWhenClean = true;
                    Close();
                    return;
                }
                bool compile = kind == ActionKind.Precompile;
                var completion = await Task.Factory.StartNew(() => runtime.Begin(compile),
                    CancellationToken.None, TaskCreationOptions.DenyChildAttach, TaskScheduler.Default);
                if (!compile) lastSync = new Values(Settings);
                Running = true;
                SetBusy(false);
                Draw(true);
                Status.Text = compile ? "Compiling shaders…" : "Game running";
                if (compile) Notify("Compiling shaders. You can continue using the launcher.");
                var previousState = WindowState;
                if (!compile) WindowState = WindowState.Minimized;
                int exit = await completion;
                Running = false;
                if (!compile && WindowState == WindowState.Minimized) WindowState = previousState;
                Draw(true);
                if (exit == 0)
                {
                    Notify(compile ? "Shader compilation complete." : "Game closed.");
                    if (!compile) RefreshGame();
                }
                else Notify("VINT exited with code " + exit + ". Open Logs in Tools for details.", true);
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally
            {
                Running = false;
                SetBusy(false);
                if (revision == persisted) Status.Text = "Settings loaded";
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
