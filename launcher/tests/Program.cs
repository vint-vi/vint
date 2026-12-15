using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static string output, scratch;
        static int checks;
        static readonly Stopwatch Elapsed = Stopwatch.StartNew();

        static void Assert(bool condition, string message)
        {
            if (!condition) throw new InvalidOperationException(message);
            checks++;
        }

        [STAThread]
        public static int Main(string[] args)
        {
            if (args.Length == 1 && args[0] == "--probe")
            {
                Console.WriteLine(Environment.GetEnvironmentVariable("VINT_UPSCALER"));
                Console.Error.WriteLine(Environment.GetEnvironmentVariable("VINT_RAY_SCOPE"));
                return 7;
            }
            if (args.Length == 0) throw new ArgumentException("Supply a test output directory outside all source checkouts.");
            output = Path.GetFullPath(args[0]);
            Paths.CheckOutput(output);
            scratch = Path.Combine(output, "fixture-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(scratch);
            var app = new App { ShutdownMode = ShutdownMode.OnExplicitShutdown };
            SynchronizationContext.SetSynchronizationContext(new DispatcherSynchronizationContext());
            int status = 1;
            var dispatcher = Dispatcher.CurrentDispatcher;
            _ = dispatcher.BeginInvoke(new Action(async () =>
            {
                try
                {
                    await VerifyUi();
                    await VerifyCore();
                    await VerifyUpdater();
                    Console.WriteLine("Plans: " + Path.Combine(scratch, "plans.json"));
                    status = 0;
                    Console.WriteLine("PASS, " + checks + " checks. " + Elapsed.ElapsedMilliseconds + " ms");
                }
                catch (Exception e) { Console.Error.WriteLine(e); }
                finally { app.Shutdown(); }
            }));
            app.Run();
            return status;
        }

        static Hardware Radeon() => new Hardware
        {
            Gpu = "AMD Radeon RX 9070 XT", Cpu = "AMD Ryzen 9 9950X 16-Core Processor",
            Vram = 16, Ram = 32, Threads = 32, Width = 2560, Height = 1440
        };

        static async Task VerifyUi()
        {
            var shell = new Shell();
            var store = new Store(Path.Combine(scratch, "ui", "package"));
            Directory.CreateDirectory(store.Bin);
            File.WriteAllText(store.Engine, "Synthetic placeholder");
            Directory.CreateDirectory(Path.Combine(store.Bin, "fsr"));
            File.WriteAllText(Path.Combine(store.Bin, @"fsr\amd_fidelityfx_denoiser_dx12.dll"), "Synthetic placeholder");
            var s = store.Load();
            await shell.LoadState(store, s, Radeon());
            Console.WriteLine("WPF constructed and bound in " + Elapsed.ElapsedMilliseconds + " ms");
            await Shot(shell, "setup", 1110,768,1);
            shell.Game = new Title(@"D:\Games\Sample", @"D:\Games\Sample\Sample.exe", "012345AB", "Coastal Drive");
            shell.Settings["Resolution"] = "1440p";
            shell.Settings["Upscaler"] = "FSR";
            shell.Settings["UpscaleQuality"] = "Native";
            shell.Settings["FrameRate"] = "60";
            shell.Navigate(Section.Overview);
            await Shot(shell, "overview", 1110,768,1);
            await VerifyQuickSettings(shell, store);
            Assert(!Tree(shell.ContentStack).OfType<Image>().Any(), "Overview has no backdrop artwork.");
            Assert(shell.Wordmark.Foreground is LinearGradientBrush mark && mark.GradientStops.Count >= 4,
                "VINT wordmark uses the four letter colours.");
            shell.Navigate(Section.Picture);
            await Shot(shell, "picture",1110,768,1);
            var rr = Find<ToggleButton>(shell, "RayRegeneration");
            Assert(rr.IsChecked == false, "Ray Regeneration starts off.");
            rr.IsChecked = true;
            rr.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            var scope = Find<ComboBox>(shell, "RayScope");
            scope.SelectedIndex = 2;
            Assert(s["RayRegeneration"] == "On" && s["RayScope"] == "Opaque", "Ray Regeneration controls update the model.");
            Assert(await shell.Flush(), "UI auto-save succeeds.");
            Assert(store.Load()["RayScope"] == "Opaque", "Persisted setting can be reopened.");
            await Shot(shell, "picture-on",1110,768,1);
            Assert(shell.Scroll.ScrollableHeight == 0, "Picture controls fit at normal desktop size.");
            shell.Navigate(Section.Display);
            await Shot(shell, "display",1110,768,1);
            shell.Navigate(Section.Overview);
            await Shot(shell, "compact",810,650,1.25);
            await Shot(shell, "small",700,520,1.5);
            shell.Navigate(Section.System);
            await Shot(shell, "system-small",700,520,1.5);
            shell.Navigate(Section.Profiles);
            await Shot(shell, "profiles",1110,768,1);
            shell.Navigate(Section.Tools);
            await Shot(shell, "tools",1110,768,1);
            var updateSwitch = Find<ToggleButton>(shell, "AutoUpdate");
            Assert(updateSwitch.IsChecked == true && Find<Button>(shell, "CheckRunner").IsEnabled, "Default automatic and manual runner controls.");
            updateSwitch.IsChecked = false;
            updateSwitch.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            Assert(!shell.AutomaticUpdates && await shell.Flush() && store.Load()["AutoUpdate"] == "Off", "Opt out across launcher restarts.");
            Assert(!Preferences.Export(s).ContainsKey("AutoUpdate") && !Preferences.Import("AutoUpdate=On").ContainsKey("AutoUpdate")
                && !Slot.From(s, true).Settings.ContainsKey("AutoUpdate"), "Profiles cannot override local update preferences.");
            shell.Scroll.ScrollToBottom();
            await Shot(shell, "tools-end",1110,768,1);
            Assert(shell.Scroll.VerticalOffset > 0, "Tools content can scroll.");
            shell.Search.Text = "FSR RR";
            await Task.Delay(160);
            await Shot(shell, "search",1110,768,1);
            Assert(shell.Current == Section.Search && Find<ComboBox>(shell,"RayScope") != null, "Search supports RR.");
            shell.Navigate(Section.Overview);
            await Shot(shell, "wide",1440,920,1);
            shell.Navigate(Section.Picture);
            await Shot(shell, "picture-hidpi",980,720,2);
            var sharp = Find<Slider>(shell, "D_upscaler_sharpening");
            sharp.Value = 5;
            Assert(shell.Settings["D_upscaler_sharpening"] == "0.4", "Sharpening slider step.");
            shell.Navigate(Section.Controls);
            await Shot(shell, "controls",1110,768,1);
            foreach (var weight in new[] { FontWeights.Normal, FontWeights.Medium, FontWeights.SemiBold, FontWeights.Bold })
            {
                var face = new Typeface(shell.FontFamily, FontStyles.Normal, weight, FontStretches.Normal);
                Assert(face.TryGetGlyphTypeface(out var glyph), "Missing embedded Kumbh Sans typeface " + weight);
                Console.WriteLine(weight + " -> " + glyph.FontUri + " (" + glyph.Weight + ")");
                Assert(glyph.FontUri.ToString().IndexOf("kumbhsans",StringComparison.OrdinalIgnoreCase) >= 0,
                    "Embedded Kumbh Sans must resolve to a bundled resource.");
                Assert(glyph.Weight == weight, "No synthetic weight or substitute font.");
            }
            var times = new List<double>();
            foreach (var page in Option.All.Select(x => x.Page).Distinct())
            {
                var sample = Stopwatch.StartNew();
                shell.Navigate(page);
                shell.Root.Measure(new Size(1110,768));
                shell.Root.Arrange(new Rect(0,0,1110,768));
                shell.Root.UpdateLayout();
                sample.Stop();
                times.Add(sample.Elapsed.TotalMilliseconds);
                var keys = Tree(shell.ContentStack).OfType<FrameworkElement>().Select(AutomationProperties.GetAutomationId).ToList();
                foreach (var option in Option.All.Where(o => o.Page == page))
                    Assert(keys.Count(id => id == option.Key) == 1, "Accessible control for " + option.Key);
            }
            Console.WriteLine("Settings page creation and layout " + times.Min().ToString("F1") + "–" + times.Max().ToString("F1") + " ms");
            times.Clear();
            for (int round = 0; round < 3; round++)
                foreach (var page in Option.All.Select(x => x.Page).Distinct())
                {
                    var sample = Stopwatch.StartNew();
                    shell.Navigate(page);
                    double navTime = sample.Elapsed.TotalMilliseconds;
                    shell.Root.Measure(new Size(1110,768));
                    double measureTime = sample.Elapsed.TotalMilliseconds - navTime;
                    shell.Root.Arrange(new Rect(0,0,1110,768));
                    double arrangeTime = sample.Elapsed.TotalMilliseconds - navTime - measureTime;
                    shell.Root.UpdateLayout();
                    times.Add(sample.Elapsed.TotalMilliseconds);
                    if (round == 2) Console.WriteLine($"{page} nav {navTime:F1} measure {measureTime:F1} arrange {arrangeTime:F1} update {times.Last()-navTime-measureTime-arrangeTime:F1}");
                }
            var sorted = times.OrderBy(t => t).ToList();
            Console.WriteLine("Warm page navigation median " + sorted[sorted.Count / 2].ToString("F1") +
                " ms, worst " + sorted.Last().ToString("F1") + " ms.");
            shell.Navigate(Section.Picture);
            var cached = shell.ContentStack;
            shell.Navigate(Section.Display);
            shell.Navigate(Section.Picture);
            Assert(cached == shell.ContentStack, "Reuse untouched controls.");
            shell.Settings["RayScope"] = "Glass";
            shell.Navigate(Section.Display);
            shell.Navigate(Section.Picture);
            Assert(cached != shell.ContentStack && Find<ComboBox>(shell, "RayScope").SelectedIndex == 4, "Invalidate stale controls after external changes.");
            Assert(await shell.Flush(), "Save pending control changes.");
            // Create the window handle without showing or activating a window.
            Assert(new WindowInteropHelper(shell).EnsureHandle() != IntPtr.Zero, "Native window handle created.");
            var chrome = System.Windows.Shell.WindowChrome.GetWindowChrome(shell);
            Assert(shell.WindowStyle == WindowStyle.SingleBorderWindow && shell.ResizeMode == ResizeMode.CanResize
                && !shell.AllowsTransparency && chrome != null && !chrome.UseAeroCaptionButtons
                && chrome.GlassFrameThickness.Top > 0 && chrome.NonClientFrameEdges ==
                    (System.Windows.Shell.NonClientFrameEdges.Left | System.Windows.Shell.NonClientFrameEdges.Right
                    | System.Windows.Shell.NonClientFrameEdges.Bottom), "Keep a composed, resizable native frame.");
            Assert(chrome.CaptionHeight + chrome.ResizeBorderThickness.Top <= shell.Head.TranslatePoint(new Point(), shell.Root).Y,
                "Title dragging ends above the search field.");
            foreach (var button in new[] { shell.Minimise, shell.Maximise, shell.CloseWindow })
                Assert(System.Windows.Shell.WindowChrome.GetIsHitTestVisibleInChrome(button)
                    && button.ActualWidth == 46 && button.ActualHeight == 32 && button.IsEnabled
                    && !string.IsNullOrEmpty(AutomationProperties.GetName(button)), "Custom caption target.");
            shell.WindowState = WindowState.Maximized;
            shell.UpdateCaption();
            Assert(AutomationProperties.GetName(shell.Maximise) == "Restore", "Restore caption while maximised.");
            shell.WindowState = WindowState.Normal;
            shell.UpdateCaption();
            Assert(AutomationProperties.GetName(shell.Maximise) == "Maximise", "Maximise caption after restoring.");
            Assert(!shell.IsVisible && !shell.IsActive, "Test window stayed hidden.");
        }

        static async Task VerifyQuickSettings(Shell shell, Store store)
        {
            foreach (string key in new[] { "Resolution", "Upscaler", "UpscaleQuality", "FrameRate" })
            {
                var opt = Option.ByKey[key];
                string original = shell.Settings[key];
                shell.Navigate(opt.Page); // Warm the cache before editing the shortcut.
                var full = Find<ComboBox>(shell, key);
                var labels = full.Items.Cast<string>().ToArray();
                shell.Navigate(Section.Overview);
                var quick = Find<ComboBox>(shell, key);
                Assert(quick.Items.Cast<string>().SequenceEqual(labels) && quick.SelectedIndex == full.SelectedIndex,
                    key + " shows identical labels, auto choice and selection.");
                quick.SelectedIndex = Array.IndexOf(opt.Values, "Profile");
                shell.Navigate(opt.Page);
                full = Find<ComboBox>(shell, key);
                Assert(full.SelectedItem.Equals(opt.Caption("Profile")) && shell.Settings[key] == "Profile",
                    key + " auto choice synchronises from Overview.");
                full.SelectedIndex = opt.Values.Length - 1;
                shell.Navigate(Section.Overview);
                quick = Find<ComboBox>(shell, key);
                Assert(quick.SelectedItem.Equals(full.SelectedItem) && quick.SelectedIndex == full.SelectedIndex,
                    key + " synchronises from its full page.");
                Assert(labels.Distinct().Count() == opt.Values.Length, key + " has no duplicate labels.");
                for (int i = 0; i < opt.Values.Length; i++)
                {
                    quick.SelectedIndex = i;
                    shell.Navigate(opt.Page);
                    full = Find<ComboBox>(shell, key);
                    Assert(full.SelectedIndex == i && shell.Settings[key] == opt.Values[i],
                        key + " shares " + labels[i] + " with Display.");
                    full.SelectedIndex = (i + 1) % opt.Values.Length;
                    shell.Navigate(Section.Overview);
                    quick = Find<ComboBox>(shell, key);
                    Assert(quick.SelectedItem.Equals(full.SelectedItem), key + " reflects Display after " + labels[i] + ".");
                }
                shell.Search.Text = opt.Label;
                shell.Navigate(Section.Search);
                var search = Find<ComboBox>(shell, key);
                Assert(search.SelectedItem.Equals(quick.SelectedItem), key + " matches search.");
                search.SelectedIndex = 1;
                shell.Navigate(Section.Overview);
                quick = Find<ComboBox>(shell, key);
                Assert(quick.SelectedIndex == 1 && shell.Settings[key] == opt.Values[1], key + " reflects search edits.");
                quick.SelectedIndex = Array.IndexOf(opt.Values, original);
                Assert(await shell.Flush() && store.Load()[key] == original, key + " persists the shared choice.");
            }
            shell.Settings["FrameGen"] = "FSR 2x";
            var upscaler = Find<ComboBox>(shell, "Upscaler");
            upscaler.SelectedIndex = Array.IndexOf(Option.ByKey["Upscaler"].Values, "Off");
            Assert(upscaler.SelectedItem.Equals("Off") &&
                Find<TextBlock>(shell, "LaunchSummary").Text.Contains("required by frame generation"),
                "Explain the launch override without changing the requested upscaler.");
            shell.Settings["FrameGen"] = "Off";
            upscaler.SelectedIndex = Array.IndexOf(Option.ByKey["Upscaler"].Values, "FSR");
            Assert(await shell.Flush(), "Restore the test preset.");
        }

        static IEnumerable<DependencyObject> Tree(DependencyObject root)
        {
            yield return root;
            for (int i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
                foreach (var item in Tree(VisualTreeHelper.GetChild(root, i))) yield return item;
        }

        static T Find<T>(Shell shell, string id) where T : FrameworkElement =>
            Tree(shell.ContentStack).OfType<T>().Single(x => AutomationProperties.GetAutomationId(x) == id);

        static async Task Shot(Shell shell, string name, int width, int height, double scale)
        {
            var root = shell.Root;
            var size = new Size(width,height);
            VisualTreeHelper.SetRootDpi(root, new DpiScale(scale, scale));
            shell.Resize(width,height);
            root.Measure(size);
            root.Arrange(new Rect(size));
            root.UpdateLayout();
            await Dispatcher.Yield(DispatcherPriority.ContextIdle);
            root.Measure(size);
            root.Arrange(new Rect(size));
            root.UpdateLayout();
            var bitmap = new RenderTargetBitmap((int)Math.Ceiling(width * scale), (int)Math.Ceiling(height * scale),
                96 * scale, 96 * scale, PixelFormats.Pbgra32);
            bitmap.Render(root);
            var encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(bitmap));
            using var stream = File.Create(Path.Combine(output,name + ".png"));
            encoder.Save(stream);
            Assert(shell.ContentStack.ActualWidth > 420, "Body too narrow in " + name);
            Assert(shell.Scroll.ScrollableWidth < 1, "Horizontal clipping in " + name);
        }
    }
}
