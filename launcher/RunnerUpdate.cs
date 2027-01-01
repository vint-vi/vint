using System;
using System.Diagnostics;
using System.Collections.Generic;
using static Vint.Launcher.PackageFiles;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;

namespace Vint.Launcher
{
    internal sealed class RunnerUpdate : IDisposable
    {
        readonly Store files;
        readonly RunnerAsset current, next;
        readonly string previousVersion;
        readonly Func<string,string> readVersion;
        internal string Version => next.Version;
        internal string LauncherDigest => after.Hashes[PackageFiles.Launcher];

        RunnerUpdate(Store files, RunnerAsset current, RunnerAsset next, PackageFiles before, Func<string,string> readVersion)
        {
            this.files = files;
            this.current = current;
            previousVersion = current?.Version ?? files.PackageVersion;
            this.next = next;
            this.before = before;
            stage = PathAt(files.Root, ".vint-update-" + Guid.NewGuid().ToString("N"));
            this.readVersion = readVersion;
        }

        // Read version resources without executing an untrusted file. The identity
        // suffix changes when a release needs a new launcher, shaders or DLLs.
        internal static string ReadVersion(string path)
        {
            if (!File.Exists(path)) return null;
            try
            {
                using var file = File.OpenRead(path);
                using var input = new BinaryReader(file);
                if (file.Length < 64 || input.ReadUInt16() != 0x5a4d) return null;
                file.Position = 0x3c;
                int header = input.ReadInt32();
                if (header < 64 || header > file.Length - 26) return null;
                file.Position = header;
                if (input.ReadUInt32() != 0x4550 || input.ReadUInt16() != 0x8664) return null;
                file.Position = header + 22;
                if ((input.ReadUInt16() & 0x2002) != 2 || input.ReadUInt16() != 0x20b) return null;
                var info = FileVersionInfo.GetVersionInfo(path);
                if (info.ProductName != "VINT" || info.InternalName != "vint.windows-x64.2" ||
                    info.OriginalFilename != "vint.exe" || info.FileVersion != info.ProductVersion) return null;
                var version = RunnerAsset.ParseVersion(info.ProductVersion);
                return version.Major == info.FileMajorPart && version.Minor == info.FileMinorPart &&
                    version.Build == info.FileBuildPart && version.Revision == info.FilePrivatePart
                    ? info.ProductVersion : null;
            }
            catch (Exception e) when (e is IOException || e is InvalidDataException ||
                e is UnauthorizedAccessException || e is System.ComponentModel.Win32Exception) { return null; }
        }

        internal static void CheckLocation(Store files)
        {
            Paths.CheckOutput(PathAt(files.Root, Runner));
            for (string name = files.Bin; name != null; name = Path.GetDirectoryName(name))
                if ((File.GetAttributes(name) & FileAttributes.ReparsePoint) != 0)
                    throw new InvalidDataException("VINT updates require a regular installation folder.");
        }

        readonly PackageFiles before;
        PackageFiles after;
        readonly string stage;

        internal static async Task<RunnerUpdate> PrepareAsync(Store files, ReleaseFeed feed,
            CancellationToken token, IProgress<string> progress = null, Func<string,string> versionReader = null)
        {
            token.ThrowIfCancellationRequested();
            var read = versionReader ?? ReadVersion;
            CheckLocation(files);
            if (File.Exists(PathAt(files.Root, ".vint-update-pending.txt")))
                throw new InvalidDataException("An earlier update is unfinished. See .vint-update-pending.txt.");
            // A Direct installation can be complete without the compatibility
            // stub. Never fall back when a present executable fails validation.
            bool hasRunner = File.Exists(files.Engine);
            string installed = hasRunner ? read(files.Engine) : files.PackageVersion;
            if (installed == null || installed == "2000.01.01.1")
                throw new InvalidDataException("This build does not support automatic updates.");
            var version = RunnerAsset.ParseVersion(installed);
            var packaged = RunnerAsset.ParseVersion(files.PackageVersion);
            if (version < packaged)
                throw new InvalidDataException("The runner is older than the installed package.");
            var before = PackageFiles.Installed(files.Root);
            const string renderer = Native + "vint-native.exe";
            bool hasRenderer = File.Exists(PathAt(files.Root, renderer));
            if (!hasRunner)
            {
                if (!hasRenderer) throw new InvalidDataException("Extract a full VINT package before updating.");
                foreach (string name in new[] { PackageFiles.Version, Native + PackageFiles.Version, renderer })
                    CheckContents(PathAt(files.Root, name), before.Hashes[name]);
                before.Hashes.Remove(Runner);
            }
            // A missing executable may be repaired at the same version. The
            // installation still checks that the path remains absent.
            if (!hasRenderer) before.Hashes.Remove(renderer);
            var latest = await feed.ReleaseAsync(token).ConfigureAwait(false);
            var available = RunnerAsset.ParseVersion(latest.Version);
            // An installation without the renderer is incomplete, even when its
            // package version is already the latest one.
            var native = before.HasNative
                ? RunnerAsset.ParseVersion(File.ReadAllText(PathAt(files.Root, Native + PackageFiles.Version)).Trim())
                : null;
            if (available < version || native != null && (available < native ||
                hasRenderer && available == packaged && available == native)) return null;

            // Older launchers replaced just the runner. Complete a partial
            // upgrade even when GitHub already reports that runner as latest.
            RunnerAsset current = null;
            if (hasRunner)
            {
                current = version == packaged
                    ? new RunnerAsset(installed, before.Hashes[Runner], new FileInfo(files.Engine).Length)
                    : version == available ? latest : await feed.ReleaseAsync(token, installed).ConfigureAwait(false);
                using (var engine = File.OpenRead(files.Engine)) current.Verify(engine);
                before.Hashes[Runner] = current.Digest;
            }
            token.ThrowIfCancellationRequested();
            var update = new RunnerUpdate(files, current, latest, before, read);
            try
            {
                progress?.Report("Downloading the VINT " + latest.Version + " package…");
                Directory.CreateDirectory(update.stage);
                using var data = new FileStream(Path.Combine(update.stage, "download.zip"), FileMode.CreateNew,
                    FileAccess.ReadWrite, FileShare.None, 65536, FileOptions.DeleteOnClose);
                await feed.DownloadAsync(latest.Package, data, token).ConfigureAwait(false);
                token.ThrowIfCancellationRequested();
                progress?.Report("Checking package files…");
                update.after = PackageFiles.Extract(data, update.stage, latest.Version, token);
                update.CheckFile(PathAt(update.stage, Runner), latest);
                return update;
            }
            catch { update.Dispose(); throw; }
        }

        void CheckFile(string path, RunnerAsset asset)
        {
            if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0 || readVersion(path) != asset.Version)
                throw new InvalidDataException("Incompatible runner. Use the full VINT release.");
            using var stream = File.OpenRead(path);
            asset.Verify(stream);
        }

        static void CheckContents(string path, string digest)
        {
            if (Directory.Exists(path) || (digest == null ? File.Exists(path) : !File.Exists(path) || Digest(path) != digest))
                throw new InvalidDataException("A package file was changed or is missing. Check " + Path.GetFileName(path) + ".");
        }

        // A loaded Windows image can be renamed but File.Replace may fail
        // with a sharing violation. Keep the old launcher until it exits.
        void ReplaceFiles()
        {
            CheckLocation(files);
            Runtime.CheckIdle();
            if (current != null) CheckFile(files.Engine, current);
            string backup = PathAt(files.Root, "backups/update-" + previousVersion + "-" + Guid.NewGuid().ToString("N"));
            var changes = new List<string>();
            foreach (var name in before.Hashes.Keys.Union(after.Hashes.Keys, StringComparer.OrdinalIgnoreCase))
            {
                before.Hashes.TryGetValue(name, out var old);
                after.Hashes.TryGetValue(name, out var replacement);
                CheckContents(PathAt(files.Root, name), old);
                if (old == replacement) continue;
                if (replacement != null) CheckContents(PathAt(stage, name), replacement);
                changes.Add(name);
            }
            Runtime.CheckIdle();
            string marker = PathAt(files.Root, ".vint-update-pending.txt");
            if (File.Exists(marker)) throw new InvalidDataException("An earlier update is unfinished. See .vint-update-pending.txt.");
            using (var file = new FileStream(marker, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                using var message = new StreamWriter(file);
                message.WriteLine("VINT " + previousVersion + " to " + next.Version);
                message.WriteLine("If interrupted, close VINT and inspect backups/" + Path.GetFileName(backup) +
                    ". Restore the previous files or extract a fresh package before removing this note.");
                foreach (var name in changes) message.WriteLine((before.Hashes.ContainsKey(name) ? "Previous  " : "Added  ") + name);
                message.Flush();
                file.Flush(true);
            }
            var undo = new Stack<(string source, string target)>();
            try
            {
                foreach (string name in changes.OrderBy(n => n.EndsWith(Sums, StringComparison.Ordinal) ? 3 :
                    n == PackageFiles.Version ? 2 : n == PackageFiles.Launcher ? 1 : 0))
                {
                    var live = PathAt(files.Root, name);
                    string staged = PathAt(stage, name);
                    bool replacing = after.Hashes.TryGetValue(name, out var expected);
                    if (before.Hashes.TryGetValue(name, out var original))
                    {
                        string saved = PathAt(backup, name);
                        Directory.CreateDirectory(Path.GetDirectoryName(saved));
                        if (name == Runner && replacing)
                        {
                            File.Replace(staged, live, saved);
                            undo.Push((saved, live));
                            undo.Push((live, staged));
                            CheckContents(saved, original);
                            CheckContents(live, expected);
                            continue;
                        }
                        File.Move(live, saved);
                        undo.Push((saved, live));
                        CheckContents(saved, original);
                    }
                    if (replacing)
                    {
                        Directory.CreateDirectory(Path.GetDirectoryName(live));
                        File.Move(staged, live);
                        undo.Push((live, staged));
                        CheckContents(live, expected);
                    }
                }
                CheckFile(files.Engine, next);
                File.Delete(marker);
            }
            catch
            {
                bool restored = true;
                foreach (var move in undo)
                {
                    try { File.Move(move.source, move.target); }
                    catch (Exception e) when (e is IOException || e is UnauthorizedAccessException) { restored = false; }
                }
                if (restored) File.Delete(marker);
                if (!restored)
                    throw new InvalidDataException("Couldn’t fully restore VINT. Previous files are in backups/" + Path.GetFileName(backup) + ".");
                throw;
            }
        }

        internal void Install()
        {
            using var mutex = new Mutex(false, @"Local\VINT-RunnerUpdate");
            try
            {
                if (!mutex.WaitOne(0)) throw new IOException("Another launcher is updating VINT.");
            }
            catch (AbandonedMutexException) { /* Revalidate all originals below. */ }
            try { ReplaceFiles(); }
            finally { mutex.ReleaseMutex(); }
        }

        public void Dispose()
        {
            try
            {
                if (Directory.Exists(stage)) RemoveStage(stage);
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException) { }
        }

        static void RemoveStage(string dir)
        {
            if ((File.GetAttributes(dir) & FileAttributes.ReparsePoint) != 0) return;
            foreach (string path in Directory.EnumerateFileSystemEntries(dir))
            {
                var attributes = File.GetAttributes(path);
                if ((attributes & FileAttributes.ReparsePoint) != 0) continue;
                if ((attributes & FileAttributes.Directory) != 0) RemoveStage(path);
                else File.Delete(path);
            }
            Directory.Delete(dir);
        }
    }
}
