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
            Assert(shell.Current == Section.Display, "R1 advances pages.");
            shell.PadAction(Pad.Search);
            shell.PadAction(Pad.Select);
            shell.PadAction(Pad.Delete);
            shell.PadAction(Pad.Down);
            shell.PadAction(Pad.Select);
            shell.PadAction(Pad.Start);
            await System.Windows.Threading.Dispatcher.Yield(System.Windows.Threading.DispatcherPriority.Background);
            Assert(shell.Current == Section.Search && shell.Search.Text == "a", "Triangle opens the keyboard and Options submits.");
            shell.PadAction(Pad.Cancel);
            Assert(shell.Current == Section.Display && shell.Search.Text == "", "Circle leaves search on the starting page.");
            shell.Navigate(Section.Overview);
            await VerifyQuickSettings(shell, store);
            Assert(!Tree(shell.ContentStack).OfType<Image>().Any(), "Overview has no backdrop artwork.");
            Assert(shell.Rail.Background is SolidColorBrush rail && rail.Color == Color.FromRgb(0x26,0x26,0x3d)
                && rail.Opacity == 1, "Opaque navy sidebar.");
            Assert(shell.Wordmark.Data.Bounds.Size == new Size(148.5, 49),
                "VINT keeps its full width and 70 percent cap height.");
            Assert(shell.Wordmark.Fill == null && shell.Wordmark.StrokeThickness == 2
                && shell.Wordmark.Stroke is SolidColorBrush stroke && stroke.Color == Color.FromRgb(0xfe,0xb5,0xed)
                && AutomationProperties.GetName(shell.Wordmark) == "VINT", "Hollow pink VINT outline.");
            shell.Navigate(Section.Picture);
            await Shot(shell, "picture",1110,768,1);
            var rr = Find<ToggleButton>(shell, "RayRegeneration");
            Assert(rr.IsChecked == false, "Ray Regeneration starts off.");
            rr.IsChecked = true;
            rr.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            var broad = Find<ToggleButton>(shell, "RayRough");
            var masks = Find<ComboBox>(shell, "FsrMasks");
            Assert(broad.IsChecked == false && masks.SelectedIndex == 0, "Temporal experiments start off.");
            broad.IsChecked = true;
            broad.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            masks.SelectedIndex = 3;
            var scope = Find<ComboBox>(shell, "RayScope");
            scope.SelectedIndex = 2;
            Assert(s["RayRegeneration"] == "On" && s["RayScope"] == "Opaque", "Ray Regeneration controls update the model.");
            Assert(await shell.Flush(), "UI auto-save succeeds.");
            Assert(store.Load()["RayRough"] == "On" && store.Load()["FsrMasks"] == "Both", "Temporal choices persist.");
            Assert(store.Load()["RayScope"] == "Opaque", "Persisted setting can be reopened.");
            await Shot(shell, "picture-on",1110,768,1);
            Assert(shell.Scroll.ScrollableHeight == 0, "Picture controls fit at normal desktop size.");
            shell.Navigate(Section.World);
            await Shot(shell, "weather",1110,768,1);
            Assert(Find<ComboBox>(shell, "Weather").SelectedIndex == 0
                && Find<ToggleButton>(shell, "RainFix").IsChecked == false, "Weather starts seasonal with optional rain.");
            shell.Navigate(Section.Display);
            await Shot(shell, "display",1110,768,1);
            shell.Navigate(Section.Overview);
            await Shot(shell, "compact",810,650,1.25);
            await Shot(shell, "small",700,520,1.5);
            shell.Navigate(Section.System);
            await Shot(shell, "system-small",700,520,1.5);
            shell.Navigate(Section.Experiments);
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
            var v5 = Option.All.Where(o => o.Group == "Runtime V5" && o.Key != "V5Mode").Select(o => o.Key).ToArray();
            var beforeV5 = store.Load();
            foreach (string state in new[] { "On", "Off" })
            {
                var all = ReachExperiment<Button>("RuntimeV5All");
                Assert((string)all.Content == (state == "On" ? "Enable all" : "Disable all"), "Runtime V5 group label");
                all.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "V5 saved.");
                var saved = store.Load();
                Assert(v5.Length == 7 && v5.All(k => saved[k] == state) &&
                    Option.All.Where(o => o.Group != "Runtime V5").All(o => saved[o.Key] == beforeV5[o.Key]), "Only V5 changes.");
            }
            var v8 = Option.All.Where(o => o.Group == "Runtime V8").Select(o => o.Key).ToArray();
            var countsV8 = new[] { 0, 0, 0, 1, 9, 5, 14 };
            foreach (int i in new[] { 1, 2, 3, 4, 5, 6, 0 })
            {
                ReachExperiment<ComboBox>("RuntimeV8Preset").SelectedIndex = i;
                ReachExperiment<Button>("RuntimeV8Apply").RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(ReachExperiment<ComboBox>("RuntimeV8Preset").SelectedIndex == i, "Show the active comparison preset.");
                Assert(await shell.Flush(), "V8 preset persisted.");
                var result = store.Load();
                Assert(v8.Count(k => result[k] == "On") == countsV8[i] && result["V3Compute"] == "Off"
                    && result["V2Relay"] == (i > 0 ? "On" : "Off") && result["V7Geometry"] == (i > 1 ? "On" : "Off")
                    && result["V8Geometry"] == (i == 4 || i == 6 ? "On" : "Off")
                    && result["V8Detile"] == (i == 5 || i == 6 ? "On" : "Off"), "V8 preset selection");
            }
            var v9 = Option.All.Where(o => o.Group == "Runtime V9").Select(o => o.Key).ToArray();
            foreach (int i in new[] { 7, 8, 9, 10, 11, 0 })
            {
                ReachExperiment<ComboBox>("RuntimeV8Preset").SelectedIndex = i;
                ReachExperiment<Button>("RuntimeV8Apply").RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "V9 preset persisted.");
                var result = store.Load();
                Assert(v9.Count(k => result[k] == "On") == (i == 0 ? 0 : i == 7 ? 1 : i == 8 ? 10 : i == 9 ? 4 : 14)
                    && result["V8Structures"] == (i == 11 || i == 0 ? "Off" : "On")
                    && result["V9Landing"] == (i >= 9 ? "On" : "Off"), "V9 preset selection");
            }
            var beforeV9 = store.Load();
            foreach (string state in new[] { "On", "Off" })
            {
                var all = ReachExperiment<Button>("RuntimeV9All");
                Assert((string)all.Content == (state == "On" ? "Enable all" : "Disable all"), "Runtime V9 group label");
                all.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "V9 saved.");
                var saved = store.Load();
                Assert(v9.Length == 14 && v9.All(k => saved[k] == state) &&
                    Option.All.Where(o => o.Group != "Runtime V9").All(o => saved[o.Key] == beforeV9[o.Key]), "Only V9 changes.");
            }
            var beforeV8 = store.Load();
            foreach (string state in new[] { "On", "Off" })
            {
                var all = ReachExperiment<Button>("RuntimeV8All");
                Assert((string)all.Content == (state == "On" ? "Enable all" : "Disable all"), "Runtime V8 group label");
                all.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "V8 saved.");
                var saved = store.Load();
                Assert(v8.Length == 14 && v8.All(k => saved[k] == state) &&
                    Option.All.Where(o => o.Group != "Runtime V8").All(o => saved[o.Key] == beforeV8[o.Key]), "Only V8 changes.");
            }
            var v7 = Option.All.Where(o => o.Group == "Runtime V7").Select(o => o.Key).ToArray();
            foreach (var preset in new[] { "Scheduling", "Shaders" })
            {
                ReachExperiment<Button>("RuntimeV7" + preset).RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "Comparison preset saved.");
                var selection = store.Load();
                var keys = preset == "Scheduling" ? v7.Take(5) : v7.Skip(5).Take(6);
                Assert(v7.All(k => selection[k] == (keys.Contains(k) ? "On" : "Off")), "V7 preset isolation");
            }
            var beforeV7 = store.Load();
            foreach (string state in new[] { "On", "Off" })
            {
                var all = ReachExperiment<Button>("RuntimeV7All");
                Assert((string)all.Content == (state == "On" ? "Enable all" : "Disable all"), "Runtime V7 group label");
                all.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "V7 saved.");
                var saved = store.Load();
                Assert(v7.Length == 12 && v7.All(k => saved[k] == state) &&
                    Option.All.Where(o => o.Group != "Runtime V7").All(o => saved[o.Key] == beforeV7[o.Key]), "Only V7 changes.");
            }
            var v6 = Option.All.Where(o => o.Group == "Runtime V6").Select(o => o.Key).ToArray();
            var beforeV6 = store.Load();
            foreach (string state in new[] { "On", "Off" })
            {
                var all = ReachExperiment<Button>("RuntimeV6All");
                Assert((string)all.Content == (state == "On" ? "Enable all" : "Disable all"), "Runtime V6 group label");
                all.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "V6 saved.");
                var saved = store.Load();
                Assert(v6.Length == 12 && v6.All(k => saved[k] == state) &&
                    Option.All.Where(o => o.Group != "Runtime V6").All(o => saved[o.Key] == beforeV6[o.Key]), "Only V6 changes.");
            }
            var v4 = Option.All.Where(o => o.Group == "Runtime V4").Select(o => o.Key).ToArray();
            var beforeV4 = store.Load();
            foreach (string state in new[] { "On", "Off" })
            {
                var all = ReachExperiment<Button>("RuntimeV4All");
                Assert((string)all.Content == (state == "On" ? "Enable all" : "Disable all"), "Runtime V4 group label");
                all.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "V4 saved.");
                var saved = store.Load();
                Assert(v4.Length == 6 && v4.All(k => saved[k] == state) &&
                    Option.All.Where(o => o.Group != "Runtime V4").All(o => saved[o.Key] == beforeV4[o.Key]), "Only V4 changes.");
            }
            var v3 = Option.All.Where(o => o.Group == "Runtime V3").Select(o => o.Key).ToArray();
            var beforeV3 = store.Load();
            foreach (string state in new[] { "On", "Off" })
            {
                var all = ReachExperiment<Button>("RuntimeV3All");
                Assert((string)all.Content == (state == "On" ? "Enable all" : "Disable all"), "Runtime V3 group label");
                all.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "V3 saved.");
                var saved = store.Load();
                Assert(v3.Length == 5 && v3.All(k => saved[k] == state) &&
                    Option.All.Where(o => o.Group != "Runtime V3").All(o => saved[o.Key] == beforeV3[o.Key]), "Only V3 changes.");
            }
            var v2 = Option.All.Where(o => o.Group == "Runtime V2").Select(o => o.Key).ToArray();
            var beforeV2 = store.Load();
            foreach (string state in new[] { "On", "Off" })
            {
                var all = ReachExperiment<Button>("RuntimeV2All");
                Assert((string)all.Content == (state == "On" ? "Enable all" : "Disable all"), "Runtime V2 group label");
                all.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush(), "V2 saved.");
                var saved = store.Load();
                Assert(v2.Length == 8 && v2.All(k => saved[k] == state) &&
                    Option.All.Where(o => o.Group != "Runtime V2").All(o => saved[o.Key] == beforeV2[o.Key]), "Only V2 changes.");
            }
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
                    && Preferences.HybridCore().All(p => saved[p.Key] == beforeHustler[p.Key]),
                    "Only Hustler-AMD toggles change.");
            }
            var applyCore = ReachExperiment<Button>("HybridCore");
            Assert((string)applyCore.Content == "Apply", "Core preset is opt-in.");
            applyCore.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            Assert(await shell.Flush(), "Core settings saved.");
            var loadedCore = store.Load();
            Assert(Preferences.HybridCore().All(p => loadedCore[p.Key] == p.Value)
                && ReachExperiment<ComboBox>("NativeGather").SelectedIndex == 4
                && ReachExperiment<ComboBox>("NativeMarch").SelectedIndex == 6
                && ReachExperiment<ComboBox>("NativeMeshAllocation").SelectedIndex == 4
                && ReachExperiment<ToggleButton>("NativeSharedGeometry").IsChecked == true
                && ReachExperiment<ToggleButton>("NativeTemporal").IsChecked == true,
                "The preset updates visible controls and stored settings together.");
            var undoCore = ReachExperiment<Button>("HybridCore");
            Assert((string)undoCore.Content == "Undo", "Core can be undone.");
            undoCore.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            Assert(await shell.Flush() && store.Load()["NativeGather"] == "Off"
                && store.Load()["NativeSharedGeometry"] == "Off" && store.Load()["NativeBlur"] == "Off",
                "Undo restores the previous renderer.");
            var gather = ReachExperiment<ComboBox>("NativeGather");
            Assert(gather.SelectedIndex == 0 && gather.Items.Cast<string>().SequenceEqual(
                new[] { "Off", "Shader and batch", "Shader only", "Batch only", "Handwritten", "Prefetch" }), "Gather can isolate either change.");
            gather.SelectedIndex = 4;
            Assert(await shell.Flush() && store.Load()["NativeGather"] == "Handwritten", "Gather isolation persists.");
            gather.SelectedIndex = 5;
            Assert(await shell.Flush() && store.Load()["NativeGather"] == "Prefetch", "Gather prefetch persists.");
            var march = ReachExperiment<ComboBox>("NativeMarch");
            Assert(march.SelectedIndex == 0 && march.Items.Cast<string>().SequenceEqual(
                new[] { "Off", "Reuse inputs", "Scalar loads", "Guarded rows", "Grouped constants", "Shared depth", "Shared depth + slices" }), "Ray marching defaults to off.");
            march.SelectedIndex = 5;
            Assert(await shell.Flush() && store.Load()["NativeMarch"] == "Shared depth", "Ray marching choice persists.");
            march.SelectedIndex = 6;
            Assert(await shell.Flush() && store.Load()["NativeMarch"] == "Shared depth + slices", "Shared depth and slices persist.");
            var lights = ReachExperiment<ComboBox>("NativeLightRecords");
            Assert(lights.SelectedIndex == 0 && lights.Items.Cast<string>().SequenceEqual(
                new[] { "Off", "Grouped reads", "Include planes" }), "Material light reads default to off.");
            lights.SelectedIndex = 1;
            Assert(await shell.Flush() && store.Load()["NativeLightRecords"] == "Grouped reads", "Grouped reads persist.");
            lights.SelectedIndex = 2;
            Assert(await shell.Flush() && store.Load()["NativeLightRecords"] == "Include planes", "Light plane reads persist.");
            var meshReads = ReachExperiment<ComboBox>("NativeMeshConstants");
            Assert(meshReads.SelectedIndex == 0 && meshReads.Items.Cast<string>().SequenceEqual(
                new[] { "Off", "Restore after draw", "Retain pipeline" }), "Mesh constants are opt-in.");
            meshReads.SelectedIndex = 2;
            Assert(await shell.Flush() && store.Load()["NativeMeshConstants"] == "Retain pipeline", "Mesh pipeline selection persists.");
            var zeros = ReachExperiment<ComboBox>("NativeZeroTests");
            Assert(zeros.SelectedIndex == 0 && zeros.Items.Cast<string>().SequenceEqual(
                new[] { "Off", "Pairs", "Chains" }), "Lighting zero checks are opt-in.");
            zeros.SelectedIndex = 2;
            Assert(await shell.Flush() && store.Load()["NativeZeroTests"] == "Chains", "Chained zero checks persist.");
            var blur = ReachExperiment<ComboBox>("NativeBlur");
            Assert(blur.SelectedIndex == 0 && blur.Items.Cast<string>().SequenceEqual(
                new[] { "Off", "Native", "Wave rounding" }), "Native blur defaults to off.");
            blur.SelectedIndex = 2;
            Assert(await shell.Flush() && store.Load()["NativeBlur"] == "Wave rounding", "Wave rounding persists.");
            var exports = ReachExperiment<ComboBox>("NativeMeshAllocation");
            Assert(exports.SelectedIndex == 0 && exports.Items.Cast<string>().SequenceEqual(
                new[] { "Off", "Early allocation", "Early exports", "More shaders", "Merged indices", "Grouped counts" }), "Mesh outputs default to off.");
            exports.SelectedIndex = 2;
            Assert(await shell.Flush() && store.Load()["NativeMeshAllocation"] == "Early exports", "Early exports persist.");
            exports.SelectedIndex = 4;
            Assert(await shell.Flush() && store.Load()["NativeMeshAllocation"] == "Merged indices", "Merged mesh indices persist.");
            exports.SelectedIndex = 5;
            Assert(await shell.Flush() && store.Load()["NativeMeshAllocation"] == "Grouped counts", "Grouped counts persist.");
            var views = ReachExperiment<ComboBox>("NativeResolved");
            Assert(views.SelectedIndex == 0 && views.Items.Cast<string>().SequenceEqual(
                new[] { "Off", "View indices", "Constant offsets", "Constant buffer", "Direct reads" }), "Shader view resolution defaults to off.");
            views.SelectedIndex = 2;
            Assert(await shell.Flush() && store.Load()["NativeResolved"] == "Constant offsets", "Constant offsets persist.");
            views.SelectedIndex = 3;
            Assert(await shell.Flush() && store.Load()["NativeResolved"] == "Constant buffer", "Constant buffer persists.");
            views.SelectedIndex = 4;
            Assert(await shell.Flush() && store.Load()["NativeResolved"] == "Direct reads", "Direct reads persist.");
            var experiments = new[] { "V9Consolidate", "V9Submission", "V9Bursts", "V9Landing", "V9Geometry", "V9Local", "V9Classified", "V9Materials", "V9Spatial", "V9Glass", "V9Checker", "V9Shadows", "V9Barriers", "V9Profile", "V8Consolidate", "V8Bursts", "V8Detile", "V8Submission", "V8Cleanup", "V8Geometry", "V8Local", "V8Classified", "V8Materials", "V8Spatial", "V8Glass", "V8Checker", "V8Structures", "V8Profile", "V7Submission", "V7Landing", "V7Slots", "V7Indexed", "V7Predictive", "V7Geometry", "V7Probes", "V7Gathers", "V7Opaque", "V7Glass", "V7Resolve", "V7Attribution", "V6Reclaim", "V6Publication", "V6Indexed", "V6Geometry", "V6Probes", "V6Gathers", "V6Opaque", "V6Glass", "V6Resolve", "V6Predictive", "V6Classification", "V6Producers", "V5Submission", "V5Geometry", "V5Resources", "V5Lighting", "V5Structures", "V5Diagnostics", "V5Profile", "V4Geometry", "V4Submission", "V4Lighting", "V4Textures", "V4Streaming", "V4Profile", "V3Profile", "V3Textures", "V3Streaming", "V3Compute", "V3Pacing", "V2Relay", "V2Composition", "V2Buffers", "V2Streaming", "V2Textures", "V2Submission", "V2Pacing", "V2Profile", "RuntimeV1", "FgReserve", "NativeDeferred", "NativePanelSource", "NativePlanePair", "NativeTileOrder", "NativeRayClasses", "NativePanelUpload", "NativeRayRoutes", "HustlerProfiles", "HustlerProbe", "HustlerConstants", "HustlerCounters", "HustlerGI", "HustlerReflections", "NativeProducts", "NativeSharedGeometry", "NativeBind", "NativeDepthTiles", "NativeLighting", "NativeTemporal", "NativeMasks", "NativeWide", "NativeDisocclusion", "NativeMeshRows", "NativeLuminance", "NativeRadiance", "NativeReconstruction", "NativeShadows", "NativeTiled", "NativePlacement", "NativeCompact", "NativeConstants", "NativeOwner", "NativeAudit" };
            foreach (var key in experiments)
            {
                var toggle = ReachExperiment<ToggleButton>(key);
                Assert(toggle.IsChecked == false, key + " is opt-in.");
                toggle.IsChecked = true;
                toggle.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
                Assert(await shell.Flush() && store.Load()[key] == "On", key + " persists.");
            }
            await Shot(shell, "experiments-small",700,520,1.5);
            foreach (var key in experiments)
                Assert(ReachExperiment<ToggleButton>(key).IsChecked == true, key + " stays enabled in compact mode.");
            Assert(ReachExperiment<ComboBox>("NativeBlur").SelectedIndex == 2, "Blur fits compact screens.");
            Assert(ReachExperiment<ComboBox>("NativeMeshAllocation").SelectedIndex == 5, "Mesh outputs fit compact screens.");
            Assert(ReachExperiment<ComboBox>("NativeResolved").SelectedIndex == 4, "Shader views fit compact screens.");
            Assert(ReachExperiment<ComboBox>("NativeMeshConstants").SelectedIndex == 2, "Direct mesh choices fit compact screens.");
            Assert(ReachExperiment<ComboBox>("NativeZeroTests").SelectedIndex == 2, "Zero checks fit compact screens.");
            Assert(ReachExperiment<ComboBox>("NativeLightRecords").SelectedIndex == 2, "Light record reads fit compact screens.");
            Assert(ReachExperiment<ComboBox>("NativeMarch").SelectedIndex == 6, "Ray marching is reachable on compact screens.");
            Assert(ReachExperiment<ComboBox>("NativeGather").SelectedIndex == 5, "Gather is reachable on compact screens.");
            await Shot(shell, "experiments-small-end",700,520,1.5);
            var navScroll = (ScrollViewer)shell.Nav.Parent;
            Assert(navScroll.ScrollableHeight == 0, "All nine tabs fit on the compact rail.");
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
            foreach (string key in new[] { "Resolution", "Upscaler", "UpscaleQuality" })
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
            Assert(shell.BrandScale.ActualWidth > 0 && shell.Brand.ActualWidth <= shell.Rail.ActualWidth
                && shell.BrandSubtitle.Text == "Launcher" && shell.BrandSubtitle.ActualHeight > 0,
                "Sidebar branding fits in " + name);
            Assert(shell.ContentStack.ActualWidth > 420, "Body too narrow in " + name);
            Assert(shell.Scroll.ScrollableWidth < 1, "Horizontal clipping in " + name);
        }
    }
}
