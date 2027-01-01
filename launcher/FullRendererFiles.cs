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
            foreach (var other in new[] { home, store.Data, store.Bin, store.Logs }.Concat(OldCache.Roots(store, settings)))
                if (Includes(other, folder) || Includes(folder, other))
                    throw new IOException("Keep converted files separate from VINT's data, programs and older caches.");
            if (folder.TrimEnd('\\') == Path.GetPathRoot(folder).TrimEnd('\\'))
                throw new IOException("Select a folder on the drive, not its root.");
            if (File.Exists(folder)) throw new IOException("The selected path is a file.");
            foreach (string leaf in new[] { "enginehook", "images", "temp" })
                Plain(Path.Combine(folder, leaf));
            foreach (string leaf in new[] { "saves", "logs", "benchmark", "mods" })
                Plain(Path.Combine(home, leaf));
        }

        // VINT, 2026-12-31. Inspect only the requested storage family. A
        // Direct rebuild must never remove a Full or Selective conversion.
        internal List<FileInfo> Stores(bool preparing = false, bool direct = false)
        {
            var files = new List<FileInfo>();
            string root = Path.Combine(folder, "enginehook");
            Plain(root);
            if (!Directory.Exists(root)) return files;
            foreach (var dir in new DirectoryInfo(root).EnumerateDirectories())
            {
                // Windows also resolves "direct" to a pre-existing "Direct".
                // Never skip the marker and contents checks on that account.
                var match = Regex.Match(dir.Name.ToLowerInvariant(), direct ? @"\A(direct)(?:-[0-9a-f]{16})?\z" : @"\A(assets|pieces)(?:-[0-9a-f]{16})?\z");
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
                string identity = direct ? "vint-direct" : kind == "assets" ? "enginehook-texture-stream" : "enginehook-rpf9-pieces";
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
        internal Task<long> Remove(Values settings, long expectedBytes, bool rebuild = false)
        {
            var copy = new Values(settings);
            return Task.Run(() =>
            {
                Runtime.CheckIdle();
                ValidateFolders(copy, Title.Read(copy["GameDir"]));
                var files = Stores(preparing: rebuild, direct: copy["ConversionMode"] == "Direct");
                long bytes = files.Sum(f => f.Length);
                if (bytes != expectedBytes || bytes <= 0) throw new IOException("The converted files changed. Check setup again.");
                if (rebuild)
                {
                    var available = new DriveInfo(Path.GetPathRoot(folder)).AvailableFreeSpace;
                    var required = FullRendererStatus.InitialBytes(copy["ConversionMode"]);
                    if (!RebuildSpace(available, bytes, required))
                        throw new IOException("Not enough space to rebuild. The converted files were left alone.");
                }
                DeleteChecked(files);
                return bytes;
            });
        }

        // Enumerate children before their parent so every directory deletion
        // stays non-recursive. Never descend through a junction or a checkout.
        internal static IEnumerable<FileSystemInfo> PlainTree(string folder)
        {
            Plain(folder);
            var dir = new DirectoryInfo(folder);
            foreach (var item in dir.EnumerateFileSystemInfos())
            {
                if ((item.Attributes & FileAttributes.ReparsePoint) != 0 ||
                    item.Name.Equals(".vint-root", StringComparison.OrdinalIgnoreCase))
                    throw new IOException("Unexpected link or source tree in " + folder);
                if (item is DirectoryInfo)
                    foreach (var child in PlainTree(item.FullName)) yield return child;
                else yield return item;
            }
            yield return dir;
        }

        internal static void DeleteChecked(IEnumerable<FileSystemInfo> entries)
        {
            foreach (var entry in entries)
            {
                Plain(entry.FullName);
                entry.Delete();
            }
        }

        // Record success only after the supervised game both started and
        // exited normally. A new source stamp or folder invalidates consent
        // eligibility. No folder names are stored in the receipt.
        internal string StartMarker()
        {
            try
            {
                // Native can choose a versioned generation alongside the plain
                // one. Without an authoritative generation ID, never infer play
                // eligibility for one from a different generation's stamp.
                var markers = Stores(preparing: true, direct: true).Where(f => f.Name == "cache.toml").ToArray();
                if (markers.Length != 1 || !markers[0].Directory.Name.Equals("direct", StringComparison.OrdinalIgnoreCase)) return null;
                string stamp = Path.Combine(markers[0].DirectoryName, "complete.stamp");
                Plain(stamp);
                if (!File.Exists(stamp) || new FileInfo(stamp).Length is <= 0 or > 1048576) return null;
                using var hash = System.Security.Cryptography.SHA256.Create();
                var id = System.Text.Encoding.UTF8.GetBytes(Path.GetFullPath(folder).ToUpperInvariant() + "\0" + File.ReadAllText(stamp));
                string name = "direct-started-" + BitConverter.ToString(hash.ComputeHash(id)).Replace("-", "") + ".ok";
                var marker = Path.Combine(home, name);
                Plain(marker);
                return marker;
            }
            catch (IOException) { return null; }
            catch (UnauthorizedAccessException) { return null; }
        }

        internal void RememberStart(string receipt)
        {
            try
            {
                if (receipt == null || receipt != StartMarker() || File.Exists(receipt)) return;
                using var file = new FileStream(receipt, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                file.WriteByte(1);
            }
            catch (IOException) { } // An optional offer never turns a successful play into an error.
            catch (UnauthorizedAccessException) { }
        }

        internal long OfferedLegacyBytes()
        {
            try
            {
                string marker = StartMarker();
                if (marker == null || !File.Exists(marker)) return 0;
                using var receipt = File.OpenRead(marker);
                if (receipt.Length != 1 || receipt.ReadByte() != 1) return 0;
                return Stores(preparing: true).Sum(f => f.Length);
            }
            catch (IOException) { return 0; }
            catch (UnauthorizedAccessException) { return 0; }
        }

        // Invoked only by the confirmation button. Check both the active
        // policy and the prepared title again before touching any old data.
        internal Task RemoveLegacy(Values settings, long expectedBytes)
        {
            var copy = new Values(settings);
            return Task.Run(() =>
            {
                lock (gate)
                {
                    if (active) throw new IOException("The renderer is busy.");
                    Runtime.CheckIdle();
                    var title = Title.Read(copy["GameDir"]);
                    ValidateFolders(copy, title);
                    string ini = Path.Combine(home, "enginehook-settings.ini");
                    Plain(ini);
                    string receipt = StartMarker();
                    if (copy["ConversionMode"] != "Direct" || expectedBytes <= 0 || receipt == null ||
                        ReadNative(Store.ReadOptional(ini))["storage_mode"] != "direct" || OfferedLegacyBytes() != expectedBytes)
                        throw new IOException("Direct setup or converted files changed. Check setup again.");
                    if (!Supervise("status", title, copy, null).Ready || StartMarker() != receipt ||
                        ReadNative(Store.ReadOptional(ini))["storage_mode"] != "direct" || OfferedLegacyBytes() != expectedBytes)
                        throw new IOException("Direct setup or converted files changed. Check setup again.");
                    Runtime.CheckIdle();
                    var files = Stores(preparing: true);
                    if (files.Sum(f => f.Length) != expectedBytes)
                        throw new IOException("The converted files changed. Check setup again.");
                    DeleteChecked(files);
                }
            });
        }

        const string TitleId = "7952987A";
        const string Connected = @"saves\0009000000000001\00000000-0000-0000-0000-00007952987a";

        string TitleFolder(Values settings, bool native)
        {
            var title = Title.Read(settings["GameDir"]);
            if (title.Id != TitleId) throw new IOException("Shared saves require the supported game.");
            var env = new Values();
            LaunchPlan.ApplyOverrides(env, settings["Extra"]);
            string data = env["VINT_DATA_DIR"].Length == 0 ? store.Data :
                Path.GetFullPath(Path.Combine(store.Root, env["VINT_DATA_DIR"]));
            string dir = native ? Path.Combine(home, "saves", TitleId) : Path.Combine(data, TitleId);
            if (Includes(title.Directory, dir) || Includes(dir, title.Directory) ||
                !native && new[] { home, folder, store.Bin, store.Logs }.Any(p => Includes(p, dir) || Includes(dir, p)))
                throw new IOException("Keep the VINT profile separate from the game, programs and converted files.");
            Plain(dir);
            Paths.CheckOutput(dir);
            return dir;
        }

        internal string SaveFolder(Values settings) => TitleFolder(settings, false);

        internal string PrepareSharedSaves(Values settings)
        {
            string title = TitleFolder(settings, false);
            string root = Path.Combine(title, "saves");
            Plain(root);
            Plain(Path.Combine(title, "auto-backups"));
            using (Runtime.LockSaves(title))
            {
                Directory.CreateDirectory(root);
                Runtime.Backup(title);
                // An identical old import must not prompt after the next autosave.
                if (!ReviewedLegacy(settings) && !HasLegacyProgress(settings)) MarkReviewed(settings);
            }
            return root;
        }

        static DirectoryInfo[] Slots(string title, bool profile = false)
        {
            string path = Path.Combine(title, Connected);
            Plain(path);
            if (!Directory.Exists(path)) return Array.Empty<DirectoryInfo>();
            var slots = new DirectoryInfo(path).EnumerateDirectories()
                .Where(d => Regex.IsMatch(d.Name, profile
                    ? @"\A(?:SARC[0-9]{4}|Player|SettingsProfileSettings)~[0-9a-f]{16}\z"
                    : @"\ASARC[0-9]{4}~[0-9a-f]{16}\z")).ToArray();
            foreach (var slot in slots) Plain(slot.FullName);
            return slots;
        }

        string LegacyReview(Values settings)
        {
            string file = Path.Combine(TitleFolder(settings, false), "vint-legacy-reviewed");
            Plain(file);
            return file;
        }

        internal bool ReviewedLegacy(Values settings) => File.Exists(LegacyReview(settings));
        internal void MarkReviewed(Values settings)
        {
            string file = LegacyReview(settings);
            Directory.CreateDirectory(Path.GetDirectoryName(file));
            using var marker = File.Open(file, FileMode.OpenOrCreate, FileAccess.Write, FileShare.None);
        }

        // Older launchers copied only story slots and restarted at v1.
        // Version numbers, timestamps and native check sidecars can differ
        // even when all story data is identical.
        internal bool HasLegacyProgress(Values settings)
        {
            string shared = TitleFolder(settings, false);
            foreach (var old in Slots(TitleFolder(settings, true)))
            {
                var dest = new DirectoryInfo(Path.Combine(shared, Connected, old.Name));
                Plain(dest.FullName);
                var a = Latest(old);
                var b = Latest(dest);
                if (a == null || b == null) return true;
                foreach (var name in new[] { "manifest", "0", "1" })
                {
                    var left = new FileInfo(Path.Combine(a.FullName, name));
                    var right = new FileInfo(Path.Combine(b.FullName, name));
                    Plain(left.FullName);
                    Plain(right.FullName);
                    if (!left.Exists || !right.Exists || left.Length > 16L << 20 || left.Length != right.Length ||
                        !File.ReadAllBytes(left.FullName).SequenceEqual(File.ReadAllBytes(right.FullName))) return true;
                }
            }
            return false;

            static DirectoryInfo Latest(DirectoryInfo slot) =>
                Versions(slot).OrderByDescending(d => ulong.TryParse(d.Name.Substring(1), out var n) ? n : 0).FirstOrDefault();
        }

        internal string SaveSummary(Values settings)
        {
            string When(bool native)
            {
                var all = Slots(TitleFolder(settings, native));
                return all.Length == 0 ? "no story saves" : all.Max(d => d.LastWriteTime).ToString("g");
            }
            return "VINT saves  " + When(false) + "\nEarlier renderer  " + When(true);
        }

        static IEnumerable<DirectoryInfo> Versions(DirectoryInfo slot)
        {
            if (!slot.Exists) yield break;
            foreach (var dir in slot.EnumerateDirectories().Where(d => Regex.IsMatch(d.Name, @"\Av[1-9][0-9]{0,19}\z")))
            {
                Plain(dir.FullName);
                yield return dir;
            }
        }

        // Let EngineHook's existing importer validate the slot, header and data
        // in an empty temporary profile. It is never given VINT's data path.
        internal Task RecoverLegacySaves(Values settings)
        {
            var copy = new Values(settings);
            return Task.Run(() =>
            {
                Runtime.CheckIdle();
                CheckProcessor();
                ValidateFolders(copy, Title.Read(copy["GameDir"]));
                string source = TitleFolder(copy, true), dest = TitleFolder(copy, false);
                using var guard = Runtime.LockSaves(dest);
                // An empty installation may also need the original profile.
                // Never replace existing player or setup data.
                var selected = Slots(source, true).Where(slot => slot.Name.StartsWith("SARC", StringComparison.Ordinal)
                    || !Directory.Exists(Path.Combine(dest, Connected, slot.Name))).ToArray();
                if (selected.Length == 0) throw new IOException("There are no story saves to copy.");
                // Keep staging on the destination volume for atomic renames. The
                // versioned save hierarchy already consumes most of MAX_PATH.
                string work = Path.Combine(dest, Path.GetRandomFileName());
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
                    var valid = Slots(result, true);
                    if (child.ExitCode != 0 || !valid.Select(d => d.Name).OrderBy(x => x).SequenceEqual(
                        selected.Select(d => d.Name).OrderBy(x => x)))
                        throw new IOException("The renderer could not validate all story saves. No slots changed.");
                    Runtime.CheckIdle();
                    Plain(Path.Combine(dest, "auto-backups"));
                    Runtime.Backup(dest);
                    // Add versions atomically. Keep the previous complete version
                    // and leave the entire earlier save tree untouched.
                    foreach (var slot in valid)
                    {
                        var to = new DirectoryInfo(Path.Combine(dest, Connected, slot.Name));
                        Plain(to.FullName);
                        to.Create();
                        long next = checked(Versions(to).Select(v => long.Parse(v.Name.Substring(1))).DefaultIfEmpty().Max() + 1);
                        Directory.Move(Versions(slot).Single().FullName, Path.Combine(to.FullName, "v" + next));
                    }
                }
                finally { DeleteChecked(PlainTree(work).ToArray()); }
            });
        }
    }
}
