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
            // Exercise the same timeout on build machines without the packaged DLL.
            // Only the test child stalls, and closing the parent's pipe releases it.
            if (args.Length == 1 && args[0] == "--launcher-pad-sdl" && Console.IsInputRedirected &&
                !File.Exists(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "bin", "SDL3.dll")))
            {
                // A UTF-8 console sends a byte order mark first. Only EOF means exit.
                using var input = Console.OpenStandardInput();
                while (input.ReadByte() >= 0) { }
                return 0;
            }
            if (args.Length >= 3 && args[2] == "--progress-json")
                return FullRendererChecks.StatusFixture(args);
            if (args.Length >= 2 && args[0] == "saves" && args[1] == "import")
                return FullRendererChecks.ImportFixture(args);
            if (PadReader.RunChild(args)) return 0;
            if (args.Length == 1 && args[0] == "--priority")
            {
                using var child = System.Diagnostics.Process.GetCurrentProcess();
                Console.WriteLine(child.PriorityClass);
                return 0;
            }
            if (args.Length == 2 && args[0] == "run" && args[1] == "--restart-probe")
            {
                Console.WriteLine(Environment.GetEnvironmentVariable("VINT_DESKTOP_RESTART"));
                return Runtime.RestartExit;
            }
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
            // Optional second argument: one part, so the parts can run side by side.
            string part = args.Length > 1 ? args[1] : null;
            if (part == "updater-files")
            {
                VerifyRunnerFiles().GetAwaiter().GetResult();
                Console.WriteLine("PASS, " + checks + " offline updater checks.");
                return 0;
            }
            bool Part(string name) => part == null || part == name;
            var app = new App { ShutdownMode = ShutdownMode.OnExplicitShutdown };
            SynchronizationContext.SetSynchronizationContext(new DispatcherSynchronizationContext());
            int status = 1;
            var dispatcher = Dispatcher.CurrentDispatcher;
            _ = dispatcher.BeginInvoke(new Action(async () =>
            {
                try
                {
                    if (Part("ui")) await VerifyUi();
                    if (Part("mods")) await VerifyMods();
                    if (Part("core"))
                    {
                        FullRendererChecks.Run(scratch);
                        await VerifyCore();
                    }
                    if (Part("updater")) await VerifyUpdater();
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
            FullRendererChecks.CheckDisplayAndMenus(Path.Combine(scratch, "ui"));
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
            await Shot(shell, "overview-pacing", 1110,1220,1);
            await Shot(shell, "overview", 1110,768,1);
            Assert(shell.RailWidth.ActualWidth == 426, "Full sidebar uses the doubled width.");
            var quickRows = new[] { "Console", "Resolution", "FrameGen", "Upscaler", "UpscaleQuality" }
                .Select(key => Find<ComboBox>(shell, key).TranslatePoint(new Point(), shell.PageHost).Y).ToArray();
            Assert(quickRows.Zip(quickRows.Skip(1), (a,b) => a < b).All(inOrder => inOrder), "Overview uses one column.");
            var rateY = Find<Slider>(shell, "FrameRate").TranslatePoint(new Point(), shell.PageHost).Y;
            var pacingY = Find<ComboBox>(shell, "FgScheduler").TranslatePoint(new Point(), shell.PageHost).Y;
            Assert(quickRows.Last() < rateY && rateY < pacingY, "Overview places frame pacing after the FPS cap.");
            Assert(Option.ByKey["FgScheduler"].Matches("Frame pacer"), "Frame pacer finds the existing pacing choice.");
            await VerifyMotion(shell);
            await VerifyPipelineWarmup(shell);
            using (var controller = new Controller())
            {
                using (var reader = new PadReader())
                {
                    bool packaged = File.Exists(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "bin", "SDL3.dll"));
                    var started = Stopwatch.StartNew();
                    for (int i = 0; i < 200 && !reader.Ready; ++i)
                    {
                        reader.Poll();
                        await Task.Delay(30);
                    }
                    Assert(reader.Ready, "Packaged controller reader or XInput fallback delivered a sample.");
                    Assert(packaged || (!reader.UsesSdl && started.ElapsedMilliseconds >= 2500),
                        "A stalled reader times out and switches to XInput without blocking the dispatcher. "
                        + "Took " + started.ElapsedMilliseconds + " ms, SDL " + reader.UsesSdl + ".");
                    Console.WriteLine(reader.UsesSdl ? "Packaged SDL3 initialized." : "XInput fallback initialized.");
                }
                Assert(!PadReader.Stalled(100, 0) && PadReader.Stalled(2500, 0)
                    && !PadReader.Stalled(int.MinValue, int.MaxValue), "Bounded input timeout survives tick wrap.");
                Assert(Controller.Buttons[0] == Pad.Select && Controller.Buttons[1] == Pad.Cancel &&
                    Controller.Buttons[6] == Pad.Start && Controller.Stick(-32000,0) == Pad.Left, "DualSense inputs");
                Assert(controller.Edge(Pad.Select, 0, true) == 0 && controller.Edge(0, 10, true) == 0
                    && controller.Edge(Pad.Select, 20, true) == Pad.Select && controller.Edge(Pad.Select,600,true) == 0,
                    "Held Cross cannot accept the next dialog.");
                Assert(controller.Edge(Pad.Down, 610, true) == Pad.Down &&
                    controller.Edge(Pad.Down, 979, true) == 0 && controller.Edge(Pad.Down, 980, true) == Pad.Down &&
                    controller.Edge(Pad.Down, 1074, true) == 0 && controller.Edge(Pad.Down, 1075, true) == Pad.Down,
                    "Directional repeat waits for the initial delay and then repeats.");
                Assert(controller.Edge(0, 1090, false) == 0 && controller.Edge(Pad.Start, 1100, true) == 0,
                    "Reconnect with Options held cannot start a game.");
            }
            var gate = shell.ConfirmPlay();
            Assert(!gate.IsCompleted && !shell.Main.IsEnabled && !await shell.ConfirmPlay(), "Block parallel Play.");
            await Shot(shell, "shortcuts", 1110,768,1);
            shell.HideGuide.IsChecked = true;
            shell.PadAction(Pad.Cancel);
            Assert(!await gate && s["MenuGuide"] == "On", "Cancel leaves guide on.");
            gate = shell.ConfirmPlay();
            shell.PadAction(Pad.Down);
            shell.PadAction(Pad.Select);
            Assert(shell.HideGuide.IsChecked == true && !gate.IsCompleted,"Cross on the checkbox does not start Play.");
            shell.PadAction(Pad.Up);
            shell.PadAction(Pad.Select);
            Assert(await gate && await shell.Flush() && store.Load()["MenuGuide"] == "Off" &&
                await shell.ConfirmPlay(), "Acknowledged skip persists.");
            Assert(await shell.OfferCompile(CacheState.Compiled) == ActionKind.Play, "A compiled cache plays without a question.");
            var offer = shell.OfferCompile(CacheState.Listed);
            Assert(!offer.IsCompleted && shell.Skip.Visibility == Visibility.Visible && await shell.OfferCompile(CacheState.Listed) == null,
                "A clear cache recommends compiling once.");
            await Shot(shell, "compile-first", 1110,768,1);
            shell.PadAction(Pad.Select);
            Assert(await offer == ActionKind.Precompile, "Compile is the default choice.");
            offer = shell.OfferCompile(CacheState.Listed);
            shell.PadAction(Pad.Left);
            shell.PadAction(Pad.Select);
            Assert(await offer == ActionKind.Play, "Compiling can be skipped.");
            offer = shell.OfferCompile(CacheState.Listed);
            shell.PadAction(Pad.Cancel);
            Assert(await offer == null, "Circle neither compiles nor plays.");
            offer = shell.OfferCompile(CacheState.Empty);
            Assert(shell.Skip.Visibility != Visibility.Visible, "The first start has nothing to compile yet.");
            await Shot(shell, "first-start", 1110,768,1);
            shell.PadAction(Pad.Right);
            shell.PadAction(Pad.Select);
            Assert(await offer == ActionKind.Play, "The first start can go on.");
            shell.PadAction(Pad.Next);
            Assert(shell.Current == Section.Profiles, "R1 advances pages.");
            shell.PadAction(Pad.Search);
            await VerifyEditorPrompts(shell);
            shell.PadAction(Pad.Select);
            shell.PadAction(Pad.Delete);
            shell.PadAction(Pad.Search);
            Assert(Tree(shell.PadContent).OfType<TextBlock>().Any(t => t.Text == " ▏"), "Space has a dedicated shortcut.");
            shell.PadAction(Pad.Delete);
            shell.PadAction(Pad.Prev);
            shell.PadAction(Pad.Select);
            shell.PadAction(Pad.Next);
            shell.PadAction(Pad.Select);
            Assert(Tree(shell.PadContent).OfType<TextBlock>().Any(t => t.Text == "Q-▏"), "Shift and symbols follow the selected QWERTY key.");
            shell.PadAction(Pad.Delete);
            shell.PadAction(Pad.Delete);
            shell.PadAction(Pad.Next);
            shell.PadAction(Pad.Prev);
            shell.PadAction(Pad.Down);
            shell.PadAction(Pad.Select);
            shell.PadAction(Pad.Start);
            await System.Windows.Threading.Dispatcher.Yield(System.Windows.Threading.DispatcherPriority.Background);
            Assert(shell.Current == Section.Search && shell.Search.Text == "a", "Triangle opens the keyboard and Options submits.");
            shell.PadAction(Pad.Cancel);
            Assert(shell.Current == Section.Profiles && shell.Search.Text == "", "Circle leaves search on the starting page.");
            shell.PadAction(Pad.Search);
            shell.PadAction(Pad.Select);
            shell.PadAction(Pad.Cancel);
            await System.Windows.Threading.Dispatcher.Yield(System.Windows.Threading.DispatcherPriority.Background);
            Assert(shell.Current == Section.Profiles && shell.Search.Text == "" && shell.Shade.Visibility != Visibility.Visible,
                "Cancel discards the keyboard draft and returns to the original page.");
            shell.Navigate(Section.Overview);
            await VerifyQuickSettings(shell, store);
            Assert(!Tree(shell.ContentStack).OfType<Image>().Any(), "Overview has no backdrop artwork.");
            Assert(shell.Rail.Background is SolidColorBrush rail && rail.Color == Color.FromRgb(0x26,0x26,0x3d)
                && rail.Opacity == 1, "Opaque navy sidebar.");
            Assert(shell.Wordmark.Data.Bounds.Size == new Size(148.5, 49),
                "VINT keeps its full width and 70 percent cap height.");
            Assert(shell.Wordmark.Fill == null && shell.Wordmark.StrokeThickness == 2
                && shell.Wordmark.Stroke is LinearGradientBrush stroke && stroke.GradientStops.Count == 3
                && stroke.StartPoint == new Point(0,0) && stroke.EndPoint == new Point(1,0)
                && stroke.GradientStops[0].Color == Color.FromRgb(0xfe,0xb5,0xed)
                && stroke.GradientStops[1].Offset == .5 && stroke.GradientStops[1].Color == Color.FromRgb(0x89,0xb4,0xfa)
                && stroke.GradientStops[2].Color == stroke.GradientStops[1].Color
                && AutomationProperties.GetName(shell.Wordmark) == "VINT", "Hollow VINT reaches blue at the midpoint.");
            Assert(shell.FindResource("FocusBand") is LinearGradientBrush band &&
                band.GradientStops.First().Color == Colors.White &&
                band.GradientStops.Last().Color == Color.FromRgb(0x42,0x42,0x42) &&
                shell.FindResource("FocusEdge") is SolidColorBrush edge && edge.Color == Color.FromRgb(0xe5,0xe5,0xe5),
                "Focus selections use white to dark grey with a light border.");
            shell.Navigate(Section.Picture);
            await Shot(shell, "picture",1110,768,1);
            var rr = Find<ToggleButton>(shell, "RayRegeneration");
            Assert(rr.IsChecked == false, "Ray Regeneration starts off.");
            rr.IsChecked = true;
            rr.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            var broad = Find<ToggleButton>(shell, "RayRough");
            Assert(broad.IsChecked == false && s["FsrMasks"] == "Off", "Temporal experiments start off.");
            broad.IsChecked = true;
            broad.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            var scope = Find<ComboBox>(shell, "RayScope");
            scope.SelectedIndex = 2;
            Assert(s["RayRegeneration"] == "On" && s["RayScope"] == "Opaque", "Ray Regeneration controls update the model.");
            Assert(await shell.Flush(), "UI auto-save succeeds.");
            Assert(store.Load()["RayRough"] == "On", "Temporal choices persist.");
            Assert(store.Load()["RayScope"] == "Opaque", "Persisted setting can be reopened.");
            await Shot(shell, "picture-on",1110,768,1);
            Assert(shell.Backdrop.Effect is System.Windows.Media.Effects.BlurEffect blur && blur.Radius >= 10,
                "Only the background image is blurred.");
            shell.Scroll.ScrollToVerticalOffset(220);
            shell.Root.UpdateLayout();
            double position = shell.Scroll.VerticalOffset;
            shell.Navigate(Section.Display);
            shell.Root.UpdateLayout();
            shell.Navigate(Section.Picture);
            shell.Root.UpdateLayout();
            Assert(position > 0 && Math.Abs(shell.Scroll.VerticalOffset - position) < 1, "Reopening a page restores its scroll position.");
            shell.Scroll.ScrollToTop();
            shell.Root.UpdateLayout();
            double pictureRow = RowHeight(shell, "D_motion_blur");
            Assert(RowHeight(shell, "RayRegeneration") >= pictureRow, "Ray Regeneration can wrap at larger type sizes.");
            shell.Navigate(Section.Display);
            Find<ComboBox>(shell, "FsrMasks").SelectedIndex = 3;
            Assert(await shell.Flush() && store.Load()["FsrMasks"] == "Both", "Temporal choices persist.");
            await Shot(shell, "display",1110,768,1);
            // Match single-line descriptions. Longer descriptions wrap on the wider sidebar.
            Assert(RowHeight(shell, "Resolution") == pictureRow, "Picture options get the same space as other pages.");
            Assert(RowHeight(shell, "FsrMasks") >= pictureRow, "Wrapped descriptions retain room for their text.");
            shell.Navigate(Section.World);
            await Shot(shell, "weather",1110,768,1);
            Assert(Find<ComboBox>(shell, "Weather").SelectedIndex == 0
                && Find<ToggleButton>(shell, "RainFix").IsChecked == false, "Weather starts seasonal with optional rain.");
            shell.Navigate(Section.Overview);
            await Shot(shell, "compact",810,650,1.25);
            await Shot(shell, "small",700,520,1.5);
            shell.Navigate(Section.System);
            await Shot(shell, "system-small",700,520,1.5);
            shell.Navigate(Section.FullRenderer);
            await VerifyFullRendererPage(shell, store);
            await Shot(shell, "experiments",1110,768,1);
            T ReachExperiment<T>(string key) where T : FrameworkElement
            {
                var toggle = Find<T>(shell, key);
                ((FrameworkElement)toggle.Parent).BringIntoView();
                shell.Root.UpdateLayout();
                var origin = toggle.TranslatePoint(new Point(), shell.Scroll);
                Assert(toggle.IsEnabled && toggle.ActualWidth > 0 && toggle.ActualHeight > 0
                    && origin.X >= 0 && origin.X + toggle.ActualWidth <= shell.Scroll.ActualWidth
                    && origin.Y >= 0 && origin.Y + toggle.ActualHeight <= shell.Scroll.ActualHeight,
                    $"{key} should be reachable at {origin} in {shell.Scroll.RenderSize}.");
                return toggle;
            }
            var runtimeKeys = Option.All.Where(o => o.Group == "Runtime").Select(o => o.Key).ToArray();
            var beforeRuntime = store.Load();
            Assert(ReachExperiment<Button>("RuntimeOff").IsEnabled && runtimeKeys.Length == 24, "Runtime is one section.");
            Assert(!Find<Button>(shell, "RuntimeRecommended").IsEnabled, "Recommended options are already applied.");
            ReachExperiment<Button>("RuntimeOff").RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            Assert(await shell.Flush() && runtimeKeys.All(k => store.Load()[k] == "Off")
                && !Find<Button>(shell, "RuntimeOff").IsEnabled, "Runtime can be turned off together.");
            ReachExperiment<Button>("RuntimeRecommended").RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            Assert(await shell.Flush() && Option.All.All(o => store.Load()[o.Key] == beforeRuntime[o.Key]),
                "Recommended options restore only the Runtime section.");
            var hustlerKeys = Option.All.Where(o => o.Group == "Hustler-AMD").Select(o => o.Key).ToArray();
            var beforeHustler = store.Load();
            foreach (var target in new[] { "On", "Off" })
            {
                var button = ReachExperiment<Button>("HustlerAll");
                Assert((string)button.Content == (target == "On" ? "Enable all" : "Disable all"), "Hustler group action");
                button.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "Hustler group saved.");
                var saved = store.Load();
                Assert(hustlerKeys.Length == 6 && hustlerKeys.All(key => saved[key] == target)
                    && Option.All.Where(o => o.Group != "Hustler-AMD").All(o => saved[o.Key] == beforeHustler[o.Key]),
                    "Only Hustler-AMD toggles change.");
            }
            Assert(!Option.All.Any(o => o.Key.StartsWith("Native") || o.Group == "Hybrid native renderer")
                && Option.ByKey["FullRenderer"].Page == Section.FullRenderer, "Full renderer has its own sidebar page.");
            var experiments = new[] { "V8Structures", "V3Compute", "RuntimeV1", "FgReserve", "TreeEdges", "TreeHold", "HustlerProfiles", "HustlerProbe", "HustlerConstants", "HustlerCounters", "HustlerGI", "HustlerReflections" };
            foreach (var key in experiments)
            {
                var toggle = ReachExperiment<ToggleButton>(key);
                Assert(toggle.IsChecked == false, key + " is opt-in.");
                toggle.IsChecked = true;
                toggle.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush() && store.Load()[key] == "On", key + " persists.");
            }
            foreach (var key in runtimeKeys.Where(k => k.StartsWith("Runtime") && k != "RuntimeRecording" && k != "RuntimeV1"))
                Assert(ReachExperiment<ToggleButton>(key).IsChecked == true, key + " is on by default.");
            Assert(ReachExperiment<ComboBox>("RuntimeRecording").SelectedIndex == 1, "Lightweight recordings by default.");
            await Shot(shell, "experiments-small",700,520,1.5);
            foreach (var key in experiments)
                Assert(ReachExperiment<ToggleButton>(key).IsChecked == true, key + " stays enabled in compact mode.");
            await Shot(shell, "experiments-small-end",700,520,1.5);
            var navScroll = (ScrollViewer)shell.Nav.Parent;
            Assert(navScroll.ScrollableHeight == 0, "Every tab fits on the compact rail.");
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
                var face = new Typeface((FontFamily)shell.FindResource("Kumbh"), FontStyles.Normal, weight, FontStretches.Normal);
                Assert(face.TryGetGlyphTypeface(out var glyph), "Missing embedded Kumbh Sans typeface " + weight);
                Console.WriteLine(weight + " -> " + glyph.FontUri + " (" + glyph.Weight + ")");
                Assert(glyph.FontUri.ToString().IndexOf("kumbhsans",StringComparison.OrdinalIgnoreCase) >= 0,
                    "Embedded Kumbh Sans must resolve to a bundled resource.");
                Assert(glyph.Weight == weight, "No synthetic weight or substitute font.");
            }
            // Exercise WPF text shaping, including mixed labels and values.
            var sampleText = new FormattedText("FPS 50977 / 93566", System.Globalization.CultureInfo.InvariantCulture,
                FlowDirection.LeftToRight, new Typeface(shell.FontFamily, FontStyles.Normal, FontWeights.Medium,
                FontStretches.Normal), 17, Brushes.White, 1.0);
            var drawing = new DrawingGroup();
            using (var context = drawing.Open()) context.DrawText(sampleText, new Point());
            IEnumerable<GlyphRun> GlyphRuns(Drawing node)
            {
                if (node is GlyphRunDrawing glyphs) yield return glyphs.GlyphRun;
                if (node is DrawingGroup group)
                    foreach (var child in group.Children)
                        foreach (var run in GlyphRuns(child)) yield return run;
            }
            var runs = GlyphRuns(drawing).ToList();
            Assert(runs.Any(r => r.GlyphTypeface.FontUri.ToString().ToLowerInvariant().Contains("kumbhsans")),
                "Body labels use Kumbh Sans.");
            Assert(runs.Where(r => r.GlyphTypeface.FontUri.ToString().ToLowerInvariant().Contains("vintfigures"))
                .Sum(r => r.GlyphIndices.Count) == 10, "All ten counter digits use VINT Figures.");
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
            // Windows 10 has no such attribute and answers E_INVALIDARG.
            Assert(shell.CornerResult == 0 || shell.CornerResult == unchecked((int)0x80070057), "Square window corners requested.");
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

        static double RowHeight(Shell shell, string key)
        {
            var control = Find<FrameworkElement>(shell, key);
            var row = Tree(shell.ContentStack).OfType<FrameworkElement>().First(x => Equals(x.Parent, shell.ContentStack)
                && Tree(x).Contains(control));
            return row.ActualHeight;
        }

        static async Task VerifyQuickSettings(Shell shell, Store store)
        {
            Assert(Find<ComboBox>(shell, "Console").SelectedItem.Equals("PS5 Pro"), "Overview starts on the PS5 Pro profile.");
            Find<ComboBox>(shell, "Console").SelectedIndex = 1;
            shell.Navigate(Section.World);
            Assert(Find<ComboBox>(shell, "Console").SelectedIndex == 1 && shell.Settings["Console"] == "Series X",
                "World detail follows the console profile from Overview.");
            Find<ComboBox>(shell, "Console").SelectedIndex = 0;
            shell.Navigate(Section.Overview);
            Assert(Find<ComboBox>(shell, "Console").SelectedIndex == 0 && await shell.Flush()
                && store.Load()["Console"] == "PS5 Pro", "Overview follows World detail.");
            foreach (string key in new[] { "Resolution", "Upscaler", "UpscaleQuality", "FgScheduler" })
            {
                var opt = Option.ByKey[key];
                string original = shell.Settings[key];
                shell.Navigate(opt.Page); // Warm the cache before editing the shortcut.
                var full = Find<ComboBox>(shell, key);
                var labels = full.Items.Cast<string>().ToArray();
                shell.Navigate(Section.Overview);
                var quick = Find<ComboBox>(shell, key);
                Assert(quick.Items.Cast<string>().SequenceEqual(labels) && quick.SelectedIndex == full.SelectedIndex,
                    key + " shows identical labels and selection.");
                int profile = Array.IndexOf(opt.Values, "Profile");
                if (profile >= 0) quick.SelectedIndex = profile;
                shell.Navigate(opt.Page);
                full = Find<ComboBox>(shell, key);
                if (profile >= 0)
                    Assert(full.SelectedItem.Equals(opt.Caption("Profile")) && shell.Settings[key] == "Profile",
                        key + " auto choice synchronises from Overview.");
                else
                    Assert(labels.SequenceEqual(new[] { "Immediate", "Smooth", "Smooth+", "EngineHook" }), "All frame pacing choices are available.");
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
            shell.Navigate(Section.Display);
            shell.Navigate(Section.Overview);
            var input = Find<TextBox>(shell, "FrameRateInput");
            var slider = Find<Slider>(shell, "FrameRate");
            input.Text = "1";
            input.Text = "11";
            Assert(shell.Settings["FrameRate"] == "60", "Partial typing stays out of autosave.");
            input.Text = "117";
            input.RaiseEvent(new RoutedEventArgs(UIElement.LostFocusEvent));
            Assert(slider.Value == 117 && shell.Settings["FrameRate"] == "117", "Custom FPS updates slider.");
            foreach (var bad in new[] { "", "1.5", "-1", "1001", "no" })
            {
                input.Text = bad;
                Assert(slider.Value == 117 && shell.Settings["FrameRate"] == "117", "Invalid FPS ignored.");
            }
            input.RaiseEvent(new RoutedEventArgs(UIElement.LostFocusEvent));
            Assert(input.Text == "117", "Invalid edit restores the last cap.");
            input.Text = "480";
            input.RaiseEvent(new RoutedEventArgs(UIElement.LostFocusEvent));
            Assert(slider.Value == 480 && await shell.Flush() && store.Load()["FrameRate"] == "480", "High FPS round trip.");
            shell.Navigate(Section.Display);
            slider = Find<Slider>(shell, "FrameRate");
            Assert(slider.Value == 480, "Display follows Overview.");
            slider.Value = 0;
            Assert(Find<TextBox>(shell, "FrameRateInput").Text == "Uncapped", "Slider clears cap.");
            shell.Search.Text = "FPS cap";
            shell.Navigate(Section.Search);
            Find<TextBox>(shell, "FrameRateInput").Text = "60";
            shell.Navigate(Section.Overview);
            Assert(Find<Slider>(shell, "FrameRate").Value == 60, "Search follows the same model.");
            var gen = Find<ComboBox>(shell, "FrameGen");
            gen.SelectedIndex = 1;
            Assert(Find<TextBlock>(shell, "FrameTiming").Text.Contains("30 rendered + 30 generated"), "Live 2x summary.");
            await Shot(shell, "generation-compact", 700, 520, 1.5);
            await Shot(shell, "generation", 1110, 768, 1);
            gen = Find<ComboBox>(shell, "FrameGen");
            var upscaler = Find<ComboBox>(shell, "Upscaler");
            upscaler.SelectedIndex = Array.IndexOf(Option.ByKey["Upscaler"].Values, "Off");
            Assert(upscaler.SelectedItem.Equals("Off") &&
                Find<TextBlock>(shell, "LaunchSummary").Text.Contains("required by frame generation"),
                "Explain the launch override without changing the requested upscaler.");
            gen.SelectedIndex = 0;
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
            Tree(shell.ContentStack).Concat(Tree(shell.Preparation)).OfType<T>()
                .Single(x => AutomationProperties.GetAutomationId(x) == id);

        static async Task Shot(Shell shell, string name, int width, int height, double scale, Action beforeCapture = null)
        {
            var root = shell.Root;
            var size = new Size(width,height);
            // Settle edits at the previous DPI before asking WPF for a new layout pass.
            root.UpdateLayout();
            VisualTreeHelper.SetRootDpi(root, new DpiScale(scale, scale));
            shell.Resize(width,height);
            root.Measure(size);
            root.Arrange(new Rect(size));
            root.UpdateLayout();
            await Dispatcher.Yield(DispatcherPriority.ContextIdle);
            root.Measure(size);
            root.Arrange(new Rect(size));
            root.UpdateLayout();
            // The hidden test window has no controller polling timer after a resize.
            if (beforeCapture != null)
            {
                beforeCapture();
                root.Measure(size);
                root.Arrange(new Rect(size));
                root.UpdateLayout();
            }
            var bitmap = new RenderTargetBitmap((int)Math.Ceiling(width * scale), (int)Math.Ceiling(height * scale),
                96 * scale, 96 * scale, PixelFormats.Pbgra32);
            bitmap.Render(root);
            var encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(bitmap));
            using var stream = File.Create(Path.Combine(output,name + ".png"));
            encoder.Save(stream);
            if (name is "overview" or "overview-generation" or "compact" or "small")
            {
                // Compare the visible strokes, including the side bearing of
                // the L and the angled stroke of the V at this display scale.
                int FirstInk(FrameworkElement part)
                {
                    int top = (int)Math.Floor(part.TranslatePoint(new Point(), root).Y * scale);
                    var crop = new Int32Rect(0, top, (int)(90 * scale), (int)(part.ActualHeight * scale));
                    int stride = crop.Width * 4;
                    var pixels = new byte[stride * crop.Height];
                    bitmap.CopyPixels(crop, pixels, stride, 0);
                    for (int x = 0; x < crop.Width; x++)
                        for (int y = 0; y < crop.Height; y++)
                            if (pixels[y * stride + x * 4 + 2] > 113) return x;
                    throw new Exception("Missing sidebar ink in " + name);
                }
                int mark = FirstInk(shell.BrandScale), caption = FirstInk(shell.BrandSubtitle);
                Console.WriteLine($"Branding {name} at {scale}x starts at pixels {mark} and {caption}");
                Assert(mark == caption, $"Aligned sidebar ink in {name}. Wordmark {mark}, Launcher {caption}.");
            }
            Assert(shell.BrandScale.ActualWidth > 0 && shell.Brand.ActualWidth <= shell.Rail.ActualWidth
                && shell.BrandSubtitle.Text == "Launcher" && shell.BrandSubtitle.ActualHeight > 0,
                "Sidebar branding fits in " + name);
            Assert(shell.ContentStack.ActualWidth > 420, "Body too narrow in " + name);
            Assert(shell.Scroll.ScrollableWidth < 1, "Horizontal clipping in " + name);
        }
    }
}
