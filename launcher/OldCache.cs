using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows.Automation;

namespace Vint.Launcher
{
    // Shaders, pipelines and unpacked data that the removed standard renderer
    // kept. Direct stores nothing here. Only its own subfolders are offered,
    // and only beside the pipeline list that marks the folder as its cache. The
    // folder with that list goes last, so an interrupted removal can be repeated.
    internal static class OldCache
    {
        static readonly string[] Parts = { "shaders", "images", "dstorage", "pipelines" };

        // The marked folders. A new renderer folder must never overlap one.
        internal static string[] Roots(Store store, Values settings, string shared = null)
        {
            shared = shared ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "vint", "cache");
            var roots = new List<string> { shared, Path.Combine(store.Root, "cache") };
            string chosen = settings["CacheDir"];
            if (!string.IsNullOrWhiteSpace(chosen))
            {
                try { roots.Add(Path.GetFullPath(Path.Combine(store.Root, chosen))); }
                catch (Exception e) when (e is ArgumentException || e is NotSupportedException || e is PathTooLongException) { }
            }
            return roots.Distinct(StringComparer.OrdinalIgnoreCase)
                .Where(root => File.Exists(Path.Combine(root, "pipelines", "created-pipelines.bin")) && !Linked(root)).ToArray();
        }

        internal static string[] Find(Store store, Values settings, string shared = null) =>
            Roots(store, settings, shared).SelectMany(root => Parts.Select(part => Path.Combine(root, part)))
                .Where(path => Directory.Exists(path) && !Linked(path)).ToArray();

        static bool Linked(string path) => File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint);

        static IEnumerable<FileSystemInfo> Entries(string folder)
        {
            foreach (var entry in new DirectoryInfo(folder).EnumerateFileSystemInfos())
            {
                if (entry.Attributes.HasFlag(FileAttributes.ReparsePoint))
                    throw new IOException("The old cache contains a link. Remove it in Explorer. " + entry.FullName);
                if (entry is DirectoryInfo)
                    foreach (var child in Entries(entry.FullName)) yield return child;
                yield return entry;
            }
        }

        internal static long Size(IEnumerable<string> folders) =>
            folders.SelectMany(Entries).OfType<FileInfo>().Sum(file => file.Length);

        internal static void Remove(IEnumerable<string> folders)
        {
            Runtime.CheckIdle();
            foreach (string folder in folders)
            {
                // Read the whole tree before deleting any of it, so a link stops the removal early.
                foreach (var entry in Entries(folder).ToArray()) entry.Delete();
                Directory.Delete(folder);
            }
        }
    }

    internal partial class Shell
    {
        void OldCacheRow()
        {
            string[] folders;
            long size;
            try
            {
                folders = OldCache.Find(Files, Settings);
                if (folders.Length == 0) return;
                size = OldCache.Size(folders);
            }
            catch (Exception e) when (e is IOException || e is UnauthorizedAccessException) { return; }
            var remove = ButtonFor("Remove", () => RemoveOldCache(folders, size));
            AutomationProperties.SetAutomationId(remove, "RemoveOldCache");
            remove.IsEnabled = !Running;
            Row("Old shader cache", Space(size) + " left by the removed standard renderer. Nothing uses it now.", remove);
        }

        async void RemoveOldCache(string[] folders, long size)
        {
            if (Busy || Running) return;
            if (!await Ask("Remove the old shader cache?", string.Join("\n", folders) + "\n\nPermanently delete " + Space(size) +
                ". Your saves, settings and renderer files stay in place. An earlier VINT version would have to build it again.", "Remove")) return;
            bool retry = confirming != null || retrySetup;
            SetBusy(true);
            try
            {
                await StopCheck();
                await Task.Run(() => OldCache.Remove(folders));
                Notify("Removed the old shader cache.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); if (retry) BeginCheck(recall: true); Draw(true); }
        }
    }
}
