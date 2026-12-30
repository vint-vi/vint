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
        internal static string PrepareNative(string root, string home)
        {
            FullRenderer.Plain(Path.Combine(root, "bin"));
            var mods = new Mods(root);
            bool menu = mods.State(Mods.ViseMenu) != false, kerosene = mods.State(Mods.Kerosene) == true;
            if (!menu && !kerosene) return "off";
            string mode = kerosene ? menu ? "both" : "kerosene" : "menu";
            string folder = Path.GetFullPath(Path.Combine(home, "vise", mode));
            FullRenderer.Plain(folder);
            Paths.CheckOutput(folder);
            FullRenderer.Plain(Path.Combine(root, Bundle));
            var pending = NativeBundle(root, menu, kerosene);
            if (kerosene)
            {
                using var installed = OpenNativeFile(Path.Combine(root, "bin", "plugins", Mods.Kerosene));
                if (!Matches(installed, pending["plugins/Kerosene.asi"]))
                    throw new InvalidDataException("Full renderer needs the Kerosene version bundled with VINT. " +
                        "Disable the custom copy or install the bundled version in Mods.");
            }

            // Validate the entire active tree before filling any gaps. Preserve
            // settings and saves created by the plugins, including on repair.
            if (Directory.Exists(folder)) CheckNativeTree(new DirectoryInfo(folder), "", pending, menu, kerosene);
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

        // Bind executable files, VISE configuration and title profiles to the
        // reviewed bundle. No additional scripts, plugins or proxy DLLs.
        static void CheckNativeTree(DirectoryInfo folder, string prefix, Dictionary<string,byte[]> pending, bool menu, bool kerosene)
        {
            foreach (var item in folder.EnumerateFileSystemInfos())
            {
                if ((item.Attributes & FileAttributes.ReparsePoint) != 0)
                    throw new IOException("Remove the link in the full renderer VISE folder. " + item.FullName);
                string name = prefix + item.Name;
                if (item is DirectoryInfo dir)
                {
                    if (pending.ContainsKey(name)) throw new IOException("A folder blocks the VISE file " + item.FullName);
                    CheckNativeTree(dir, name + "/", pending, menu, kerosene);
                    continue;
                }
                using var input = OpenNativeFile(item.FullName);
                bool known = pending.TryGetValue(name, out byte[] bytes);
                if (!PluginData(name, menu, kerosene) && (!known || !Matches(input, bytes)))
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
