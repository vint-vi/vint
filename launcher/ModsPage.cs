using System;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using Microsoft.Win32;

namespace Vint.Launcher
{
    internal partial class Shell
    {
        Mods ModFiles => new Mods(Files.Root);
        string modStamp;

        string ModStamp()
        {
            var mods = ModFiles;
            return Settings["ModMenu"] + Settings["FullRendererCustomMods"] + Settings["FullRenderer"] + Settings["Mods"] + mods.State(Mods.Kerosene) + mods.State(Mods.ViseMenu) +
                string.Join("|", mods.List(true).Concat(mods.List(false)).Select(m => m.File + m.Enabled + m.Bytes));
        }

        // Pick up files changed in Explorer while the launcher was in the background.
        internal void RefreshMods()
        {
            if (Current != Section.Mods || Busy || Settings == null || answer != null) return;
            try { if (ModStamp() != modStamp) Draw(true); }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException) { Notify(e.Message, true); }
        }

        void ModsPage()
        {
            try
            {
                modStamp = ModStamp();
                var mods = ModFiles;
                Loaders(mods);
                ModList(mods, true);
                ModList(mods, false);
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException) { Notify(e.Message, true); }
            Heading("Other mod files");
            Line();
            OptionSwitch("Mods", "Mods folder loader", @"VINT's own loader for .dll and .asi files in the mods folder. It works without VISE. Install each plugin in one place only.");
            Row("File overrides", @"VISE replaces game files with the ones in bin\mods.",
                ButtonFor("Open folder", () => Open("mods"), icon:"Open", trail:true));
        }

        ToggleButton ModSwitch(string id, string label, bool on, Func<bool,bool> change)
        {
            var toggle = new ToggleButton { Style = StyleOf("Switch"), IsChecked = on };
            AutomationProperties.SetName(toggle, label);
            AutomationProperties.SetAutomationId(toggle, id);
            toggle.Click += (_, _) => { if (!change(toggle.IsChecked == true)) toggle.IsChecked = toggle.IsChecked != true; };
            return toggle;
        }

        TextBlock OptionSwitch(string key, string label, string help, Action changed = null) =>
            Row(label, help, ModSwitch(key, label, Settings[key] == "On", on =>
            {
                Edit(Option.ByKey[key], on ? "On" : "Off");
                changed?.Invoke();
                modStamp = ModStamp();
                return true;
            }));

        bool SwitchMod(string file, bool on)
        {
            try
            {
                ModFiles.SetEnabled(file, on);
                modStamp = ModStamp();
                HideNotice();
                return true;
            }
            catch (Exception e) { Notify(e.Message, true); return false; }
        }

        void Loaders(Mods mods)
        {
            Heading("Loader and menus", first: true);
            Line();
            string LoaderHelp() => Settings["ModMenu"] == "On" ? Settings["FullRenderer"] == "On"
                ? "Use the bundled menus, or opt in to custom VISE files below. Loose files need the normal renderer."
                : "Loads the plugins and scripts below the next time you play."
                : "Off. No menus, plugins or scripts load until you turn this on.";
            TextBlock help = null;
            help = OptionSwitch("ModMenu", "VISE loader", LoaderHelp(), () => help.Text = LoaderHelp());

            OptionSwitch("FullRendererCustomMods", "Custom VISE plugins and scripts",
                "Full renderer only. Run enabled ASI plugins and Luau scripts on the next Play with VISE. Use trusted code only. Plugins may conflict or stop the game.");

            bool? menu = mods.State(Mods.ViseMenu);
            if (menu == null) Row("VISE menu", "Insert opens it in game. You can turn it off here once VISE has loaded for the first time.", LabelText("On with VISE", 14, "Muted"));
            else Row("VISE menu", "Insert opens it in game. Your plugins and scripts still load with it off.",
                ModSwitch("ViseMenu", "VISE menu", menu == true, on => SwitchMod(Mods.ViseMenu, on)));

            var kerosene = mods.State(Mods.Kerosene);
            var controls = new StackPanel { Orientation = Orientation.Horizontal };
            var add = ButtonFor("Add ZIP", AddKerosene, "TextButton");
            AutomationProperties.SetAutomationId(add, "KeroseneAdd");
            add.IsEnabled = Settings["FullRenderer"] != "On";
            add.ToolTip = add.IsEnabled ? "Install another Kerosene version from its release ZIP."
                : "The full renderer supports the bundled Kerosene version only.";
            add.Margin = new Thickness(0,0,14,0);
            controls.Children.Add(add);
            controls.Children.Add(ModSwitch("Kerosene", "Kerosene menu", kerosene == true, on =>
            {
                if (ModFiles.State(Mods.Kerosene) != null) return SwitchMod(Mods.Kerosene, on);
                AddBundledKerosene();
                return false; // The page is drawn again once it is installed.
            }));
            Row("Kerosene menu", "F7 opens it in game. It needs the VISE loader. Close one menu before you open the other.", controls);
        }

        void ModList(Mods mods, bool native)
        {
            string folder = native ? "plugins" : "scripts";
            var add = ButtonFor(native ? "Add plugin" : "Add script", () => AddMods(native));
            AutomationProperties.SetAutomationId(add, native ? "AddPlugin" : "AddScript");
            var open = ButtonFor("Open folder", () => Open(folder), "TextButton", "Open", true);
            open.Margin = new Thickness(0,0,10,0);
            Heading(native ? "Plugins" : "Scripts");
            Line();
            var controls = new StackPanel { Orientation = Orientation.Horizontal };
            controls.Children.Add(open);
            controls.Children.Add(add);
            Row(native ? "ASI plugins" : "Luau scripts", native
                ? "Native code that runs with your full Windows access. Only add plugins you trust. VISE starts them in this order."
                : FullSelected ? "Enable custom VISE plugins and scripts above. Changes apply on the next Play."
                : "VISE reloads a script when you switch or edit it, even in game.", controls);
            foreach (var mod in mods.List(native))
            {
                string size = mod.Bytes >= 1 << 20 ? (mod.Bytes / 1048576.0).ToString("0.0") + " MB" : Math.Max(1, mod.Bytes / 1024) + " KB";
                bool bundled = string.Equals(mod.File, "nofilter.luau", StringComparison.OrdinalIgnoreCase);
                string name = bundled ? "No Filter" : mod.Name;
                string detail = bundled ? "Included with VINT. Removes the vignette and the colour tint." : mod.File + "  ·  " + size;
                Row(name, detail, ModSwitch("Mod:" + mod.File, name, mod.Enabled, on => SwitchMod(mod.File, on)));
            }
        }

        async void AddMods(bool native)
        {
            if (Busy) return;
            try
            {
                string pattern = native ? "*.asi" : "*.luau";
                string[] paths;
                if (usingPad)
                {
                    var picked = await ChooseFolder(native ? "Add a plugin" : "Add a script", Files.Root, true, pattern, "Add");
                    paths = picked == null ? new string[0] : new[] { picked };
                }
                else
                {
                    var dialog = new OpenFileDialog { Filter = (native ? "ASI plugins" : "Luau scripts") + " (" + pattern + ")|" + pattern,
                        CheckFileExists = true, Multiselect = true };
                    paths = dialog.ShowDialog(this) == true ? dialog.FileNames : new string[0];
                }
                await AddMods(paths);
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        internal async System.Threading.Tasks.Task AddMods(string[] paths)
        {
            if (paths.Length == 0) return;
            var mods = ModFiles;
            // Check everything before the first question, so one bad file changes nothing.
            var names = paths.Select(Mods.Check).ToArray();
            string list = string.Join(", ", names);
            if (names.Any(n => n.EndsWith(".asi", StringComparison.OrdinalIgnoreCase)) && !await TrustNative(list)) return;
            var present = names.Where(mods.Installed).ToArray();
            if (present.Length > 0 && !await Ask("Replace " + string.Join(", ", present) + "?",
                @"The current version moves to backups\mods in the VINT folder.", "Replace")) return;
            foreach (string path in paths) mods.Add(path);
            Draw(true);
            Notify((names.Length == 1 ? "Added " + list : "Added " + names.Length + " mods") +
                (Settings["ModMenu"] == "On" ? "." : ". Turn on the VISE loader to use " + (names.Length == 1 ? "it." : "them.")));
        }

        System.Threading.Tasks.Task<bool> TrustNative(string name) => Ask("Do you trust " + name + "?",
            "This is native code. In game it runs with your full Windows access, so it can read, change or delete your files and use the internet. " +
            "VINT cannot check what it does. Only add it if you trust where it came from.", "I trust it");

        async void AddKerosene()
        {
            if (Busy) return;
            try
            {
                string path;
                if (usingPad) path = await ChooseFolder("Add Kerosene", Files.Root, true, "*.zip", "Add");
                else
                {
                    var dialog = new OpenFileDialog { Filter = "Kerosene release (*.zip)|*.zip", CheckFileExists = true };
                    path = dialog.ShowDialog(this) == true ? dialog.FileName : null;
                }
                if (path != null) await AddKerosene(path);
            }
            catch (Exception e) { Notify(e.Message, true); }
        }

        internal async System.Threading.Tasks.Task AddKerosene(string path)
        {
            if (!await TrustNative(Path.GetFileName(path))) return;
            var mods = ModFiles;
            await InstallKerosene(() => System.Threading.Tasks.Task.Run(() => mods.AddKerosene(path)));
        }

        async void AddBundledKerosene()
        {
            if (Busy) return;
            var mods = ModFiles;
            string root = Files.Root;
            try { await InstallKerosene(() => System.Threading.Tasks.Task.Run(() => mods.AddKerosene(new MemoryStream(Vise.Kerosene(root), false)))); }
            catch (Exception e) { Notify(e.Message, true); }
        }

        async System.Threading.Tasks.Task InstallKerosene(Func<System.Threading.Tasks.Task> install)
        {
            SetBusy(true);
            Status.Text = "Adding Kerosene";
            try { await install(); }
            finally { SetBusy(false); Status.Text = "Settings loaded"; }
            Draw(true);
            Notify("Added Kerosene." + (Settings["ModMenu"] == "On" ? "" : " Turn on the VISE loader to use it."));
        }
    }
}
