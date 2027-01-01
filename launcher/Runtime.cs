using System;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text.RegularExpressions;

namespace Vint.Launcher
{
    // Guards shared by every launch and update. They protect the running
    // game, its save folder and the last three automatic backups.
    internal static class Runtime
    {
        internal static bool GameRunning()
        {
            foreach (string name in new[] { "vint", "vint-native", "enginehook" })
            {
                var existing = Process.GetProcessesByName(name);
                foreach (var process in existing) process.Dispose();
                if (existing.Length != 0) return true;
            }
            return false;
        }

        internal static void CheckIdle()
        {
            if (GameRunning()) throw new InvalidOperationException(
                "The renderer is running. Close the game or finish preparation first.");
        }

        // The game holds the same exclusive file during play, including
        // direct starts outside this launcher. Keep it out of the archive.
        internal static FileStream LockSaves(string titleFolder)
        {
            Paths.CheckOutput(titleFolder);
            Directory.CreateDirectory(titleFolder);
            var file = Path.Combine(titleFolder, "vint-saves.lock");
            FullRenderer.Plain(file);
            return new FileStream(file, FileMode.OpenOrCreate, FileAccess.Write, FileShare.None);
        }

        internal static void Backup(string titleFolder)
        {
            string saves = Path.Combine(titleFolder, "saves");
            if (!Directory.Exists(saves) || !Directory.EnumerateFileSystemEntries(saves).Any()) return;
            string backups = Path.Combine(titleFolder, "auto-backups");
            Paths.CheckOutput(backups);
            Directory.CreateDirectory(backups);
            string file = Path.Combine(backups, "vint-" + DateTime.Now.ToString("yyyyMMdd-HHmmss-fff") + ".zip");
            string staging = file + "." + Guid.NewGuid().ToString("N") + ".tmp";
            try
            {
                using (var archive = ZipFile.Open(staging, ZipArchiveMode.Create))
                    Add(new DirectoryInfo(saves), "", archive);
                File.Move(staging, file);
            }
            finally { if (File.Exists(staging)) File.Delete(staging); }
            // Rotate only our own three archives, never other folders or user exports.
            foreach (var old in new DirectoryInfo(backups).EnumerateFiles("vint-*.zip")
                .Where(f => Regex.IsMatch(f.Name, @"^vint-\d{8}-\d{6}-\d{3}\.zip$") && !f.Attributes.HasFlag(FileAttributes.ReparsePoint))
                .OrderByDescending(f => f.LastWriteTimeUtc).Skip(3))
            {
                try { old.Delete(); } catch (IOException) { } catch (UnauthorizedAccessException) { }
            }
            static void Add(DirectoryInfo dir, string prefix, ZipArchive archive)
            {
                if (dir.Attributes.HasFlag(FileAttributes.ReparsePoint)) throw new IOException("Use a plain saves folder without links.");
                foreach (var entry in dir.EnumerateFileSystemInfos())
                {
                    if (entry.Attributes.HasFlag(FileAttributes.ReparsePoint)) throw new IOException("Save backups cannot include links.");
                    if (entry is DirectoryInfo sub) Add(sub, prefix + sub.Name + "/", archive);
                    else archive.CreateEntryFromFile(entry.FullName, prefix + entry.Name, CompressionLevel.Fastest);
                }
            }
        }
    }
}
