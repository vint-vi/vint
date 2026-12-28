using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;

namespace Vint.Launcher
{
    internal sealed class RunnerUpdate
    {
        readonly Store files;
        readonly RunnerAsset current, next;
        readonly byte[] bytes;
        readonly Func<string,string> readVersion;
        internal string Version => next.Version;

        RunnerUpdate(Store files, RunnerAsset current, RunnerAsset next, byte[] bytes, Func<string,string> readVersion)
        {
            this.files = files;
            this.current = current;
            this.next = next;
            this.bytes = bytes;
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
                if (info.ProductName != "VINT" || info.InternalName != "vint.windows-x64.1" ||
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
            Paths.CheckOutput(files.Engine);
            for (string name = files.Engine; name != null; name = Path.GetDirectoryName(name))
                if ((File.GetAttributes(name) & FileAttributes.ReparsePoint) != 0)
                    throw new InvalidDataException("Runner updates require a regular installation folder.");
        }

        static RunnerAsset PackagedAsset(Store files, string package)
        {
            var sums = new FileInfo(Path.Combine(files.Root, "SHA256SUMS.txt"));
            if (!sums.Exists || sums.Length > 1024 * 1024 || (sums.Attributes & FileAttributes.ReparsePoint) != 0)
                throw new InvalidDataException("The original package checksums are unavailable.");
            var lines = File.ReadLines(sums.FullName).Where(line =>
                line.EndsWith("  bin/vint.exe", StringComparison.OrdinalIgnoreCase)).ToArray();
            if (lines.Length != 1 || lines[0].Length != 64 + "  bin/vint.exe".Length)
                throw new InvalidDataException("The original package has no unique runner checksum.");
            return new RunnerAsset(package, lines[0].Substring(0, 64), new FileInfo(files.Engine).Length);
        }

        internal static async Task<RunnerUpdate> PrepareAsync(Store files, GitHubReleases feed,
            CancellationToken token, IProgress<string> progress = null, Func<string,string> versionReader = null)
        {
            token.ThrowIfCancellationRequested();
            var read = versionReader ?? ReadVersion;
            CheckLocation(files);
            string installed = read(files.Engine);
            if (installed == null || installed == "2000.01.01.1")
                throw new InvalidDataException("This build does not support automatic updates.");
            var version = RunnerAsset.ParseVersion(installed);
            if (version < RunnerAsset.ParseVersion(files.PackageVersion))
                throw new InvalidDataException("The runner is older than the installed package.");
            var latest = await feed.ReleaseAsync(token).ConfigureAwait(false);
            if (RunnerAsset.ParseVersion(latest.Version) <= version) return null;

            // The original manifest stays intact after an update. For a second
            // upgrade, compare against the installed version's published digest.
            var current = installed == files.PackageVersion ? PackagedAsset(files, installed)
                : await feed.ReleaseAsync(token, installed).ConfigureAwait(false);
            using (var engine = File.OpenRead(files.Engine)) current.Verify(engine);
            token.ThrowIfCancellationRequested();
            progress?.Report("Downloading VINT " + latest.Version + "…");
            var payload = await feed.DownloadAsync(latest, token).ConfigureAwait(false);
            token.ThrowIfCancellationRequested();
            return new RunnerUpdate(files, current, latest, payload, read);
        }

        void CheckFile(string path, RunnerAsset asset)
        {
            if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0 || readVersion(path) != asset.Version)
                throw new InvalidDataException("Incompatible runner. Use the full VINT release.");
            using var stream = File.OpenRead(path);
            asset.Verify(stream);
        }

        // No network access beyond this point. Keep staging on the same volume.
        // Only the runner is replaced. Never edit the package checksum list,
        // version.txt, add-ons, caches, profiles, game files or save directory.
        internal void Install()
        {
            using var mutex = new Mutex(false, @"Local\VINT-RunnerUpdate");
            try
            {
                if (!mutex.WaitOne(0)) throw new IOException("Another launcher is updating VINT.");
            }
            catch (AbandonedMutexException) { /* Recheck the complete original before making any change. */ }
            try
            {
                CheckLocation(files);
                Runtime.CheckReady(files);
                string stage = Path.Combine(files.Bin, ".vint-" + Guid.NewGuid().ToString("N") + ".tmp");
                string backup = stage + ".previous";
                bool staged = false;
                try
                {
                    using (var stream = new FileStream(stage, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                    {
                        staged = true;
                        stream.Write(bytes, 0, bytes.Length);
                        stream.Flush(true);
                    }
                    CheckFile(stage, next);
                    CheckLocation(files);
                    CheckFile(files.Engine, current);
                    Runtime.CheckReady(files);
                    try
                    {
                        File.Replace(stage, files.Engine, backup);
                        staged = false;
                        CheckFile(files.Engine, next);
                    }
                    catch
                    {
                        if (File.Exists(backup))
                        {
                            CheckFile(backup, current);
                            if (File.Exists(files.Engine)) File.Replace(backup, files.Engine, null);
                            else File.Move(backup, files.Engine);
                        }
                        throw;
                    }
                    // A scanner can hold the old file open. The update itself has succeeded.
                    try { File.Delete(backup); } catch (IOException) { } catch (UnauthorizedAccessException) { }
                }
                finally
                {
                    if (staged && File.Exists(stage)) File.Delete(stage);
                }
            }
            finally { mutex.ReleaseMutex(); }
        }
    }
}
