using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;

namespace Vint.Launcher
{
    internal sealed class Mod
    {
        internal string File;
        internal bool Enabled;
        internal long Bytes;
        internal string Name => Path.GetFileNameWithoutExtension(File);
        internal bool Native => File.EndsWith(".asi", StringComparison.OrdinalIgnoreCase);
    }

    // The files VISE loads: native plugins in bin\plugins and Luau scripts in bin\scripts.
    // VISE skips .disabled in both, and its own menu uses the same folder for scripts.
    // Nothing here deletes a mod. Off moves the file, and a replaced file goes to backups\mods.
    internal sealed class Mods
    {
        internal const string Kerosene = "Kerosene.asi", ViseMenu = "vise-menu.asi", NoFilter = "nofilter.luau";
        const string Disabled = ".disabled";
        const long MaxFile = 128L << 20, MaxArchive = 256L << 20;
        static readonly string[] BuiltIn = { "vise-luau.asi", ViseMenu, "vise-mnk.asi", "vise-textures.asi", "vise-vfs.asi" };
        // A Kerosene ZIP can bring its own loader. VINT already has one.
        static readonly string[] Code = { ".asi", ".dll", ".exe", ".bat", ".cmd", ".ps1", ".vbs", ".js", ".lnk", ".com", ".scr", ".msi" };

        readonly string root, bin;

        internal Mods(string root)
        {
            this.root = Path.GetFullPath(root);
            bin = Path.Combine(this.root, "bin");
        }

        // Replaced by the offline tests, which must not depend on what the PC is running.
        internal static Func<bool> GameRunning = () =>
        {
            var found = Process.GetProcessesByName("vint").Concat(Process.GetProcessesByName("vint-native")).ToArray();
            foreach (var process in found) process.Dispose();
            return found.Length != 0;
        };

        static string FolderOf(string file) => file.EndsWith(".asi", StringComparison.OrdinalIgnoreCase) ? "plugins" : "scripts";
        static bool Same(string a, string b) => string.Equals(a, b, StringComparison.OrdinalIgnoreCase);

        string Active(string file) => Vise.Target(bin, FolderOf(file) + "/" + file);
        string Inactive(string file) => Vise.Target(bin, FolderOf(file) + "/" + Disabled + "/" + file);
        // The older way to switch No Filter off, still described in the README.
        string Renamed(string file) => Vise.Target(bin, FolderOf(file) + "/" + file + ".off");

        // VISE starts plugins in name order, so the page lists them the same way.
        internal List<Mod> List(bool native)
        {
            string folder = Path.Combine(bin, native ? "plugins" : "scripts"), extension = native ? ".asi" : ".luau";
            var found = new Dictionary<string,Mod>(StringComparer.OrdinalIgnoreCase);
            void Scan(string directory, string suffix, bool enabled)
            {
                if (!Directory.Exists(directory)) return;
                foreach (var info in new DirectoryInfo(directory).EnumerateFiles())
                {
                    if (!info.Name.EndsWith(extension + suffix, StringComparison.OrdinalIgnoreCase)) continue;
                    string name = info.Name.Substring(0, info.Name.Length - suffix.Length);
                    if (found.ContainsKey(name) || Same(name, Kerosene) || BuiltIn.Any(x => Same(x, name))) continue;
                    found.Add(name, new Mod { File = name, Enabled = enabled, Bytes = info.Length });
                }
            }
            Scan(folder, "", true);
            Scan(Path.Combine(folder, Disabled), "", false);
            if (!native) Scan(folder, ".off", false);
            return found.Values.OrderBy(x => x.File, StringComparer.OrdinalIgnoreCase).ToList();
        }

        // null: not installed.
        internal bool? State(string file) => File.Exists(Active(file)) ? true : File.Exists(Inactive(file)) ? false : (bool?)null;

        internal void SetEnabled(string file, bool enabled)
        {
            Guard(file);
            string active = Active(file), inactive = Inactive(file);
            string source = !enabled ? active : File.Exists(inactive) || FolderOf(file) == "plugins" ? inactive : Renamed(file);
            string target = enabled ? active : inactive;
            if (!File.Exists(source))
            {
                if (File.Exists(target)) return;
                throw new FileNotFoundException(file + " is no longer in the mod folder.");
            }
            if (File.Exists(target))
                throw new IOException("There are two copies of " + file + ". Remove one from bin\\" + FolderOf(file) + " or its .disabled folder.");
            Directory.CreateDirectory(Path.GetDirectoryName(target));
            File.Move(source, target);
        }

        // VISE reloads scripts while the game runs. A native plugin only starts and stops with it.
        void Guard(string file)
        {
            Paths.CheckOutput(bin);
            if (Directory.Exists(bin) && File.GetAttributes(bin).HasFlag(FileAttributes.ReparsePoint))
                throw new IOException("Mods cannot be changed through a linked bin folder.");
            if (FolderOf(file) == "plugins" && GameRunning())
                throw new InvalidOperationException("Close the game before changing plugins.");
        }

        internal bool Installed(string file) => File.Exists(Active(file)) || File.Exists(Inactive(file)) ||
            FolderOf(file) == "scripts" && File.Exists(Renamed(file));

        // Returns the file name after checking that VISE could load it.
        internal static string Check(string path)
        {
            string file = Path.GetFileName(path);
            var info = new FileInfo(path);
            if (!info.Exists) throw new FileNotFoundException("Cannot find " + file + ".");
            if (info.Length == 0 || info.Length > MaxFile) throw new InvalidDataException(file + " is empty or too large.");
            if (file.EndsWith(".luau", StringComparison.OrdinalIgnoreCase))
            {
                if (File.ReadAllBytes(path).Contains((byte)0)) throw new InvalidDataException(file + " is not a text script.");
                return file;
            }
            if (!file.EndsWith(".asi", StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("Choose an .asi or .luau file.");
            if (BuiltIn.Any(x => Same(x, file))) throw new InvalidDataException(file + " is part of VISE. VINT installs its own tested copy.");
            CheckPlugin(File.ReadAllBytes(path), file);
            return file;
        }

        static void CheckPlugin(byte[] data, string file)
        {
            bool valid = data.Length > 0x40 && data[0] == 'M' && data[1] == 'Z';
            int header = valid ? BitConverter.ToInt32(data, 0x3c) : 0;
            valid = valid && header > 0 && header < data.Length - 24 && BitConverter.ToUInt32(data, header) == 0x4550
                && BitConverter.ToUInt16(data, header + 4) == 0x8664 && (BitConverter.ToUInt16(data, header + 22) & 0x2000) != 0;
            if (!valid) throw new InvalidDataException(file + " is not a 64-bit Windows plugin.");
        }

        // A mod that is already here keeps its on or off state.
        internal string Add(string path)
        {
            string file = Check(path);
            if (Same(file, Kerosene)) throw new InvalidDataException("Kerosene needs its data folder too. Add its ZIP with the Kerosene menu option.");
            Guard(file);
            string target = File.Exists(Active(file)) ? Active(file) : File.Exists(Inactive(file)) ? Inactive(file)
                : FolderOf(file) == "scripts" && File.Exists(Renamed(file)) ? Renamed(file) : Active(file);
            Write(new List<(string, byte[])> { (target, File.ReadAllBytes(path)) });
            return file;
        }

        // A file from VINT's own verified bundle. Never replaces one that is here.
        internal void AddBundled(string file, byte[] data, bool enabled)
        {
            Guard(file);
            if (Installed(file)) { SetEnabled(file, enabled); return; }
            Write(new List<(string, byte[])> { (enabled ? Active(file) : Inactive(file), data) });
        }

        internal void AddKerosene(string archive)
        {
            using var file = File.OpenRead(archive);
            AddKerosene(file);
        }

        internal void AddKerosene(Stream archive)
        {
            Guard(Kerosene);
            var files = new List<(string Path, byte[] Data)>();
            using (var zip = new ZipArchive(archive, ZipArchiveMode.Read))
            {
                var plugins = zip.Entries.Where(e => Same(e.Name, Kerosene)).ToArray();
                if (plugins.Length != 1) throw new InvalidDataException("This ZIP has no Kerosene.asi. Choose a Kerosene release ZIP.");
                string prefix = plugins[0].FullName.Substring(0, plugins[0].FullName.Length - Kerosene.Length);
                long total = 0;
                byte[] Read(ZipArchiveEntry entry)
                {
                    // The declared size is only a claim. Count what comes out.
                    using var input = entry.Open();
                    using var output = new MemoryStream();
                    var buffer = new byte[81920];
                    for (int n; (n = input.Read(buffer, 0, buffer.Length)) > 0; output.Write(buffer, 0, n))
                        if ((total += n) > MaxArchive) throw new InvalidDataException("This ZIP is too large for a Kerosene release.");
                    return output.ToArray();
                }
                string data = prefix + "Kerosene/";
                foreach (var entry in zip.Entries)
                {
                    if (entry.Name.Length == 0 || !entry.FullName.StartsWith(data, StringComparison.OrdinalIgnoreCase)
                        || Code.Contains(Path.GetExtension(entry.Name).ToLowerInvariant())) continue;
                    files.Add((Vise.Target(bin, "plugins/Kerosene/" + entry.FullName.Substring(data.Length)), Read(entry)));
                }
                if (files.Count == 0) throw new InvalidDataException("This ZIP is missing Kerosene's data folder.");
                byte[] plugin = Read(plugins[0]);
                CheckPlugin(plugin, Kerosene);
                files.Add((State(Kerosene) == false ? Inactive(Kerosene) : Active(Kerosene), plugin));
            }
            // Its automatic shortcuts overlap VINT's F6, F9 and F10. Only a first install sets this.
            string settings = Vise.Target(bin, "plugins/Kerosene/settings.ini");
            if (File.Exists(settings)) files.RemoveAll(f => Same(f.Path, settings));
            else if (!files.Any(f => Same(f.Path, settings))) files.Insert(0, (settings, KeroseneDefaults()));
            Write(files);
        }

        // VISE already uses RB + Left. Use a distinct menu chord
        // and leave an existing settings.ini in the player's hands.
        internal static byte[] KeroseneDefaults(string menuKey = "auto") =>
            Encoding.UTF8.GetBytes("; First install by VINT. Extra shortcuts are off to avoid conflicts with VINT.\r\n" +
                "menu_key=" + menuKey + "\r\nmenu_pad=LB+Down\r\nupdate_check=0\r\n" + string.Concat(("clean ghost noclip first_person waypoint undo_teleport " +
                "auto_drive vehicle_jump restore_character spooner").Split(' ').Select(k => k + "_key=none\r\n")));

        // All or nothing: a failure puts every earlier file back. The last file activates the mod.
        void Write(List<(string Path, byte[] Data)> files)
        {
            string backups = Path.Combine(root, "backups", "mods", DateTime.Now.ToString("yyyyMMdd-HHmmss-fff"));
            Paths.CheckOutput(backups);
            var undo = new Stack<Action>();
            try
            {
                foreach (var (path, data) in files)
                {
                    if (Directory.Exists(path)) throw new IOException("A folder is in the way of " + path + ".");
                    if (File.Exists(path))
                    {
                        if (File.ReadAllBytes(path).SequenceEqual(data)) continue;
                        string saved = Path.Combine(backups, path.Substring(bin.Length + 1));
                        Directory.CreateDirectory(Path.GetDirectoryName(saved));
                        File.Move(path, saved);
                        undo.Push(() => File.Move(saved, path));
                    }
                    Directory.CreateDirectory(Path.GetDirectoryName(path));
                    using var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                    undo.Push(() => File.Delete(path));
                    output.Write(data, 0, data.Length);
                }
            }
            catch
            {
                foreach (var step in undo)
                {
                    try { step(); }
                    catch (IOException) { }
                    catch (UnauthorizedAccessException) { }
                }
                throw;
            }
        }
    }
}
