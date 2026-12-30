using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;
using System.Threading.Tasks;

namespace Vint.Launcher
{
    internal sealed partial class FullRenderer
    {
        // Refuse links at any level, including a link underneath a not-yet-created
        // selection. Never recursively delete a directory supplied by the user.
        internal static void Plain(string path)
        {
            for (string at = Path.GetFullPath(path); at != null; at = Path.GetDirectoryName(at))
            {
                try
                {
                    if ((File.GetAttributes(at) & FileAttributes.ReparsePoint) != 0)
                        throw new IOException("Choose a folder without links or junctions.");
                }
                catch (FileNotFoundException) { }
                catch (DirectoryNotFoundException) { }
            }
        }

        static bool Includes(string parent, string child) =>
            (Path.GetFullPath(child).TrimEnd('\\') + "\\").StartsWith(
                Path.GetFullPath(parent).TrimEnd('\\') + "\\", StringComparison.OrdinalIgnoreCase);

        internal void ValidateFolders(Values settings, Title title)
        {
            Plain(title.Directory);
            Plain(title.Executable);
            foreach (string path in new[] { home, folder, store.Logs })
            {
                Plain(path);
                Paths.CheckOutput(path);
                if (Includes(title.Directory, path) || Includes(path, title.Directory))
                    throw new IOException("Choose a separate folder outside the game.");
            }
            foreach (var other in new[] { home, store.Data, store.Bin, store.Logs, store.Cache(settings) })
                if (Includes(other, folder) || Includes(folder, other))
                    throw new IOException("Keep converted files separate from VINT's data, programs and caches.");
            if (folder.TrimEnd('\\') == Path.GetPathRoot(folder).TrimEnd('\\'))
                throw new IOException("Select a folder on the drive, not its root.");
            if (File.Exists(folder)) throw new IOException("The selected path is a file.");
            foreach (string leaf in new[] { "enginehook", "images", "temp" })
                Plain(Path.Combine(folder, leaf));
            foreach (string leaf in new[] { "saves", "logs", "benchmark", "mods" })
                Plain(Path.Combine(home, leaf));
        }

        // EngineHook keeps older producers side by side. Only these two
        // kinds, including their versioned folders, contain converted files.
        internal List<FileInfo> Stores(bool preparing = false)
        {
            var files = new List<FileInfo>();
            string root = Path.Combine(folder, "enginehook");
            Plain(root);
            if (!Directory.Exists(root)) return files;
            foreach (var dir in new DirectoryInfo(root).EnumerateDirectories())
            {
                var match = Regex.Match(dir.Name, @"\A(assets|pieces)(?:-[0-9a-f]{16})?\z");
                if (!match.Success) continue;
                string kind = match.Groups[1].Value;
                string marker = Path.Combine(dir.FullName, "cache.toml");
                Plain(marker);
                if (!File.Exists(marker))
                {
                    // prepare_kind clears a directory if it cannot read a marker.
                    if (preparing && dir.EnumerateFileSystemInfos().Any())
                        throw new IOException("Choose a new folder. This one contains an unmarked " + kind + " store.");
                    continue;
                }
                if (new FileInfo(marker).Length > 4096) throw new IOException("Unknown converted store.");
                string identity = kind == "assets" ? "enginehook-texture-stream" : "enginehook-rpf9-pieces";
                var lines = File.ReadAllLines(marker);
                if (lines.Length != 3 || !lines.Contains("producer = \"" + identity + "\"") ||
                    !lines.Any(l => Regex.IsMatch(l, "^image_hash = \"[a-zA-Z0-9._-]*\"$")) ||
                    !lines.Any(l => Regex.IsMatch(l, "^producer_version = \"[a-zA-Z0-9._-]+\"$")))
                    throw new IOException("Unrecognized " + kind + " cache. Its files were left alone.");
                foreach (var item in dir.EnumerateFileSystemInfos())
                {
                    if (item.Name == "cache.toml") continue;
                    if (item is FileInfo file && Regex.IsMatch(item.Name,
                        @"\A(complete\.stamp(?:\.tmp)?|convert\.list(?:\.tmp)?|store(?:-[1-9][0-9]*)?\.data|store\.manifest(?:\.copy|\.tmp)?|store\.checkpoint|store\.tmp|cache\.toml\.tmp)\z"))
                    {
                        Plain(file.FullName);
                        files.Add(file);
                    }
                    else if (preparing)
                        throw new IOException("Unexpected files in the " + kind + " store. Choose a new cache folder.");
                }
                files.Add(new FileInfo(marker)); // last, so interrupted removal can resume
            }
            return files;
        }

        internal static bool RebuildSpace(long available, long used, long required) =>
            used > 0 && available >= 0 && required > 0 && available >= required - used;

        // The first status validates the original title, hardware and current
        // space again. Only a second status on the empty store can authorize
        // preparation. The player can close during either check.
        internal static async Task<FullRendererStatus> ClearForRebuild(long expectedBytes, long required,
            Func<Task<FullRendererStatus>> status, Func<long, Task<long>> remove, Func<bool> closing)
        {
            var current = await status();
            if (current?.Type != "status" || current.UsedBytes != expectedBytes || expectedBytes <= 0)
                throw new IOException("The converted files changed. Check setup again.");
            if (!RebuildSpace(current.AvailableBytes, current.UsedBytes, required))
                throw new IOException("Not enough space to rebuild. The converted files were left alone.");
            if (closing()) return null;
            if (await remove(expectedBytes) != expectedBytes)
                throw new IOException("Only some converted files were removed. Check setup again.");
            if (closing()) return null;
            var cleared = await status();
            if (cleared?.Type != "status" || cleared.UsedBytes != 0 || cleared.Ready || !cleared.CanPrepare ||
                cleared.AvailableBytes < required)
                throw new IOException("Files were cleared but preparation cannot start. " +
                    (cleared?.Message ?? "Check setup again."));
            return cleared;
        }

        // A rebuild is stricter than removal. Never clear a recognized store
        // alongside something which would cause preparation to reject the folder.
        internal Task<long> Remove(Values settings, long? expectedBytes = null)
        {
            var copy = new Values(settings);
            return Task.Run(() =>
            {
                Runtime.CheckIdle();
                ValidateFolders(copy, Title.Read(copy["GameDir"]));
                var files = Stores(preparing: expectedBytes.HasValue);
                long bytes = files.Sum(f => f.Length);
                if (expectedBytes.HasValue)
                {
                    if (bytes != expectedBytes.Value) throw new IOException("The converted files changed. Check setup again.");
                    var available = new DriveInfo(Path.GetPathRoot(folder)).AvailableFreeSpace;
                    var required = FullRendererStatus.InitialBytes(copy["ConversionMode"] == "Selective");
                    if (!RebuildSpace(available, bytes, required))
                        throw new IOException("Not enough space to rebuild. The converted files were left alone.");
                }
                foreach (var f in files)
                {
                    Plain(f.FullName);
                    f.Delete();
                }
                return bytes;
            });
        }

        const string TitleId = "7952987A";
        const string Connected = @"saves\0009000000000001\00000000-0000-0000-0000-00007952987a";

        string TitleFolder(Values settings, bool native)
        {
            var title = Title.Read(settings["GameDir"]);
            if (title.Id != TitleId || Regex.IsMatch(settings["Extra"], @"(?i)\bVINT_DATA_DIR\s*="))
                throw new IOException("Save transfer requires the supported game and standard VINT data folder.");
            string dir = native ? Path.Combine(home, "saves", TitleId) : Path.Combine(store.Data, TitleId);
            Plain(dir);
            Paths.CheckOutput(dir);
            return dir;
        }

        static DirectoryInfo[] Slots(string title)
        {
            string path = Path.Combine(title, Connected);
            Plain(path);
            if (!Directory.Exists(path)) return Array.Empty<DirectoryInfo>();
            var slots = new DirectoryInfo(path).EnumerateDirectories()
                .Where(d => Regex.IsMatch(d.Name, @"\ASARC[0-9]{4}~[0-9a-f]{16}\z")).ToArray();
            foreach (var slot in slots) Plain(slot.FullName);
            return slots;
        }

        internal bool HasStandardSaves(Values s) => Slots(TitleFolder(s, false)).Length > 0;
        internal bool HasNativeSaves(Values s) => Slots(TitleFolder(s, true)).Length > 0;
        internal string SaveSummary(Values settings)
        {
            string When(bool native)
            {
                var all = Slots(TitleFolder(settings, native));
                return all.Length == 0 ? "no story saves" : all.Max(d => d.LastWriteTime).ToString("g");
            }
            return "VINT  " + When(false) + "\nFull renderer  " + When(true);
        }

        static IEnumerable<DirectoryInfo> Versions(DirectoryInfo slot)
        {
            if (!slot.Exists) yield break;
            foreach (var dir in slot.EnumerateDirectories().Where(d => Regex.IsMatch(d.Name, @"\Av[0-9]+\z")))
            {
                Plain(dir.FullName);
                yield return dir;
            }
        }

        // Let EngineHook's existing importer validate the slot, header and data
        // in an empty temporary profile. It is never given VINT's data path.
        internal Task CopySaves(Values settings, bool toVint)
        {
            var copy = new Values(settings);
            return Task.Run(() =>
            {
                Runtime.CheckIdle();
                CheckProcessor();
                ValidateFolders(copy, Title.Read(copy["GameDir"]));
                string source = TitleFolder(copy, toVint), dest = TitleFolder(copy, !toVint);
                var selected = Slots(source);
                if (selected.Length == 0) throw new IOException("There are no story saves to copy.");
                // Keep staging on the destination volume for atomic renames. The
                // versioned save hierarchy already consumes most of MAX_PATH.
                string work = Path.Combine(home, Path.GetRandomFileName());
                if (Directory.Exists(work) || File.Exists(work)) throw new IOException("Transfer folder already exists.");
                string input = Path.Combine(work, "input"), result = Path.Combine(work, "saves", TitleId);
                Directory.CreateDirectory(work);
                try
                {
                    Directory.CreateDirectory(Path.Combine(result, Connected));
                    foreach (var slot in selected)
                    foreach (var version in Versions(slot))
                    {
                        string target = Path.Combine(input, slot.Name, version.Name);
                        Directory.CreateDirectory(target);
                        foreach (var blob in version.EnumerateFiles())
                        {
                            if (!Regex.IsMatch(blob.Name, @"\A(manifest|check|\d+)\z")) continue;
                            Plain(blob.FullName);
                            if (blob.Length > 16L << 20) throw new IOException("Oversized save blob.");
                            blob.CopyTo(Path.Combine(target, blob.Name));
                        }
                    }
                    var names = string.Join(" ", selected.Select(s => s.Name.Split('~')[0]));
                    var info = Child(exe, "saves import \"" + input + "\" " + names, work, null);
                    using var child = Process.Start(info);
                    child.StandardInput.Close();
                    child.BeginOutputReadLine();
                    child.BeginErrorReadLine();
                    child.WaitForExit();
                    var valid = Slots(result);
                    if (child.ExitCode != 0 || !valid.Select(d => d.Name).OrderBy(x => x).SequenceEqual(
                        selected.Select(d => d.Name).OrderBy(x => x)))
                        throw new IOException("The renderer could not validate all story saves. No slots changed.");
                    Runtime.CheckIdle();
                    Plain(Path.Combine(dest, "auto-backups"));
                    Runtime.Backup(dest);
                    // Add versions atomically. Keep the previous complete version
                    // and never replace the destination's Player or settings.
                    foreach (var slot in valid)
                    {
                        var to = new DirectoryInfo(Path.Combine(dest, Connected, slot.Name));
                        Plain(to.FullName);
                        to.Create();
                        long next = checked(Versions(to).Select(v => long.Parse(v.Name.Substring(1))).DefaultIfEmpty().Max() + 1);
                        Directory.Move(Versions(slot).Single().FullName, Path.Combine(to.FullName, "v" + next));
                    }
                }
                finally { CleanTransfer(new DirectoryInfo(work)); }
            });
        }

        static void CleanTransfer(DirectoryInfo dir)
        {
            Plain(dir.FullName);
            foreach (var item in dir.EnumerateFileSystemInfos())
            {
                if ((item.Attributes & FileAttributes.ReparsePoint) != 0) throw new IOException("Unexpected link in transfer folder.");
                if (item is DirectoryInfo child) CleanTransfer(child);
                else item.Delete();
            }
            dir.Delete();
        }
    }
}
