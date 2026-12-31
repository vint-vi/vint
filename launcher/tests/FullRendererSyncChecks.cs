using System;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Threading;

namespace Vint.Launcher
{
    internal sealed partial class FullRenderer
    {
        // Exercise the actual INI/snapshot handoff in a scratch package. No
        // child process, native files or machine / title checks are needed.
        internal void WriteFixtureSettings(Values values, Hardware machine) =>
            WriteSettings(new Title(Path.Combine(store.Root, "example"), "offline.exe", "012345AB", "Fixture"), values, machine);
    }
}

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        static async Task VerifyNativeGraphicsPage(Shell shell)
        {
            await Shot(shell, "native-graphics", 1110, 768, 1, () =>
            {
                // Capture the same group even as new setup rows are added.
                var heading = shell.ContentStack.Children.OfType<FrameworkElement>().Single(e => Equals(e.Tag, "World and textures"));
                shell.Scroll.ScrollToVerticalOffset(heading.TranslatePoint(new Point(), shell.ContentStack).Y - 6);
            });
            Assert(shell.Scroll.VerticalOffset > 0 && shell.Scroll.VerticalOffset < shell.Scroll.ScrollableHeight,
                "The graphics capture is inside the page, below setup and above the last group.");
            var ids = Tree(shell.ContentStack).OfType<Control>().Select(AutomationProperties.GetAutomationId)
                .Where(id => !string.IsNullOrEmpty(id)).ToArray();
            Assert(ids.Distinct(StringComparer.OrdinalIgnoreCase).Count() == ids.Length,
                "Every Full renderer control has a unique ID. Duplicates " +
                string.Join(", ", ids.GroupBy(id => id).Where(g => g.Count() > 1).Select(g => g.Key)));
            Assert(NativeGraphics.Options.Select(o => o.Key).Distinct().Count() == NativeGraphics.Options.Length,
                "Native graphics keys are unique.");
            foreach (var option in NativeGraphics.Options)
            {
                var control = Find<Control>(shell, option.Key);
                var y = control.TranslatePoint(new Point(), shell.ContentStack).Y;
                Assert(option.Page == Section.FullRenderer && !Option.ByKey.ContainsKey(option.Key) && control.IsEnabled &&
                    control.Focusable && control.Visibility == Visibility.Visible && control.ActualHeight > 0 &&
                    y >= 0 && y + control.ActualHeight <= shell.Scroll.ExtentHeight + 1 &&
                    (option.IsToggle ? control is ToggleButton : control is ComboBox c && c.Items.Count == option.Values.Length),
                    "Reachable native setting with its complete choices: " + option.Key);
            }
        }

        static async Task VerifyNextSnapshot(Values settings, Hardware hw)
        {
            var store = new Store(Path.Combine(scratch, "sync-handoff", "package"));
            Directory.CreateDirectory(store.Bin);
            File.WriteAllText(store.Engine, "Offline fixture");
            var home = Directory.CreateDirectory(Path.Combine(store.Root, "native-data")).FullName;
            var ini = Path.Combine(home, "enginehook-settings.ini");
            var snapshot = Path.Combine(home, "vint-settings.json");
            store.Load(); // establish the initial write guard on this new package
            store.Save(settings);
            var renderer = new FullRenderer(store, null);
            renderer.WriteFixtureSettings(store.Load(), hw);
            string written = File.ReadAllText(ini), marker = File.ReadAllText(snapshot);
            var native = FullRenderer.ReadNative(written);
            Assert(native["effect_aim_vignette"] == "off" && native["title.terrain"] == "ultra" &&
                native["present"] == "tearing" && native["fsr4_model"] == "int8" &&
                marker.Contains("_edit.title.terrain") && !written.Contains("_edit."),
                "The same writer used at startup acknowledges revisions outside the native INI.");
            renderer.WriteFixtureSettings(store.Load(), hw);
            Assert(File.ReadAllText(ini) == written && File.ReadAllText(snapshot) == marker,
                "Replaying the saved launcher settings is idempotent.");
            // A later F10 save, followed by a launcher restart and another Check.
            File.WriteAllText(ini, written.Replace("title.terrain = ultra", "title.terrain = low")
                .Replace("effect_aim_vignette = off", "effect_aim_vignette = on")
                .Replace("present = tearing", "present = vsync"));
            var reopened = new Shell();
            await reopened.LoadState(store, store.Load(), hw);
            reopened.Navigate(Section.FullRenderer);
            Assert((string)Find<ComboBox>(reopened, "title.terrain").SelectedItem == "Low" &&
                (string)Find<ComboBox>(reopened, "present").SelectedItem == "V-Sync" &&
                Find<ToggleButton>(reopened, "effect_aim_vignette").IsChecked == true,
                "A fresh launcher reads post-write F10 values from disk.");
            renderer.WriteFixtureSettings(reopened.Settings, hw);
            native = FullRenderer.ReadNative(File.ReadAllText(ini));
            Assert(native["title.terrain"] == "low" && native["present"] == "vsync" &&
                native["effect_aim_vignette"] == "on", "The next startup does not replay an acknowledged edit.");
        }

        static async Task VerifyGraphicsPresets(Shell shell, Store store, Values s, Values normal, Func<Values, Values> merged)
        {
            ComboBox Choice(string key) => Find<ComboBox>(shell, key);
            string Current(string key) => (string)Choice(key).SelectedItem;
            void Select(string key, string value)
            {
                var box = Choice(key);
                Assert(box.Items.Contains(value), "Available native choice " + key + " / " + value);
                box.SelectedItem = value;
            }
            const string quality = "FullQuality";
            Assert(Choice("Console").Items.Count == 4 && NativeGraphics.PresetFields.Count() == 24 &&
                NativeGraphics.PresetFields.All(f => FullRenderer.Graphics.ContainsValue(f.Substring(6)) || FullRenderer.NativeOnly(f)),
                "All four console presets and all F10 quality rows are available.");
            foreach (string name in new[] { "Series X", "PS5 Pro", "Series S", "PS5" })
            {
                Select("Console", name);
                string id = name.ToLowerInvariant().Replace(' ', '-');
                Assert(await shell.Flush() && merged(store.Load())["vint_profile"] == id &&
                    Current("Console") == name && s["Console"] == normal["Console"] &&
                    merged(s).Keys.All(k => !k.StartsWith("title.")),
                    "A native console resets every title choice separately from normal VINT: " + name);
            }
            Assert(Current(quality) == "Custom", "A console has individual levels, not one uniform quality.");
            Select("title.taa", "Reduced");
            Select("D_lod_scale", "1.5");
            foreach (var level in FullRenderer.QualityLevels)
            {
                string label = level == "title" ? "Game default" : char.ToUpperInvariant(level[0]) + level.Substring(1);
                Select(quality, label);
                Assert(await shell.Flush(), "Persist native quality " + label);
                var result = merged(store.Load());
                Assert(NativeGraphics.PresetFields.All(field => result[field] == NativeGraphics.PresetValue(field, level)) &&
                    FullRenderer.CurrentQuality(result) == level && Current(quality) == label,
                    "The exact F10 quality preset survives a round trip: " + label);
                Assert(result["title.taa"] == "reduced" && result["title.draw_distance"] == "1.5" &&
                    result["effect_heat_haze"] == "off" && result["texture_detail"] == "90" &&
                    result["vint_profile"] == "ps5" && result["fps_cap"] == "59.94" && Current("Console") == "PS5" &&
                    Preferences.Export(store.Load()).Serialize() == normal.Serialize(),
                    "Quality changes only F10 level rows, leaving other native settings and normal VINT alone.");
                if (level == "title")
                    Assert(Current("title.terrain") == "Game default" && Current("D_particle_quality") == "Game default",
                        "Game default is distinct from using the console on native and shared rows.");
                if (level == "low")
                    Assert(Current("D_directional_shadow_quality") == "Medium" && Current("title.terrain") == "Low",
                        "F10 Low selects the smaller Medium sun cascade maps.");
            }
            await Shot(shell, "native-presets", 1110, 768, 1, () =>
            {
                var heading = shell.ContentStack.Children.OfType<FrameworkElement>().Single(e => Equals(e.Tag, "Graphics profile"));
                shell.Scroll.ScrollToVerticalOffset(heading.TranslatePoint(new Point(), shell.ContentStack).Y - 6);
            });
            Select("D_reflection_quality", "Medium");
            Assert(Current(quality) == "Custom" && merged(s)["title.terrain"] == "ultra" &&
                merged(s)["title.reflections"] == "medium", "One shared edit makes the quality custom.");
            Select("D_reflection_quality", "Ultra");
            Assert(Current(quality) == "Ultra", "Undoing the change restores the quality label.");
            Select("title.terrain", "Game default");
            Assert(Current(quality) == "Custom" && merged(s)["title.terrain"] == "title",
                "A native edit can explicitly defer to the title.");
            Select("title.terrain", "Use profile");
            Assert(Current("title.terrain") == "Medium" && !merged(s).ContainsKey("title.terrain"),
                "Use profile restores PS5 terrain instead of pinning Game default.");
            Find<Button>(shell, "FullReapplyProfile").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert(Current("Console") == "PS5" && Current(quality) == "Custom" &&
                merged(s).Keys.All(k => !k.StartsWith("title.")) && merged(s)["present"] == "tearing" &&
                Preferences.Export(s).Serialize() == normal.Serialize(),
                "Reapplying the same profile clears custom title rows and leaves presentation and standard VINT alone.");
            shell.Search.Text = "All quality levels";
            await Task.Delay(160);
            Select(quality, "High");
            shell.Navigate(Section.FullRenderer);
            Assert(Current(quality) == "High" && Current("title.terrain") == "High", "The preset control works in search.");
        }

        static async Task VerifyNativePageReset()
        {
            var store = new Store(Path.Combine(scratch, "sync-reset", "package"));
            Directory.CreateDirectory(store.Bin);
            File.WriteAllText(store.Engine, "Offline fixture");
            var s = store.Load();
            s["FullRenderer"] = "On";
            s["Console"] = "Series S";
            s["D_motion_blur"] = "on";
            s["D_reflection_quality"] = "low";
            s["D_volumetrics_quality"] = "high";
            var shell = new Shell();
            await shell.LoadState(store, s, Radeon());
            async Task Reset(Section section)
            {
                shell.Navigate(section);
                var button = Tree(shell.ContentStack).OfType<Button>().Single(b => AutomationProperties.GetName(b) == "Reset page");
                button.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                Assert(shell.Shade.Visibility == Visibility.Visible, "Confirm before resetting " + section);
                shell.EndDialog(true);
                await Dispatcher.Yield(DispatcherPriority.Background);
                Assert(await shell.Flush(), "Persist full page reset " + section);
            }
            await Reset(Section.Picture);
            Assert(shell.DisplaySettings["D_motion_blur"] == "Profile" && store.Load()["D_motion_blur"] == "on",
                "Reset Picture removes a native detail override without changing normal motion blur.");
            await Reset(Section.World);
            var persisted = store.Load();
            var native = FullRenderer.NativeOptions(persisted, Radeon());
            Assert(shell.DisplaySettings["D_volumetrics_quality"] == "Profile" &&
                !native.ContainsKey("title.volumetrics_lighting") && !native.ContainsKey("title.volumetrics_raymarch") &&
                persisted["D_volumetrics_quality"] == "high",
                "Reset World restores both native fog controls without replacing the normal renderer's fog level.");
            Assert(shell.DisplaySettings["Console"] == "PS5 Pro" && shell.DisplaySettings["D_reflection_quality"] == "Profile" &&
                persisted["Console"] == "Series S" && persisted["D_reflection_quality"] == "low" && persisted["D_motion_blur"] == "on",
                "Reset World restores only the full renderer's profile and native graphics choices.");
        }

        static async Task VerifyFullRendererSync()
        {
            await VerifyNativePageReset();
            var store = new Store(Path.Combine(scratch, "sync", "package"));
            Directory.CreateDirectory(store.Bin);
            File.WriteAllText(store.Engine, "Offline fixture");
            var home = Directory.CreateDirectory(Path.Combine(store.Root, "native-data")).FullName;
            var ini = Path.Combine(home, "enginehook-settings.ini");
            var snapshot = Path.Combine(home, "vint-settings.json");
            var hw = Radeon();
            var s = store.Load();
            s["FullRenderer"] = "On";
            s["D_motion_blur"] = "on";
            s["DepthOfField"] = "Off";
            s["D_grass_lod"] = "1.5";
            var json = new JavaScriptSerializer();
            string Snapshot(Values values) => json.Serialize(FullRenderer.NativeOptions(values, hw));
            var original = Snapshot(s);
            File.WriteAllText(snapshot, original);
            const string saved = "defaults = 2\nconsole_profile = series-s\n" +
                "title.motion_blur = title\ntitle.particles = ultra\ntitle.reflections = ultra\ntitle.hair = high\n" +
                "effect_depth_of_field = on\neffect_heat_haze = on\nperf_overlay = full\nfps_cap = 59.94\n" +
                "present = vsync\ntexture_detail = 80\nfsr4_model = int8-lite\nframe_pacing = immediate\n" +
                "render_scale = 77\nfsr_sharpness = 70\noverlay_corner = left\ncustom_future = free\n";
            File.WriteAllText(ini, saved);
            var normal = Preferences.Export(s);
            var shell = new Shell();
            var bin = Directory.CreateDirectory(Path.Combine(store.Bin, "native")).FullName;
            File.WriteAllText(Path.Combine(bin, "vint-native.exe"), "Offline fixture");
            await shell.LoadState(store, s, hw);
            shell.Game = new Title(Path.Combine(store.Root, "example"), "offline.exe", "012345AB", "Fixture");
            shell.FullState = new FullRendererStatus { Type = "status", Ready = true, Message = "Prepared" };
            ComboBox Choice(string key) => Find<ComboBox>(shell, key);
            ToggleButton Switch(string key) => Find<ToggleButton>(shell, key);
            void Flip(string key)
            {
                var control = Switch(key);
                control.IsChecked = !control.IsChecked;
                control.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            }
            Values Merged(Values values) => FullRenderer.ReadNative(FullRenderer.MergeSettings(
                saved, original, FullRenderer.NativeOptions(values, hw)));
            shell.Navigate(Section.World);
            Assert((string)Choice("Console").SelectedItem == "Series S" && (string)Choice("D_particle_quality").SelectedItem == "Ultra" &&
                !Choice("D_rt_directional_shadows").Items.Contains("Ultra"), "F10 profile and supported Ultra rows appear on shared pages.");
            Assert(shell.DisplaySettings["FrameRate"] == "59.94" && shell.DisplaySettings["Overlay"] == "Expanded" &&
                shell.DisplaySettings["FgScheduler"] == "Immediate" && shell.DisplaySettings["D_motion_blur"] == "title" &&
                shell.DisplaySettings["UpscaleQuality"] == "Ultra Quality" && shell.DisplaySettings["D_upscaler_sharpening"] == "0.7",
                "F10 display, profile resets, overlay and sharpness project without rounding a missing scale.");
            await Shot(shell, "native-f10-world", 1110, 768, 1);
            shell.Navigate(Section.FullRenderer);
            await VerifyNativeGraphicsPage(shell);
            Assert(Find<TextBox>(shell, "FrameRateInput").Text == "59.94", "A fractional F10 cap survives display and navigation.");
            Assert(Switch("effect_heat_haze").IsChecked == true && Switch("DepthOfField").IsChecked == true &&
                (string)Choice("present").SelectedItem == "V-Sync" && (string)Choice("texture_detail").SelectedItem == "80%" &&
                (string)Choice("fsr4_model").SelectedItem == "INT8 Lite", "Shared and extra controls show actual native values.");
            Assert(Preferences.Export(s).Serialize() == normal.Serialize() && Slot.From(s, true).Settings["Console"] == "PS5 Pro" &&
                File.ReadAllText(ini) == saved && File.ReadAllText(snapshot) == original,
                "Browsing F10 settings changes neither normal preferences nor the launcher/native snapshot.");
            Flip("DepthOfField"); // original launcher choice is Off too
            Assert(await shell.Flush(), "Save explicit same-value edit.");
            var pending = store.Load();
            var after = Merged(pending);
            Assert(after["effect_depth_of_field"] == "off" && after["effect_heat_haze"] == "on" &&
                after["title.particles"] == "ultra" && after["title.hair"] == "high" && after["custom_future"] == "free" &&
                after["fps_cap"] == "59.94" && after["console_profile"] == "series-s" && after.Keys.All(k => !k.StartsWith("_edit.")),
                "A single launcher choice wins on restart without reverting the rest of the native settings.");
            Assert(Preferences.Export(pending).Serialize() == normal.Serialize() && pending["D_grass_lod"] == "1.5",
                "Hidden normal settings and ordinary profiles are unchanged.");
            foreach (string cap in new[] { "75", "auto" })
            {
                var view = FullRenderer.Project(pending, hw, saved.Replace("fps_cap = 59.94", "fps_cap = " + cap), original, out var raw);
                Assert(view["FrameRate"] == (cap == "auto" ? "F10 Auto" : cap) && raw["fps_cap"] == cap,
                    "Exact native caps stay distinct from launcher Auto and whole numbers.");
            }
            var later = FullRenderer.Project(pending, hw, saved, Snapshot(pending), out _);
            Assert(later["DepthOfField"] == "On", "After a successful write, the next F10 edit wins again.");
            shell.Search.Text = "Terrain";
            await Task.Delay(160);
            Assert(shell.Current == Section.Search && (string)Choice("title.terrain").SelectedItem == "Low",
                "Search finds a full renderer setting with its inherited level.");
            Choice("title.terrain").SelectedItem = "Ultra";
            shell.Navigate(Section.FullRenderer);
            Assert((string)Choice("title.terrain").SelectedItem == "Ultra", "Native search edits appear on the full page.");
            Flip("effect_heat_haze");
            Flip("effect_aim_vignette");
            Choice("present").SelectedItem = "VRR / tearing";
            Choice("texture_detail").SelectedItem = "90%";
            Choice("fsr4_model").SelectedItem = "INT8";
            Choice("title.hair").SelectedIndex = 0;
            Assert(await shell.Flush(), "Native controls persist before the next launcher startup.");
            await VerifyNextSnapshot(store.Load(), hw);
            Choice("title.terrain").SelectedIndex = 0;
            Assert((string)Choice("title.terrain").SelectedItem == "Low" && !Merged(s).ContainsKey("title.terrain"),
                "Use profile removes the terrain override and shows the active console default.");
            after = Merged(s);
            Assert(after["effect_heat_haze"] == "off" && after["present"] == "tearing" && after["texture_detail"] == "90" &&
                after["fsr4_model"] == "int8" && !after.ContainsKey("title.hair") && after["vint_profile"] == "series-s" &&
                after["title.reflections"] == "ultra", "Explicit native edits and profile reset keep the F10 console and sibling rows.");
            shell.Navigate(Section.World);
            Choice("D_reflection_quality").SelectedIndex = 0;
            Assert(!Merged(s).ContainsKey("title.reflections") && Merged(s)["title.particles"] == "ultra",
                "Auto removes an F10 override even when normal VINT already has Auto.");
            Choice("D_reflection_quality").SelectedItem = "Ultra";
            Assert(await shell.Flush() && Merged(store.Load())["title.reflections"] == "ultra" && s["D_reflection_quality"] == "Profile",
                "Extra levels survive restart without putting unsupported choices into the normal profile.");
            var profile = new Values(s) { ["D_reflection_quality"] = "low" };
            var regular = new Values(s);
            Slot.From(profile, true).Apply(regular, true);
            Assert(Merged(regular)["title.reflections"] == "low", "A later user profile supersedes a full-only Ultra selection.");
            shell.Navigate(Section.FullRenderer);
            Choice("Console").SelectedItem = "PS5 Pro";
            after = Merged(s);
            Assert(after["vint_profile"] == "ps5-pro" && !after.ContainsKey("title.particles") &&
                !after.ContainsKey("title.reflections") && after["effect_heat_haze"] == "off" &&
                ((string)Choice("D_particle_quality").SelectedItem).Contains("High") &&
                (string)Choice("title.terrain").SelectedItem == "Medium",
                "Choosing the original profile reapplies its preset and redraws the shared controls without resetting effects.");
            Choice("Console").SelectedItem = "Series X";
            Choice("Console").SelectedItem = "PS5 Pro";
            Assert(Merged(s)["vint_profile"] == "ps5-pro" && !Merged(s).ContainsKey("title.motion_blur") &&
                s["D_motion_blur"] == "on" && !Merged(s).ContainsKey("title.particles"),
                "Cycling native profiles replaces all title settings and leaves the normal motion blur preference intact.");
            await VerifyGraphicsPresets(shell, store, s, normal, Merged);
            Flip("FullRenderer");
            shell.Search.Text = "Terrain";
            await Task.Delay(160);
            Assert(!Tree(shell.ContentStack).OfType<Control>().Any(c => AutomationProperties.GetAutomationId(c) == "title.terrain"),
                "Native-only settings leave search when returning to the normal renderer.");
            shell.Navigate(Section.World);
            Assert(!Choice("D_reflection_quality").Items.Contains("Ultra") && shell.DisplaySettings == s &&
                Preferences.Export(s).Serialize() == normal.Serialize(), "Switching back restores the normal controls and export.");
            var slot = Slot.From(s, true);
            foreach (var preset in new Action<Values>[] { Preferences.IndoorQuality, Preferences.IndoorNative, values => Preferences.Recommend(values, hw) })
            {
                var copy = new Values(s);
                preset(copy);
                slot.Apply(copy, true);
                Assert(copy["FullRenderer"] == "Off" && Preferences.Export(copy).Serialize() == normal.Serialize(),
                    "A user profile round-trips independently of F10 and built-in presets.");
            }
            await shell.Flush();
        }
    }
}
