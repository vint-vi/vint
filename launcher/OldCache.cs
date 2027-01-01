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
        static string Marker(string root) => Path.Combine(root, "pipelines", "created-pipelines.bin");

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
            return roots.Distinct(StringComparer.OrdinalIgnoreCase).Where(root => File.Exists(Marker(root))).ToArray();
        }

        internal static string[] Find(Store store, Values settings, string shared = null) =>
            Roots(store, settings, shared).SelectMany(root => Parts.Select(part => Path.Combine(root, part)))
                .Where(Directory.Exists).Distinct(StringComparer.OrdinalIgnoreCase).ToArray();

        static IEnumerable<FileSystemInfo> Entries(string folder)
        {
            string marker = Marker(Path.GetDirectoryName(folder));
            FullRenderer.Plain(marker);
            if (!Parts.Contains(Path.GetFileName(folder)) || !File.Exists(marker))
                throw new IOException("The old cache changed. Check again.");
            return FullRenderer.PlainTree(folder);
        }

        internal static long Size(IEnumerable<string> folders) =>
            folders.SelectMany(Entries).OfType<FileInfo>().Sum(file => file.Length);

        internal static void Remove(string[] folders, long expectedBytes)
        {
            Runtime.CheckIdle();
            // The confirmation may have been open for minutes. Recheck every
            // root before touching the first one, then delete only this list.
            foreach (string folder in folders) Paths.CheckOutput(folder);
            var entries = folders.SelectMany(Entries).ToArray();
            if (entries.OfType<FileInfo>().Sum(file => file.Length) != expectedBytes)
                throw new IOException("The old cache changed. Check again.");
            Runtime.CheckIdle();
            FullRenderer.DeleteChecked(entries);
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
                await Task.Run(() => OldCache.Remove(folders, size));
                Notify("Removed the old shader cache.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); if (retry) BeginCheck(recall: true); Draw(true); }
        }
    }
}
