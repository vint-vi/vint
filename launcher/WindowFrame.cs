using System;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        [StructLayout(LayoutKind.Sequential)]
        struct ScreenRect { public int Left, Top, Right, Bottom; }

        [StructLayout(LayoutKind.Sequential)]
        struct MonitorInfo
        {
            public int Size;
            public ScreenRect Screen, Work;
            public uint Flags;
        }

        [DllImport("user32.dll")]
        static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern bool GetMonitorInfo(IntPtr monitor, ref MonitorInfo info);
        [DllImport("user32.dll")]
        static extern bool GetWindowRect(IntPtr window, out ScreenRect bounds);

        [DllImport("dwmapi.dll")]
        static extern int DwmSetWindowAttribute(IntPtr window, int attribute, ref int value, int size);

        internal int CornerResult = -1;

        // Windows 11 rounds framed windows unless asked not to. Windows 10
        // refuses the attribute and is square already.
        protected override void OnSourceInitialized(EventArgs e)
        {
            base.OnSourceInitialized(e);
            const int cornerPreference = 33;
            int square = 1; // DWMWCP_DONOTROUND
            CornerResult = DwmSetWindowAttribute(new WindowInteropHelper(this).Handle, cornerPreference, ref square, sizeof(int));
        }

        // A maximised HWND extends past the work area by the resize border.
        // Inset only the content. Windows keeps its own frame and snap bounds.
        void FitNativeFrame()
        {
            var inset = new Thickness();
            if (WindowState == WindowState.Maximized)
            {
                var window = new WindowInteropHelper(this).Handle;
                var info = new MonitorInfo { Size = Marshal.SizeOf<MonitorInfo>() };
                if (window == IntPtr.Zero || !GetWindowRect(window, out var rect)
                    || !GetMonitorInfo(MonitorFromWindow(window, 2), ref info)) return;
                var dpi = VisualTreeHelper.GetDpi(this);
                inset = new Thickness(
                    Math.Max(0, info.Work.Left - rect.Left) / dpi.DpiScaleX,
                    Math.Max(0, info.Work.Top - rect.Top) / dpi.DpiScaleY,
                    Math.Max(0, rect.Right - info.Work.Right) / dpi.DpiScaleX,
                    Math.Max(0, rect.Bottom - info.Work.Bottom) / dpi.DpiScaleY);
            }
            if (Root.Margin != inset) Root.Margin = inset;
        }
    }
}
