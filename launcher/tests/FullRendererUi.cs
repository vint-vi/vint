using System;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Threading;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static async Task VerifyCustomVise()
        {
            var store = new Store(Path.Combine(scratch, "custom-vise", "package"));
            void Placeholder(string name)
            {
                var path = Path.Combine(store.Root, name);
                Directory.CreateDirectory(Path.GetDirectoryName(path));
                File.WriteAllText(path, "Inert UI fixture");
            }
            Placeholder(@"bin\vint.exe");
            Placeholder(@"bin\native\vint-native.exe");
            Placeholder(@"vise-scripts\nofilter.luau"); // a seed alone is not the native bundle
            var shell = new Shell();
            var settings = store.Load();
            await shell.LoadState(store, settings, Radeon());
            shell.Game = new Title(@"D:\Games\Sample", @"D:\Games\Sample\Sample.exe", "012345AB", "Coastal Drive");
            string Status() => Find<TextBlock>(shell, "CustomViseStatus").Text;
            void Flip(string key)
            {
                var item = Find<ToggleButton>(shell, key);
                item.IsChecked = !item.IsChecked;
                item.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            }
            void Setup() => shell.Navigate(Section.System);
            const string custom = "FullRendererCustomMods";
            Setup();
            Assert(Status().StartsWith("Off.") && Status().Contains("bundle is missing"),
                "A missing native VISE bundle has its own message.");
            Placeholder(@"addons\VISE-1.2.2.zip"); // only existence is inspected, never opened
            shell.RefreshMods();
            Assert(Status().Contains("VISE loader") && shell.Settings[custom] == "Off",
                "Installing a bundle does not enable plugins.");
            Find<Button>(shell, "FullRendererMods").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert(shell.Current == Section.Mods && !Find<ToggleButton>(shell, custom).IsChecked.Value,
                "Setup opens Mods without changing the switch.");
            Assert(!Find<ToggleButton>(shell, "DirectDataMods").IsChecked.Value &&
                Find<Button>(shell, "DirectModsReview").IsEnabled, "Preview is available without opting into Direct data mods.");
            Flip("DirectDataMods");
            Assert(await shell.Flush() && store.Load()["DirectDataMods"] == "On" &&
                FullRenderer.NativeMenuArguments(shell.Settings, _ => throw new InvalidOperationException("Unexpected VISE staging")) == " --vint-data-mods",
                "Only explicit local consent enables Direct data files.");
            Flip("ModMenu");
            Assert(Find<TextBlock>(shell, "DirectModsStatus").Text.Contains("Paused") &&
                FullRenderer.NativeMenuArguments(shell.Settings, _ => "menu") == " --vint-vise menu" &&
                FullRenderer.NativeMenuArguments(shell.Settings, _ => "off") == " --no-mods",
                "VISE gates data files even with no menu selected.");
            var disable = Find<Button>(shell, "DirectModsDisableVise");
            Assert(disable.Visibility == Visibility.Visible, "The loader can be turned off on the paused row.");
            disable.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert(await shell.Flush() && store.Load()["ModMenu"] == "Off" && shell.Settings["DirectDataMods"] == "On" &&
                !Find<ToggleButton>(shell, "ModMenu").IsChecked.Value &&
                Find<Button>(shell, "DirectModsDisableVise").Visibility == Visibility.Collapsed &&
                !Find<TextBlock>(shell, "DirectModsStatus").Text.Contains("Paused"),
                "Turning off VISE resumes previously enabled data mods and refreshes both rows.");
            Flip("ModMenu");
            Flip("DirectDataMods");
            Assert(Status().Contains("No files selected") && shell.Settings[custom] == "Off", "Menus alone need no custom code.");
            Placeholder(@"bin\plugins\one.asi");
            Placeholder(@"bin\plugins\vise-menu.asi");
            Placeholder(@"bin\plugins\.disabled\skip.asi");
            Placeholder(@"bin\scripts\two.luau");
            Placeholder(@"bin\scripts\lib\skip.luau");
            shell.RefreshMods();
            Assert(Status().StartsWith("Off.") && Status().Contains("1 ASI plugin and 1 Luau script") &&
                Status().Contains("Turn on Custom VISE plugins and scripts"), "Only selected user files count.");
            Placeholder(@"bin\mods\loose.asi");
            Setup();
            var limits = Tree(shell.ContentStack).OfType<TextBlock>().Single(t => t.Text.Contains("Loose DLL or ASI"));
            Assert(!limits.Text.Contains("Custom VISE") && Find<Button>(shell, "FullRendererLooseMods").IsEnabled && Status().StartsWith("Off."),
                "Loose plugins remain unsupported while VISE is merely switched off.");
            await Shot(shell, "custom-vise-setup", 1110, 1800, 1);
            shell.Navigate(Section.Mods);
            Flip(custom);
            Assert(Status().StartsWith("On.") && Status().Contains("next Play") &&
                await shell.Flush() && store.Load()[custom] == "On", "Custom selection requires explicit local consent.");
            await Shot(shell, "custom-vise-on", 700, 520, 1.5);
            Flip("Mod:two.luau");
            Assert(Status().Contains("1 ASI plugin selected"), "Individual switch changes refresh the count.");
            Flip("Mod:two.luau");
            Flip("ModMenu");
            Assert(Status().StartsWith("On.") && Status().Contains("Turn on the VISE loader") &&
                shell.Settings[custom] == "On", "The loader is independent from custom consent.");
            Flip("ModMenu");
            Setup();
            Assert(Status().StartsWith("On.") && Status().Contains("1 ASI plugin and 1 Luau script") &&
                !shell.Running && !shell.IsVisible, "Setup reflects both enabled file types without starting a game.");
            await shell.Flush();
        }

        static void VerifyDirectDataMods()
        {
            var settings = Preferences.Load("ConversionMode=Full\nDirectDataMods=On");
            Assert(!Preferences.Export(settings).ContainsKey("DirectDataMods") &&
                !Preferences.Import(settings.Serialize()).ContainsKey("DirectDataMods") &&
                !Slot.From(settings, true).Settings.ContainsKey("DirectDataMods"), "Data mod consent is local only.");
            Assert(FullRenderer.NativeMenuArguments(settings, _ => "menu") == " --no-mods",
                "The Direct data switch never affects legacy conversions.");
            Assert(FullRenderer.ModCommand("earlier", "rain-1") == "direct-mods earlier rain-1", "Move the native ID only.");
            Fails<InvalidDataException>(() => FullRenderer.ModCommand("enable", "rain --vint-vise menu"), "invalid ID");
            Fails<InvalidDataException>(() => FullRenderer.ModCommand("delete", "rain"), "unknown mod action");
            Fails<InvalidDataException>(() => DirectModReport.Read("{}"), "wrong report schema");
            var report = DirectModReport.Read(@"{
                ""schema"":""openrage-loader-report/1"",""loader"":""enginehook"",""held_off"":false,""diagnostics"":[],
                ""mods"":[{""id"":""a"",""rank"":2,""status"":""active"",""enabled"":true,""switchable"":true,""notes"":[]},
                        {""id"":""b"",""rank"":0,""status"":""missing_dependency"",""notes"":[""requires x""]},
                        {""id"":""c"",""rank"":1,""status"":""active"",""notes"":[]}],
                ""conflicts"":[{""virtual"":""data/common/rain.xml"",""winner"":""a"",""overridden"":[""c""]}]}");
            Assert(report.mods.Select(m => m.id).SequenceEqual(new[] { "c", "a", "b" }) &&
                report.mods[1].switchable && report.mods[2].notes.Single() == "requires x" &&
                report.conflicts.Single().@virtual == "data/common/rain.xml", "Display native order, conflicts and omissions.");
        }

        static async Task VerifyFullRendererPage(Shell shell, Store store)
        {
            VerifyDirectDataMods();
            await VerifyFullRendererSync();
            await VerifyCustomVise();
            var old = Preferences.Load("Resolution=1440p");
            var directPrefs = Preferences.Load("ConversionMode=Direct");
            Assert(Preferences.Load(directPrefs.Serialize())["ConversionMode"] == "Direct" &&
                !Preferences.Export(directPrefs).ContainsKey("ConversionMode") &&
                !Preferences.Import(directPrefs.Serialize()).ContainsKey("ConversionMode"), "Direct is saved locally only.");
            old["FullRendererFolder"] = Path.Combine(store.Root, "test-cache");
            var exported = Preferences.Export(old);
            Assert(!exported.ContainsKey("FullRendererFolder") && !exported.ContainsKey("FullRenderer") &&
                !Preferences.Import(old.Serialize()).ContainsKey("FullRenderer"), "Portable settings cannot change cache paths.");
            var slot = Slot.From(old, true);
            Assert(!slot.Settings.ContainsKey("FullRenderer"), "Profiles leave the retired renderer key local.");
            slot.Apply(old, true);
            Assert(old["ConversionMode"] == "Direct", "Loading a profile keeps Direct.");
            foreach (var apply in new Action<Values>[] { Preferences.IndoorQuality, Preferences.IndoorNative, s => Preferences.Recommend(s, Radeon()) })
            {
                apply(old);
                Assert(old["ConversionMode"] == "Direct", "Ready-made setups preserve the local mode.");
            }

            var preset = Preferences.Load("ConversionMode=Direct");
            Preferences.IndoorQuality(preset);
            string prior = new System.Web.Script.Serialization.JavaScriptSerializer().Serialize(FullRenderer.NativeOptions(preset, Radeon()));
            Preferences.IndoorQuality(preset);
            string merged = FullRenderer.MergeSettings("render_scale = 100\nwide_output = 3440x1440\npresent = tearing\n", prior,
                FullRenderer.NativeOptions(preset, Radeon()));
            Assert(merged.Contains("render_scale = 67") && merged.Contains("wide_output = off") && merged.Contains("present = tearing"),
                "Reapplying a Direct preset replaces the matching F10 override and preserves unrelated settings.");
            preset["D_reflection_quality"] = "high";
            FullRenderer.RecordEdit(preset, "title.terrain", "ultra");
            Preferences.IndoorNative(preset);
            var nativeAA = FullRenderer.NativeOptions(preset, Radeon());
            Assert(nativeAA["vint_profile"] == "ps5-pro" && nativeAA["internal_resolution"] == "2160p" &&
                nativeAA["render_scale"] == "100" && nativeAA["fsr_sharpness"] == "20" &&
                nativeAA["title.motion_blur"] == "off" && nativeAA["perf_overlay"] == "full" &&
                !nativeAA.ContainsKey("title.reflections") && !nativeAA.ContainsKey("title.terrain"),
                "4K Native AA replaces pinned graphics levels and then applies its motion blur choice.");
            var smallCard = new Hardware { Vram = 8, Ram = 16, Threads = 8, Height = 2160 };
            Preferences.Recommend(preset, smallCard);
            var recommended = FullRenderer.NativeOptions(preset, smallCard);
            Assert(recommended["vint_profile"] == "series-s" && recommended["internal_resolution"] == "1080p" &&
                recommended["render_scale"] == "67" && recommended["fps_cap"] == "40" &&
                !recommended.ContainsKey("title.motion_blur") && preset["Profile"] == "Auto",
                "Small cards get explicit Direct settings without writing an obsolete GPU profile.");

            string binary = Path.Combine(store.Bin, "native", "vint-native.exe");
            Directory.CreateDirectory(Path.GetDirectoryName(binary));
            File.WriteAllText(binary, "Inert offline UI fixture");
            void Click(ButtonBase item) => item.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            shell.RendererPresent = false;
            shell.Navigate(Section.Overview);
            await Shot(shell, "renderer-missing", 1110, 768, 1);
            Assert(Tree(shell.overviewPlay).OfType<TextBlock>().Any(t => t.Text == "Download renderer"),
                "An installation without the renderer offers the download instead of Play.");
            shell.Navigate(Section.System);
            Assert(Find<Button>(shell, "FullRendererDownload").IsEnabled && !shell.PrepAction.IsEnabled, "Setup offers the same download.");
            await Shot(shell, "renderer-missing-setup", 1110, 768, 1);
            shell.RendererPresent = true;
            shell.Navigate(Section.Overview);
            shell.Navigate(Section.System);
            Assert(shell.PageTitle.Text == "System" && !shell.Running, "Setup opens without starting preparation.");
            Assert(Find<Button>(shell, "FullRendererCheck").IsEnabled && !Find<Button>(shell, "FullRendererRemove").IsEnabled,
                "Checking is explicit. Removal requires a measured store.");
            await Shot(shell, "full-renderer", 1110, 768, 1);
            await Shot(shell, "full-renderer-small", 700, 520, 1.5);
            shell.PadAction(Pad.Cancel);
            Assert(shell.Current == Section.Overview, "Controller Back returns to Overview.");
            await VerifyApplicability(shell);
            shell.Navigate(Section.Display);
            var scheduler = Find<ComboBox>(shell, "FgScheduler");
            int oldPacing = scheduler.SelectedIndex;
            bool oldGeneration = Find<ToggleButton>(shell, "FrameGen").IsChecked == true;
            scheduler.SelectedIndex = Array.IndexOf(Option.ByKey["FgScheduler"].Values, "EngineHook");
            SetSwitch(shell, "FrameGen", true);
            shell.Navigate(Section.Overview);
            Assert(Find<TextBlock>(shell, "LaunchSummary").Text.Contains("EngineHook pacing") &&
                Find<TextBlock>(shell, "FrameTiming").Text.Contains("FSR 2× requested"),
                "Overview follows both pacing and generation.");
            await Shot(shell, "overview-generation", 1110, 1320, 1);
            shell.Navigate(Section.Display);
            Find<ComboBox>(shell, "FgScheduler").SelectedIndex = oldPacing;
            SetSwitch(shell, "FrameGen", oldGeneration);
            shell.Navigate(Section.System);
            bool HasReaders() => Tree(shell.ContentStack).OfType<ComboBox>().Any(b =>
                AutomationProperties.GetAutomationId(b) == "TextureReaders");
            var storageMode = Find<ComboBox>(shell, "ConversionMode");
            Assert((string)storageMode.SelectedItem == "Direct" && !HasReaders(),
                "Setup starts on Direct without a conversion.");
            storageMode.SelectedItem = "Full";

            void SetStatus(bool ready, long available)
            {
                var state = new FullRendererStatus { Type = "status", Ready = ready, RemainingBytes = 20L << 30, Message = "Synthetic status" };
                state.CheckSpace(available, 100L << 30);
                shell.SyntheticStatus(state, !ready);
                shell.Navigate(Section.System);
            }
            SetStatus(false, 1);
            Assert(Find<TextBlock>(shell, "FullRendererStatus").Text == "More space needed", "Too little space blocks preparation.");
            Assert(!Find<Button>(shell, "FullRendererRebuild").IsEnabled, "A rebuild must fit on the selected drive.");
            SetStatus(false, 60L << 30);
            Assert(!Find<Button>(shell, "FullRendererRebuild").IsEnabled, "Enough room to resume does not imply enough to rebuild.");
            shell.BusyRedrawFixture();
            var checkedStatus = shell.FullState;
            var readers = Find<ComboBox>(shell, "TextureReaders");
            Assert((string)readers.SelectedItem == "1" && readers.Items.Count == 4, "Texture read parallelism is opt-in.");
            readers.SelectedItem = "4";
            Assert(shell.Settings["TextureReaders"] == "4" && shell.FullState == checkedStatus,
                "Reader count does not invalidate readiness or require a rebuild.");
            var mode = Find<ComboBox>(shell, "ConversionMode");
            Assert(mode.IsEnabled && mode.Items.Cast<string>().SequenceEqual(new[] { "Direct", "Full", "Selective" }),
                "The conversion choice offers all three modes after a busy redraw.");
            mode.SelectedItem = "Selective";
            Assert(Find<ComboBox>(shell, "ConversionMode").Width == mode.Width, "Conversion names keep a fixed control width.");
            Assert(shell.FullState == null && !Find<Button>(shell, "FullRendererRebuild").IsEnabled &&
                !shell.PrepAction.IsEnabled && shell.PrepCheck.IsEnabled, "Changing conversion mode requires a fresh check.");
            SetStatus(false, 60L << 30);
            var rebuild = Find<Button>(shell, "FullRendererRebuild");
            Assert(rebuild.IsEnabled, "Selective rebuild fits after releasing the converted files.");
            Click(rebuild);
            Assert((string)shell.Accept.Content == "Clear & rebuild" && shell.Description.Text.Contains("Selective") &&
                shell.Description.Text.Contains("cannot be undone") && shell.Description.Text.Contains("100 GiB") &&
                shell.Description.Text.Contains("150 GiB") && shell.Description.Text.Contains(FullRenderer.DefaultFolder(store)),
                "Rebuild consent identifies the actual folder, mode, size and irreversible step.");
            await Shot(shell, "rebuild-consent", 700, 520, 1.5);
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            Assert(!shell.Running && shell.FullState?.UsedBytes == 100L << 30 &&
                !Directory.Exists(FullRenderer.DefaultFolder(store)), "Cancelling does not touch the cache.");
            Find<ComboBox>(shell, "ConversionMode").SelectedItem = "Direct";
            bool HasLegacyAction() => Tree(shell.ContentStack).OfType<Button>().Any(b =>
                AutomationProperties.GetAutomationId(b) == "FullRendererRemoveLegacy");
            string setup = string.Join(" ", Tree(shell.ContentStack).OfType<TextBlock>().Select(t => t.Text));
            Assert(shell.FullState == null && !shell.PrepAction.IsEnabled && Find<Button>(shell, "FullRendererVerify").IsEnabled &&
                !HasReaders() && !HasLegacyAction() && setup.Contains("6 GiB") &&
                setup.Contains("recommended") && setup.Contains("190 GiB") && setup.Contains("150 GiB"),
                "Direct shows its own requirements. Checking the game is optional and previous conversions are protected.");
            Assert(await shell.Flush() && store.Load()["ConversionMode"] == "Direct", "Direct survives a launcher save.");
            var direct = new FullRendererStatus { Type = "status", Ready = true, Message = "Direct ready" };
            direct.CheckSpace(6L << 30, 8L << 20, "Direct");
            shell.SyntheticStatus(direct, false);
            shell.Navigate(Section.System);
            Assert(!HasLegacyAction(), "A prepared Direct cache alone does not authorize removing previous conversions.");
            Click(Find<Button>(shell, "FullRendererRebuild"));
            Assert(shell.Description.Text.Contains(Path.Combine(FullRenderer.DefaultFolder(store), "enginehook", "direct")) &&
                shell.Description.Text.Contains("8 MiB") && shell.Description.Text.Contains("6 GiB") &&
                shell.Description.Text.Contains("versioned Direct folders") && shell.Description.Text.Contains("Full and Selective files stay in place"),
                "Direct rebuild consent covers all Direct generations and preserves the earlier conversions.");
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            direct.LegacyBytes = 121L << 30;
            shell.Navigate(Section.System);
            Click(Find<Button>(shell, "FullRendererRemoveLegacy"));
            Assert(shell.Description.Text.Contains("121 GiB") && shell.Description.Text.Contains("earlier storage folders") &&
                shell.Description.Text.Contains("cannot be undone") && shell.Description.Text.Contains("Direct files") &&
                shell.Description.Text.Contains(Path.Combine(FullRenderer.DefaultFolder(store), "enginehook")),
                "Old conversion cleanup requires separate, sized consent after successful Direct play.");
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            Assert(!shell.Running && shell.FullState == direct && !Directory.Exists(FullRenderer.DefaultFolder(store)),
                "Cancel leaves both stores and readiness untouched.");
            Find<ComboBox>(shell, "ConversionMode").SelectedItem = "Full";
            Assert(shell.FullState == null && !HasLegacyAction() && Find<ComboBox>(shell, "TextureReaders").IsEnabled &&
                (string)Find<ComboBox>(shell, "TextureReaders").SelectedItem == "4", "Switching back restores Full settings and invalidates Direct status.");
            SetStatus(false, 100L << 30);
            await VerifyPreparation(shell);
            var resume = Find<Button>(shell, "FullRendererPrepare");
            Assert((string)resume.Content == "Resume", "A partial conversion resumes.");
            Click(resume);
            Assert(shell.Shade.Visibility == Visibility.Visible && !shell.Running, "Resuming asks first.");
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            Click(Find<Button>(shell, "FullRendererRemove"));
            Assert(shell.Description.Text.Contains(FullRenderer.DefaultFolder(store)) && shell.Description.Text.Contains("100 GiB"),
                "The removal confirmation identifies the folder and size.");
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            SetStatus(true, 1);
            await VerifyFullWarmup(shell);
            Assert(shell.RailPlay.IsEnabled && shell.PrepAction.Visibility == Visibility.Collapsed && !shell.Running &&
                !Directory.Exists(FullRenderer.DefaultFolder(store)), "Only checked stores show Play. Cancel made no files.");
            string oldFrameGen = shell.Settings["FrameGen"];
            shell.Settings["FrameGen"] = "FSR 2x";
            FullRenderer.RecordEdit(shell.Settings, "FrameGen");
            shell.Settings["Extra"] = "VINT_UNKNOWN=1";
            Click(shell.RailPlay);
            Assert(shell.Shade.Visibility == Visibility.Visible && !shell.Running &&
                shell.Description.Text.Contains("Missing the frame generation DLL") &&
                !shell.Description.Text.Contains("VINT_UNKNOWN"), "Play asks only about missing files.");
            await Shot(shell, "full-renderer-consent", 700, 520, 1.5);
            Assert(shell.Accept.TranslatePoint(new Point(0, shell.Accept.ActualHeight), shell.Root).Y < shell.Root.ActualHeight,
                "The missing file prompt fits a compact window.");
            shell.PadAction(Pad.Cancel);
            await Dispatcher.Yield(DispatcherPriority.Background);
            shell.Settings["FrameGen"] = oldFrameGen;
            FullRenderer.RecordEdit(shell.Settings, "FrameGen");
            shell.Settings["Extra"] = "";
            shell.HideNotice();
        }
    }
}
