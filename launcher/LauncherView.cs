using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Web.Script.Serialization;
using System.Windows;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        sealed class ViewState
        {
            public int Format { get; set; }
            public string Page { get; set; }
            public int Slot { get; set; }
            public string[] More { get; set; }
            public Dictionary<string, double> Offsets { get; set; }
            public double X { get; set; }
            public double Y { get; set; }
            public double Width { get; set; }
            public double Height { get; set; }
            public bool Maximized { get; set; }
        }

        int selectedSetup;
        static string ViewFile(Store store) => Path.Combine(store.Data, "launcher-view.json");

        static ViewState ReadView(Store store)
        {
            try
            {
                var path = ViewFile(store);
                FullRenderer.Plain(path);
                if (!File.Exists(path) || new FileInfo(path).Length > 65536) return null;
                var view = new JavaScriptSerializer { MaxJsonLength = 65536, RecursionLimit = 5 }
                    .Deserialize<ViewState>(File.ReadAllText(path));
                return view?.Format == 1 ? view : null;
            }
            catch (Exception) { return null; } // Optional state cannot prevent startup.
        }

        void RestoreView(ViewState view)
        {
            if (view == null) { Navigate(Section.Overview); return; }
            if (view.More != null)
                foreach (string id in view.More.Where(id => !string.IsNullOrWhiteSpace(id))) expanded.Add(id);
            selectedSetup = view.Slot >= 1 && view.Slot <= 5 ? view.Slot : 0;
            if (view.Width >= MinWidth && view.Height >= MinHeight &&
                view.Width <= SystemParameters.VirtualScreenWidth && view.Height <= SystemParameters.VirtualScreenHeight &&
                view.X >= SystemParameters.VirtualScreenLeft && view.Y >= SystemParameters.VirtualScreenTop &&
                view.X + view.Width <= SystemParameters.VirtualScreenLeft + SystemParameters.VirtualScreenWidth &&
                view.Y + view.Height <= SystemParameters.VirtualScreenTop + SystemParameters.VirtualScreenHeight)
            {
                var rect = new Rect(view.X, view.Y, view.Width, view.Height);
                if (ScreenAt(rect))
                {
                    WindowStartupLocation = WindowStartupLocation.Manual;
                    Left = rect.Left; Top = rect.Top; Width = rect.Width; Height = rect.Height;
                    if (view.Maximized) WindowState = WindowState.Maximized;
                }
            }
            Navigate(SettingLayout.Restore(view.Page));
            if (view.Offsets == null) return;
            foreach (var pair in view.Offsets)
            {
                Section page = SettingLayout.Restore(pair.Key);
                if (pair.Value >= 0 && pair.Value < 100000)
                    pageOffsets[(page, page == Section.System)] = pair.Value;
            }
            if (pageOffsets.TryGetValue((Current, FullPage), out var offset)) Scroll.ScrollToVerticalOffset(offset);
        }

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential)]
        struct MonitorPoint { public int X, Y; }

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        static extern IntPtr MonitorFromPoint(MonitorPoint point, uint flags);

        bool ScreenAt(Rect bounds)
        {
            var dpi = System.Windows.Media.VisualTreeHelper.GetDpi(this);
            var point = new MonitorPoint { X = (int)((bounds.X + bounds.Width / 2) * dpi.DpiScaleX),
                Y = (int)((bounds.Y + 20) * dpi.DpiScaleY) };
            return MonitorFromPoint(point, 0) != IntPtr.Zero;
        }

        void SaveView()
        {
            if (Files == null || firstLoad) return;
            try
            {
                var bounds = WindowState == WindowState.Normal ? new Rect(Left, Top, ActualWidth, ActualHeight) : RestoreBounds;
                if (Current != Section.Search) pageOffsets[(Current, FullPage)] = Scroll.VerticalOffset;
                var view = new ViewState {
                    Format = 1, Page = (Current == Section.Search ? previous : Current).ToString(),
                    Slot = selectedSetup, More = expanded.OrderBy(x => x).ToArray(),
                    Offsets = pageOffsets.ToDictionary(pair => pair.Key.Page.ToString(), pair => pair.Value),
                    X = bounds.X, Y = bounds.Y, Width = bounds.Width, Height = bounds.Height,
                    Maximized = WindowState == WindowState.Maximized
                };
                var path = ViewFile(Files);
                FullRenderer.Plain(path);
                Store.Write(path, new JavaScriptSerializer().Serialize(view), false);
            }
            catch (Exception) { } // Window placement is best effort on read-only drives.
        }
    }
}
