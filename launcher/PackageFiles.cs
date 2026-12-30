using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;

namespace Vint.Launcher
{
    // A release may own a file only if the relevant checksum list names it
    // AND the path is in the distribution. A ZIP never chooses an output path.
    internal sealed class PackageFiles
    {
        internal const string Sums = "SHA256SUMS.txt", Native = "bin/native/", Training = "tools/pgo-source.zip";
        internal const string Launcher = "vint-launcher.exe", Runner = "bin/vint.exe", Version = "version.txt";
        internal readonly Dictionary<string, string> Hashes = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        internal readonly bool HasNative, HasTraining;
        internal bool Full => HasNative || HasTraining;
        const int MiB = 1024 * 1024;

        PackageFiles(bool native, bool training) { HasNative = native; HasTraining = training; }

        static bool Distributed(string name)
        {
            if (name.Length > 200 || !Regex.IsMatch(name, @"\A[A-Za-z0-9_./ +()\-]+\z") ||
                name.Split('/').Any(s => s.Length == 0 || s != s.TrimEnd(' ', '.') || s.StartsWith(" ") ||
                Regex.IsMatch(s, @"\A(CON|NUL|PRN|AUX|COM[0-9]|LPT[0-9])(\.|\z)", RegexOptions.IgnoreCase))) return false;
            return name is Sums or Launcher or Runner or Version or Training or "Vint Launcher.cmd" or
                "README.md" or "LICENSE" or "bench-watch.ps1" or "launch-variables.txt" or "vint.ico" or
                "vint-wordmark.svg" or "tools/play_profile.py" or "vise-scripts/nofilter.luau" or "bin/SDL3.dll" ||
                Regex.IsMatch(name, @"\A(addons/VISE-[0-9.]+\.zip|optiscaler/.+|bin/(fsr|licenses|shader-replace|D3D12)/.+|" +
                    @"bin/native/(vint-native\.exe|version\.txt|SHA256SUMS\.txt|[a-zA-Z0-9_]+\.dll|(licenses|D3D12)/.+))\z");
        }

        internal static string PathAt(string root, string name)
        {
            string path = root;
            foreach (var part in name.Split('/'))
            {
                path = Path.Combine(path, part);
                try
                {
                    if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
                        throw new InvalidDataException("Updates cannot follow linked files or folders.");
                }
                catch (FileNotFoundException) { }
                catch (DirectoryNotFoundException) { }
            }
            return path;
        }

        internal static string Digest(string path)
        {
            using var input = File.OpenRead(path);
            return RunnerAsset.Hash(input);
        }

        void ReadList(string root, string prefix)
        {
            string list = prefix + Sums;
            var info = new FileInfo(PathAt(root, list));
            if (!info.Exists || info.Length < 1 || info.Length > MiB)
                throw new InvalidDataException("Package checksums missing. Extract a fresh VINT release.");
            var bytes = File.ReadAllBytes(info.FullName);
            Hashes.Add(list, RunnerAsset.Hash(new MemoryStream(bytes)));
            using var reader = new StringReader(new UTF8Encoding(false, true).GetString(bytes));
            string line;
            while ((line = reader.ReadLine()) != null)
            {
                var match = Regex.Match(line, @"\A([a-f0-9]{64})  (.+)\z");
                string name = match.Groups[2].Value;
                if (!match.Success || !Distributed(name) || Hashes.ContainsKey(name) ||
                    name.StartsWith(Native, StringComparison.Ordinal) != (prefix == Native))
                    throw new InvalidDataException("Invalid VINT package checksum list.");
                Hashes.Add(name, match.Groups[1].Value);
            }
            if (!Hashes.ContainsKey(prefix + Version) || !Hashes.ContainsKey(prefix == Native ? Native + "vint-native.exe" : Runner) ||
                prefix == "" && !Hashes.ContainsKey(Launcher))
                throw new InvalidDataException("Incomplete VINT package checksum list.");
        }

        internal static PackageFiles Installed(string root)
        {
            bool native = File.Exists(PathAt(root, Native + Sums)) || File.Exists(PathAt(root, Native + "vint-native.exe"));
            var files = new PackageFiles(native, File.Exists(PathAt(root, Training)));
            files.ReadList(root, "");
            if (native) files.ReadList(root, Native);
            if (!files.HasTraining) files.Hashes.Remove(Training);
            return files;
        }

        // Bound both the advertised lengths and actual decompression. Staging
        // uses new regular files, never ZIP permissions, links or directories.
        internal PackageFiles Extract(Stream data, string stage, string version, CancellationToken token)
        {
            using var zip = new ZipArchive(data, ZipArchiveMode.Read, true);
            var names = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            long left = 768L * MiB;
            byte[] buffer = new byte[65536];
            foreach (var entry in zip.Entries)
            {
                token.ThrowIfCancellationRequested();
                string name = entry.FullName;
                int kind = (entry.ExternalAttributes >> 16) & 0xf000;
                if (!Distributed(name) || !names.Add(name) || names.Count > 4096 ||
                    (kind != 0 && kind != 0x8000) || (entry.ExternalAttributes & 0x410) != 0 ||
                    entry.Length <= 0 || entry.Length > 256L * MiB || (left -= entry.Length) < 0)
                    throw new InvalidDataException("Invalid or oversized VINT release file.");
                string path = PathAt(stage, name);
                Directory.CreateDirectory(Path.GetDirectoryName(path));
                using var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                using var input = entry.Open();
                int count;
                while ((count = input.Read(buffer, 0, buffer.Length)) != 0)
                {
                    token.ThrowIfCancellationRequested();
                    if (output.Length + count > entry.Length) throw new InvalidDataException("Invalid release length.");
                    output.Write(buffer, 0, count);
                }
                if (output.Length != entry.Length) throw new InvalidDataException("Incomplete release file.");
            }

            var files = new PackageFiles(HasNative, HasTraining);
            files.ReadList(stage, "");
            if (Full) files.ReadList(stage, Native);
            else files.Hashes.Remove(Training);
            if (!names.SetEquals(files.Hashes.Keys) || Full && !names.Contains(Training))
                throw new InvalidDataException("Release files do not match the package checksum lists.");
            foreach (var item in files.Hashes)
            {
                token.ThrowIfCancellationRequested();
                var path = PathAt(stage, item.Key);
                if (Digest(path) != item.Value ||
                    (item.Key == Version || item.Key == Native + Version) && File.ReadAllText(path).Trim() != version)
                    throw new InvalidDataException("Release contents do not match VINT " + version + ".");
            }
            if (!HasTraining) files.Hashes.Remove(Training);
            if (!HasNative)
                foreach (var name in names.Where(n => n.StartsWith(Native, StringComparison.Ordinal))) files.Hashes.Remove(name);
            return files;
        }
    }
}
