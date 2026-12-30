using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Vint.Launcher
{
    public static partial class Vise
    {
        const string NativeIni = "[vise]\ntick_hz = 60\ngame_tick = frame\nenable_plugin_watch = false\n" +
            "enable_luau_watch = false\nupdate_reminder = false\n";

        // The regular install supplies the switches only. Each selection has
        // its own plugin directory so switching never moves or removes files.
        internal static string PrepareNative(string root, string home) =>
            PrepareNativeSelection(root, home, false);

        internal static string PrepareNativeSelection(string root, string home, bool custom)
        {
            FullRenderer.Plain(Path.Combine(root, "bin"));
            var mods = new Mods(root);
            bool menu = mods.State(Mods.ViseMenu) != false, kerosene = mods.State(Mods.Kerosene) == true;
            if (!menu && !kerosene && !custom) return "off";
            string mode = kerosene ? menu ? "both" : "kerosene" : "menu";
            FullRenderer.Plain(Path.Combine(root, Bundle));
            var pending = NativeBundle(root, menu, kerosene);
            string selection = custom ? AddNativeSelection(root, mods, pending) : null;
            if (selection != null) mode = selection;
            else if (!menu && !kerosene) return "off";
            string folder = Path.GetFullPath(Path.Combine(home, "vise", mode));
            FullRenderer.Plain(folder);
            Paths.CheckOutput(folder);
            if (kerosene)
            {
                using var installed = OpenNativeFile(Path.Combine(root, "bin", "plugins", Mods.Kerosene));
                if (!Matches(installed, pending["plugins/Kerosene.asi"]))
                    throw new InvalidDataException("Full renderer needs the Kerosene version bundled with VINT. " +
                        "Disable the custom copy or install the bundled version in Mods.");
            }

            // Validate the entire active tree before filling any gaps. Preserve
            // settings and saves created by the plugins, including on repair.
            if (Directory.Exists(folder)) CheckNativeTree(new DirectoryInfo(folder), "", pending, menu, kerosene, selection != null);
            foreach (var file in pending.OrderBy(p => p.Key == "vise_core.dll"))
            {
                string path = Target(folder, file.Key);
                string dir = Path.GetDirectoryName(path);
                Directory.CreateDirectory(dir);
                string temp = Path.Combine(dir, Path.GetRandomFileName());
                var output = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                try
                {
                    using (output) output.Write(file.Value, 0, file.Value.Length);
                    File.Move(temp, path);
                }
                catch
                {
                    File.Delete(temp);
                    throw;
                }
            }
            return mode;
        }

        internal static bool CustomSelection(string mode) =>
            mode != null && mode.Length == 71 && mode.StartsWith("custom-", StringComparison.Ordinal) &&
            mode.Skip(7).All(c => c >= '0' && c <= '9' || c >= 'a' && c <= 'f');

        // Snapshot the same active files that Mods lists. The digest travels
        // in the supervised command, never a user-supplied path. Selection
        // changes create a new directory rather than removing old mod data.
        static string AddNativeSelection(string root, Mods mods, Dictionary<string, byte[]> files)
        {
            var bin = Path.Combine(root, "bin");
            var plugins = mods.List(true).Where(m => m.Enabled).ToArray();
            var scripts = mods.List(false).Where(m => m.Enabled).ToArray();
            if (plugins.Length == 0 && scripts.Length == 0) return null;
            long total = 0;
            int count = 0;
            void Include(string name)
            {
                if (name.Length > 512 || name.Any(char.IsControl) || ++count > 1024)
                    throw new InvalidDataException("Invalid VISE filename or too many selected files.");
                using var input = OpenNativeFile(Target(bin, name));
                if (input.Length > (128L << 20) || (total += input.Length) > (256L << 20))
                    throw new InvalidDataException("The selected VISE files exceed 128 MiB per file or 256 MiB in total.");
                var data = new byte[checked((int)input.Length)];
                using var reader = new BinaryReader(input);
                int at = 0;
                while (at < data.Length)
                {
                    int read = reader.Read(data, at, data.Length - at);
                    if (read == 0) throw new EndOfStreamException("A VISE file changed during staging.");
                    at += read;
                }
                files.Add(name, data);
            }
            void Libraries(string name, int depth)
            {
                if (depth > 16) throw new InvalidDataException("VISE script library folders are nested too deeply.");
                string path = Target(bin, name);
                if (!Directory.Exists(path)) return;
                foreach (var item in new DirectoryInfo(path).EnumerateFileSystemInfos())
                {
                    if (item.Name.StartsWith(".", StringComparison.Ordinal)) continue;
                    if ((item.Attributes & FileAttributes.ReparsePoint) != 0)
                        throw new IOException("VISE script libraries cannot contain links.");
                    if (item is DirectoryInfo) Libraries(name + "/" + item.Name, depth + 1);
                    else if (item.Name.EndsWith(".luau", StringComparison.OrdinalIgnoreCase))
                        Include(name + "/" + item.Name);
                }
            }
            foreach (var plugin in plugins) Include("plugins/" + plugin.File);
            if (scripts.Length != 0)
            {
                // Always obtain the interpreter from the verified VINT archive.
                using var zip = new ZipArchive(new MemoryStream(Verified(root, Bundle, BundleSha), false), ZipArchiveMode.Read);
                using var input = zip.GetEntry(Prefix + "plugins/vise-luau.asi").Open();
                using var payload = new MemoryStream();
                input.CopyTo(payload);
                files.Add("plugins/vise-luau.asi", payload.ToArray());
                foreach (var script in scripts) Include("scripts/" + script.File);
                Libraries("scripts/lib", 0);
            }
            var list = new StringBuilder();
            foreach (string name in files.Keys.OrderBy(x => x, StringComparer.Ordinal))
                if (name.EndsWith(".asi", StringComparison.OrdinalIgnoreCase) || name.StartsWith("scripts/", StringComparison.Ordinal))
                    list.Append(Digest(files[name])).Append("  ").Append(name).Append('\n');
            var manifest = new UTF8Encoding(false, true).GetBytes(list.ToString());
            files.Add("selection.sha256", manifest);
            return "custom-" + Digest(manifest);
        }

        static Dictionary<string,byte[]> NativeBundle(string root, bool menu, bool kerosene)
        {
            var files = new Dictionary<string,byte[]>(StringComparer.OrdinalIgnoreCase) {
                ["vise.ini"] = Encoding.ASCII.GetBytes(NativeIni),
                ["ViceHook.ini"] = Encoding.ASCII.GetBytes("[keys]\nreload_key=145\n")
            };
            byte[] Read(ZipArchiveEntry entry)
            {
                using var input = entry.Open();
                using var output = new MemoryStream();
                input.CopyTo(output);
                return output.ToArray();
            }

            // The pinned archive also authenticates its nested Kerosene ZIP.
            using var zip = new ZipArchive(new MemoryStream(Verified(root, Bundle, BundleSha), false), ZipArchiveMode.Read);
            foreach (var entry in zip.Entries)
            {
                if (entry.Name.Length == 0 || !entry.FullName.StartsWith(Prefix, StringComparison.Ordinal)) continue;
                string name = entry.FullName.Substring(Prefix.Length);
                if (name == "vise_core.dll" || name == "ViceHook.dll" || name == "vise-bundle.json" ||
                    name == "profiles/1.0.2.1.json" || name == "profiles/natives.1.0.2.1.json" ||
                    name.StartsWith("licenses/", StringComparison.Ordinal) ||
                    menu && (name == "plugins/vise-menu.asi" || name.StartsWith("plugins/locales/", StringComparison.Ordinal)))
                    files.Add(name, Read(entry));
            }
            if (kerosene)
            {
                using var nested = new ZipArchive(new MemoryStream(Read(zip.GetEntry(Prefix + "optional/kerosene.zip")), false), ZipArchiveMode.Read);
                foreach (var entry in nested.Entries)
                {
                    if (entry.Name.Length == 0 || !(entry.FullName == "mods/Kerosene.asi" ||
                        entry.FullName.StartsWith("mods/Kerosene/", StringComparison.Ordinal))) continue;
                    files.Add("plugins/" + entry.FullName.Substring("mods/".Length), Read(entry));
                }
                files.Add("plugins/Kerosene/settings.ini", Mods.KeroseneDefaults("F7"));
            }
            return files;
        }

        // Preserve plugin settings while requiring an exact match for all
        // selected code. Never accept extra scripts, plugins or proxies.
        static void CheckNativeTree(DirectoryInfo folder, string prefix, Dictionary<string,byte[]> pending, bool menu, bool kerosene, bool custom)
        {
            foreach (var item in folder.EnumerateFileSystemInfos())
            {
                if ((item.Attributes & FileAttributes.ReparsePoint) != 0)
                    throw new IOException("Remove the link in the full renderer VISE folder. " + item.FullName);
                string name = prefix + item.Name;
                if (item is DirectoryInfo dir)
                {
                    if (pending.ContainsKey(name)) throw new IOException("A folder blocks the VISE file " + item.FullName);
                    CheckNativeTree(dir, name + "/", pending, menu, kerosene, custom);
                    continue;
                }
                using var input = OpenNativeFile(item.FullName);
                bool known = pending.TryGetValue(name, out byte[] bytes);
                bool config = custom && name.StartsWith("plugins/", StringComparison.OrdinalIgnoreCase) &&
                    (Path.GetExtension(name).ToLowerInvariant() is ".json" or ".ini" or ".txt" or ".log");
                if (!PluginData(name, menu, kerosene) && !config && (!known || !Matches(input, bytes)))
                    throw new IOException("Unexpected or changed file in the full renderer VISE folder. " +
                        "Move it out before playing. " + item.FullName);
                pending.Remove(name);
            }
        }

        static bool PluginData(string name, bool menu, bool kerosene)
        {
            string path = name.ToLowerInvariant();
            if (path == "vise.log" || path == "vicehook.log") return true;
            if (menu && path.StartsWith("plugins/vise-menu-", StringComparison.Ordinal) &&
                path.EndsWith(".json", StringComparison.Ordinal) && path.LastIndexOf('/') == "plugins".Length) return true;
            if (!kerosene || !path.StartsWith("plugins/kerosene/", StringComparison.Ordinal)) return false;
            return Path.GetExtension(path) is ".ini" or ".json" or ".txt" or ".log" or ".png" or ".jpg" or ".jpeg" or ".gif" or ".bmp";
        }

        static bool Matches(FileStream input, byte[] expected) =>
            input.Length == expected.Length && RunnerAsset.Hash(input) == Digest(expected);

        // Reparse checks alone miss hard links. Kerosene and VISE can write
        // their own settings and logs, so those files must also be local.
        [StructLayout(LayoutKind.Explicit, Size = 24)]
        struct FileStandardInfo
        {
            [FieldOffset(16)] internal uint NumberOfLinks;
        }

        [DllImport("kernel32.dll", SetLastError = true)]
        static extern bool GetFileInformationByHandleEx(SafeFileHandle handle, int infoClass, out FileStandardInfo info, uint size);

        static FileStream OpenNativeFile(string path)
        {
            var file = File.OpenRead(path);
            const int standardInfo = 1;
            if (GetFileInformationByHandleEx(file.SafeFileHandle, standardInfo, out var info, (uint)Marshal.SizeOf<FileStandardInfo>()) &&
                info.NumberOfLinks == 1) return file;
            file.Dispose();
            throw new IOException("VISE needs a regular file without hard links at " + path);
        }
    }
}
