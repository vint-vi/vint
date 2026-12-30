using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;

namespace Vint.Launcher
{
    // Offline installer for the desktop launcher. Never merge a Vint update
    // cache with a runner bundle or use it as a source of executable files.
    public static class Vise
    {
        const string Bundle = @"addons\VISE-0.5.0.zip";
        const string Prefix = "VISE-Runner-Bundle-0.5.0-windows-x64/";
        const string Seed = @"vise-scripts\nofilter.luau";
        const string BundleSha = "48b2d7d421a384ff0b4aad9e3b41f70176417d8dec862c07f164d64db8441a6e";
        const string SeedSha = "47f89606b9300943b028f3b5bf1adf1f21942a0dc77ea65db5d40464314df885";
        const string Proxy = "xinput1_4.dll";
        const string ProxySha = "539808b156bc66ad216337bf502f876e78e6137d894dee915204a5189df49e6b";
        const string CoreSha = "29628e9c740115b4adc17cda8beeaf73d738c59cff14c8867cd890ad94e19089";

        internal static bool Bundled(string root) =>
            File.Exists(Path.Combine(root, Bundle)) || File.Exists(Path.Combine(root, Seed));

        static string Digest(byte[] data) => RunnerAsset.Hash(new MemoryStream(data, false));

        static byte[] Verified(string root, string path, string digest)
        {
            string source = Path.Combine(root, path);
            if (!File.Exists(source)) throw new InvalidDataException("Missing " + path + ". Extract the complete VINT release.");
            byte[] data = File.ReadAllBytes(source);
            if (Digest(data) != digest)
                throw new InvalidDataException("SHA-256 mismatch for " + path + ". Extract a fresh VINT release.");
            return data;
        }

        internal static string Target(string bin, string name)
        {
            string path = bin;
            foreach (string part in name.Split('/'))
            {
                if (part.Length == 0 || part == "." || part == ".." || part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
                    throw new InvalidDataException("Invalid VISE relative path.");
                path = Path.Combine(path, part);
                if ((File.Exists(path) || Directory.Exists(path)) && File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint))
                    throw new IOException("VISE needs a local file or folder at " + path + ".");
            }
            return path;
        }

        // A user-edited config or library always takes precedence. Refuse
        // mismatched runtime binaries before writing any part of a new set.
        static bool Required(string name) => name == Proxy || name == "vise_core.dll" ||
            name == "ViceHook.dll" || name == "vise-bundle.json" ||
            name == "plugins/vise-luau.asi" || name == "plugins/vise-menu.asi" ||
            name == "plugins/vise-vfs.asi" || name.StartsWith("profiles/", StringComparison.Ordinal);

        public static string Configure(string root, bool enabled)
        {
            root = Path.GetFullPath(root);
            string bin = Path.Combine(root, "bin");
            Paths.CheckOutput(bin);
            if (File.GetAttributes(bin).HasFlag(FileAttributes.ReparsePoint))
                throw new IOException("VISE cannot install through a linked bin folder.");
            string proxy = Target(bin, Proxy);
            string core = Target(bin, "vise_core.dll");
            if (!enabled)
            {
                // Only our reviewed VISE build can be removed. Leave unrelated
                // input libraries and all user settings, plugins and scripts alone.
                bool ourCore = File.Exists(core) && Digest(File.ReadAllBytes(core)) == CoreSha;
                if (File.Exists(proxy))
                {
                    if (Digest(File.ReadAllBytes(proxy)) == ProxySha) File.Delete(proxy);
                    else if (File.Exists(core)) throw new IOException("Unknown XInput and VISE installation. Disable it with its own installer first.");
                }
                if (ourCore) File.Delete(core);
                return "VISE off";
            }

            var archive = Verified(root, Bundle, BundleSha);
            var seed = Verified(root, Seed, SeedSha);
            using var zip = new ZipArchive(new MemoryStream(archive, false), ZipArchiveMode.Read);
            var pending = new List<(string Path, byte[] Data)>();
            void Plan(string name, byte[] data, bool required)
            {
                // The Mods page can switch the menu off. Its plugin then waits in .disabled.
                if (name == "plugins/vise-menu.asi" && File.Exists(Target(bin, "plugins/.disabled/vise-menu.asi"))) return;
                string path = Target(bin, name);
                if (Directory.Exists(path)) throw new IOException("A directory blocks the VISE file " + path + ".");
                if (File.Exists(path))
                {
                    if (required && !File.ReadAllBytes(path).SequenceEqual(data))
                        throw new IOException("VISE left an existing file untouched. Back it up or uninstall the previous version first. " + path);
                    return;
                }
                pending.Add((path, data));
            }

            foreach (var entry in zip.Entries)
            {
                if (!entry.FullName.StartsWith(Prefix, StringComparison.Ordinal)) throw new InvalidDataException("Unexpected VISE layout.");
                string name = entry.FullName.Substring(Prefix.Length);
                bool required = Required(name);
                if (!required && name != "vise.ini" && !name.StartsWith("licenses/", StringComparison.Ordinal)
                    && !name.StartsWith("scripts/lib/", StringComparison.Ordinal) && !name.StartsWith("mods/", StringComparison.Ordinal))
                    continue;
                using var input = entry.Open();
                using var output = new MemoryStream();
                input.CopyTo(output);
                byte[] data = output.ToArray();
                if (name == "vise.ini")
                    data = Encoding.UTF8.GetBytes(Encoding.UTF8.GetString(data).Replace("[vise]", "[vise]\r\nenable_overlay = true"));
                Plan(name, data, required);
            }

            bool disabled = File.Exists(Target(bin, "scripts/.disabled/nofilter.luau")) ||
                            File.Exists(Target(bin, "scripts/nofilter.luau.off"));
            if (!disabled) Plan("scripts/nofilter.luau", seed, false);
            // Activate last. Only files created by this call are rolled back.
            var created = new Stack<string>();
            try
            {
                foreach (var file in pending.OrderBy(item => item.Path == proxy))
                {
                    Directory.CreateDirectory(Path.GetDirectoryName(file.Path));
                    using (var output = new FileStream(file.Path, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                    {
                        created.Push(file.Path);
                        output.Write(file.Data, 0, file.Data.Length);
                    }
                    if (!File.ReadAllBytes(file.Path).SequenceEqual(file.Data))
                        throw new IOException("VISE file verification failed for " + file.Path);
                }
            }
            catch
            {
                foreach (string path in created)
                {
                    try { File.Delete(path); }
                    catch (IOException) { }
                    catch (UnauthorizedAccessException) { }
                }
                throw;
            }
            return "VISE 0.5.0 verified, ASI / Luau / VFS, No Filter " + (disabled ? "disabled" : "installed");
        }
    }
}
