using System;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        // Enough of a PE header to pass the check. Nothing here is ever loaded.
        static byte[] InertPlugin(byte tag, ushort machine = 0x8664)
        {
            var data = new byte[2048];
            data[0] = (byte)'M'; data[1] = (byte)'Z'; data[0x3c] = 0x80;
            data[0x80] = (byte)'P'; data[0x81] = (byte)'E';
            BitConverter.GetBytes(machine).CopyTo(data, 0x84);
            data[0x97] = 0x20;
            data[2047] = tag;
            return data;
        }

        static string KeroseneZip(string name, byte tag, params string[] extra)
        {
            string path = Path.Combine(scratch, name);
            using var zip = ZipFile.Open(path, ZipArchiveMode.Create);
            void Put(string entry, byte[] data) { using var output = zip.CreateEntry(entry).Open(); output.Write(data, 0, data.Length); }
            Put("mods/Kerosene/themes/README.txt", Encoding.UTF8.GetBytes("themes " + tag));
            Put("mods/Kerosene/vehicles.txt", Encoding.UTF8.GetBytes("vehicles"));
            Put("mods/Kerosene.asi", InertPlugin(tag));
            foreach (var entry in extra) Put(entry, InertPlugin(9));
            return path;
        }

        static async Task VerifyMods()
        {
            bool running = false;
            Mods.GameRunning = () => running;
            var store = new Store(Path.Combine(scratch, "mods-ui", "package"));
            string plugins = Path.Combine(store.Bin, "plugins"), scripts = Path.Combine(store.Bin, "scripts");
            string source = Path.Combine(scratch, "downloads");
            foreach (string folder in new[] { plugins, scripts, source, Path.Combine(plugins, ".disabled"), Path.Combine(scripts, "lib") })
                Directory.CreateDirectory(folder);
            File.WriteAllText(store.Engine, "Synthetic placeholder");
            string Asi(string name, byte tag, ushort machine = 0x8664)
            {
                string path = Path.Combine(source, name);
                File.WriteAllBytes(path, InertPlugin(tag, machine));
                return path;
            }
            string Script(string name, string text)
            {
                string path = Path.Combine(source, name);
                File.WriteAllText(path, text);
                return path;
            }
            var settings = store.Load();
            var shell = new Shell();
            await shell.LoadState(store, settings, Radeon());
            shell.Game = new Title(@"D:\Games\Sample", @"D:\Games\Sample\Sample.exe", "012345AB", "Coastal Drive");
            void Click(ButtonBase target) => target.RaiseEvent(new RoutedEventArgs(ButtonBase.ClickEvent));
            bool Flip(string id)
            {
                var toggle = Find<ToggleButton>(shell, id);
                toggle.IsChecked = toggle.IsChecked != true;
                Click(toggle);
                return toggle.IsChecked == true;
            }

            shell.Navigate(Section.Mods);
            await Shot(shell, "mods-empty", 1110, 768, 1);
            Assert(Tree(shell.ContentStack).OfType<ToggleButton>().Select(x => AutomationProperties.GetAutomationId(x)).SequenceEqual(new[] { "ModMenu", "FullRendererCustomMods", "ViseMenu", "Kerosene", "DirectDataMods" })
                && Find<ToggleButton>(shell, "DirectDataMods").IsEnabled && Find<ToggleButton>(shell, "DirectDataMods").IsChecked == false
                && Find<ToggleButton>(shell, "FullRendererCustomMods").IsChecked == false
                && Find<ToggleButton>(shell, "Kerosene").IsChecked == false
                && Find<ToggleButton>(shell, "ViseMenu").IsChecked == true, "Custom plugins and Kerosene start off. The VISE menu starts on.");

            Assert(Flip("FullRendererCustomMods") && await shell.Flush() && store.Load()["FullRendererCustomMods"] == "On"
                && !Preferences.Export(store.Load()).ContainsKey("FullRendererCustomMods") && !Flip("FullRendererCustomMods"),
                "Custom EngineHook plugins require a local opt-in.");
            foreach (string name in new[] { "vise-luau.asi", "vise-menu.asi", "vise-vfs.asi", "B Handling.asi" })
                File.WriteAllBytes(Path.Combine(plugins, name), InertPlugin(1));
            File.WriteAllBytes(Path.Combine(plugins, ".disabled", "A Camera.asi"), InertPlugin(1));
            File.WriteAllText(Path.Combine(scripts, "nofilter.luau"), "-- No Filter");
            File.WriteAllText(Path.Combine(scripts, "old.luau.off"), "-- old");
            File.WriteAllText(Path.Combine(scripts, "lib", "helper.luau"), "-- library");
            var mods = new Mods(store.Root);
            Assert(mods.List(true).Select(m => m.File + m.Enabled).SequenceEqual(new[] { "A Camera.asiFalse", "B Handling.asiTrue" })
                && mods.List(false).Select(m => m.File + m.Enabled).SequenceEqual(new[] { "nofilter.luauTrue", "old.luauFalse" }),
                "List user mods in load order, without VISE's own parts or libraries.");

            shell.RefreshMods();
            Assert(Flip("Mod:nofilter.luau") == false && File.Exists(Path.Combine(scripts, ".disabled", "nofilter.luau"))
                && !File.Exists(Path.Combine(scripts, "nofilter.luau")), "Off keeps the script.");
            Assert(Flip("Mod:nofilter.luau") && File.ReadAllText(Path.Combine(scripts, "nofilter.luau")) == "-- No Filter", "On restores the same script.");
            Assert(Flip("Mod:old.luau") && File.Exists(Path.Combine(scripts, "old.luau")), "Switch on a script renamed to .off.");
            Assert(!Flip("ViseMenu") && mods.State(Mods.ViseMenu) == false && Flip("ViseMenu") && mods.State(Mods.ViseMenu) == true, "VISE menu switch");
            running = true;
            Assert(Flip("Mod:B Handling.asi") && File.Exists(Path.Combine(plugins, "B Handling.asi")), "Plugins stay put while the game runs.");
            Assert(!Flip("Mod:old.luau") && Flip("Mod:old.luau"), "Scripts can switch while the game runs.");
            running = false;
            File.WriteAllBytes(Path.Combine(plugins, ".disabled", "B Handling.asi"), InertPlugin(2));
            Fails<IOException>(() => mods.SetEnabled("B Handling.asi", false), "two copies");
            Assert(File.ReadAllBytes(Path.Combine(plugins, "B Handling.asi"))[2047] == 1
                && File.ReadAllBytes(Path.Combine(plugins, ".disabled", "B Handling.asi"))[2047] == 2, "Neither copy is overwritten.");
            File.Delete(Path.Combine(plugins, ".disabled", "B Handling.asi"));
            Assert(Flip("ModMenu") && await shell.Flush() && store.Load()["ModMenu"] == "On", "Loader switch persists.");

            Fails<InvalidDataException>(() => Mods.Check(Asi("x86.asi", 1, 0x14c)), "32-bit plugin");
            Fails<InvalidDataException>(() => Mods.Check(Script("text.asi", "not a plugin")), "text renamed to asi");
            Fails<InvalidDataException>(() => Mods.Check(Asi("binary.luau", 1)), "binary script");
            Fails<InvalidDataException>(() => Mods.Check(Asi("VISE-Menu.asi", 1)), "VISE's own plugin");
            Fails<InvalidDataException>(() => Mods.Check(Asi("Kerosene.asi", 1)), "Kerosene without data");
            string duplicate = Asi("Duplicate.asi", 1);
            Fails<InvalidDataException>(() => Mods.Check(duplicate, duplicate), "duplicate destination");
            using (var input = File.OpenRead(duplicate))
            {
                long total = 256L << 20;
                Fails<InvalidDataException>(() => Mods.ReadSelected(input, ref total), "VISE selection limit");
            }
            Directory.CreateDirectory(Path.Combine(scripts, "Blocked.luau"));
            var batch = Mods.Check(Script("First.luau", "-- one"), Script("Blocked.luau", "-- two"));
            Fails<IOException>(() => mods.Add(batch), "blocked script in a batch");
            Assert(!mods.Installed("First.luau"), "A failed batch rolls back the first script.");

            var adding = shell.AddMods(new[] { Asi("Traffic.asi", 1) });
            Assert(!adding.IsCompleted && !File.Exists(Path.Combine(plugins, "Traffic.asi")) && shell.Description.Text.Contains("full Windows access"),
                "A native plugin waits for the warning.");
            await Shot(shell, "mods-warning", 1110, 768, 1);
            shell.EndDialog(false);
            await adding;
            Assert(!mods.Installed("Traffic.asi"), "Cancel adds nothing.");
            adding = shell.AddMods(new[] { Asi("Traffic.asi", 1) });
            Asi("Traffic.asi", 9);
            shell.EndDialog(true);
            await adding;
            Assert(mods.State("Traffic.asi") == true && File.ReadAllBytes(Path.Combine(plugins, "Traffic.asi"))[2047] == 1,
                "Only the plugin checked before the trust prompt is installed.");
            Flip("Mod:Traffic.asi");
            mods.Add(Mods.Check(Asi("Traffic.asi", 2)));
            string saved = Directory.GetFiles(Path.Combine(store.Root, "backups", "mods"), "Traffic.asi", SearchOption.AllDirectories).Single();
            Assert(mods.State("Traffic.asi") == false && File.ReadAllBytes(Path.Combine(plugins, ".disabled", "Traffic.asi"))[2047] == 2
                && File.ReadAllBytes(saved)[2047] == 1, "An update keeps the switch and saves the old version.");
            await shell.AddMods(new[] { Script("Freecam.luau", "-- camera") });
            Assert(mods.List(false).Any(m => m.File == "Freecam.luau" && m.Enabled), "Scripts need no native warning.");

            // tools/test-vise.ps1 installs the real bundled copy.
            shell.Navigate(Section.Mods);
            Assert(!Flip("Kerosene"), "Kerosene is on only once it is installed.");
            for (int i = 0; shell.Busy && i < 100; i++) await Task.Delay(20);
            Assert(!shell.Busy && mods.State(Mods.Kerosene) == null && !Directory.Exists(Path.Combine(plugins, "Kerosene")), "A missing bundle installs nothing.");
            shell.HideNotice();

            Fails<InvalidDataException>(() => mods.AddKerosene(KeroseneZip("escape.zip", 1, "mods/Kerosene/../../../evil.txt")), "ZIP path escape");
            Assert(mods.State(Mods.Kerosene) == null && !Directory.Exists(Path.Combine(plugins, "Kerosene")), "A bad ZIP writes nothing.");
            mods.AddKerosene(KeroseneZip("kerosene.zip", 1, "mods/ViceHook.dll", "xinput1_4.dll", "mods/Kerosene/updater.exe"));
            Assert(mods.State(Mods.Kerosene) == true && File.Exists(Path.Combine(plugins, "Kerosene", "themes", "README.txt"))
                && !Directory.GetFiles(store.Bin, "*", SearchOption.AllDirectories).Any(f => f.EndsWith("ViceHook.dll") || f.EndsWith("xinput1_4.dll") || f.EndsWith(".exe") && f != store.Engine),
                "Only Kerosene's plugin and data are copied.");
            string kerosene = Path.Combine(plugins, "Kerosene", "settings.ini");
            Assert(File.ReadAllText(kerosene).Contains("update_check=0") && File.ReadAllText(kerosene).Contains("noclip_key=none"), "First install settings");
            File.WriteAllText(kerosene, "personal");
            shell.Navigate(Section.Mods);
            Assert(!Flip("Kerosene") && mods.State(Mods.Kerosene) == false, "Kerosene off");
            mods.AddKerosene(KeroseneZip("kerosene-2.zip", 2));
            Assert(mods.State(Mods.Kerosene) == false && File.ReadAllText(kerosene) == "personal"
                && File.ReadAllText(Path.Combine(plugins, "Kerosene", "themes", "README.txt")) == "themes 2", "Update keeps settings and the switch.");
            using (File.Open(Path.Combine(plugins, ".disabled", "Kerosene.asi"), FileMode.Open, FileAccess.Read, FileShare.Read))
                Fails<IOException>(() => mods.AddKerosene(KeroseneZip("kerosene-3.zip", 3)), "locked plugin");
            Assert(File.ReadAllText(Path.Combine(plugins, "Kerosene", "themes", "README.txt")) == "themes 2"
                && File.ReadAllBytes(Path.Combine(plugins, ".disabled", "Kerosene.asi"))[2047] == 2, "A failed update restores every file.");
            shell.HideNotice();
            await Task.Delay(400);
            mods.SetEnabled(Mods.Kerosene, true);
            shell.Navigate(Section.Mods);
            await Shot(shell, "mods", 1110, 768, 2);
            Assert(((ScrollViewer)shell.Nav.Parent).ScrollableHeight == 0, "All ten tabs fit at the default size.");
            shell.Scroll.ScrollToBottom();
            await Shot(shell, "mods-end", 1110, 768, 2);
            await Shot(shell, "mods-small", 700, 520, 1.5);
            shell.Close();
        }
    }
}
