using System;
using System.IO;
using System.Runtime.InteropServices;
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
                Draw(true); BeginCheck(recall: true); Notify("Hardware details updated.");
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
                BeginCheck(recall: true);
                if (await Flush()) Notify("Game folder updated.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); }
        }

        void Play()
        {
            if (Preparing) { StopFullRenderer(); return; }
            if (Busy || Running || Settings == null || answer != null) return;
            commitRate?.Invoke();
            if (RestartForUpdate()) return;
            if (Game == null) PickGame();
            else if (!RendererPresent) DownloadRenderer();
            else if (CheckingFirst) pendingPlay = true;
            else if (MayPrepare) StartFull(FullAction.Prepare);
            else if (!FullReady) OpenFullRenderer();
            else StartFull(FullAction.Play);
        }

        internal async Task<bool> ConfirmPlay()
        {
            if (answer != null) return false;
            if (Settings["MenuGuide"] == "Off") return true;
            HideGuide.IsChecked = false;
            string key = DisplaySettings["frame_log_key"];
            FrameLogShortcut.Text = key == "off" ? "Frame logging is off. Choose a key in Controls."
                : (key.Length == 0 ? "F6" : key.ToUpperInvariant()) + "   Start or stop the frame log";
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
