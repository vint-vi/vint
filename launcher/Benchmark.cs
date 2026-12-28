using System;
using System.Diagnostics;
using System.IO;
using System.Linq;

namespace Vint.Launcher
{
    // One independent data tree and one watcher per run. No inherited Extra
    // switches or fallback to writable player data.
    internal sealed class Benchmark
    {
        internal readonly string Data;
        readonly string root, logs, script;

        Benchmark(Store store, Title title)
        {
            root = store.Root;
            script = Path.Combine(root, "bench-watch.ps1");
            var seed = new DirectoryInfo(Path.Combine(root, "bench", "save"));
            if (!File.Exists(script) || !seed.Exists)
                throw new IOException(@"The benchmark needs bench-watch.ps1 and a prepared copy in bench\save.");
            string id = Guid.NewGuid().ToString("N");
            Data = Path.Combine(root, "bench-data", id);
            logs = Path.Combine(store.Logs, "bench-" + id);
            Paths.CheckOutput(Data);
            Paths.CheckOutput(logs);
            var folder = Path.Combine(Data, title.Id);
            if (!CopySeed(seed, Path.Combine(folder, "saves")))
                throw new IOException(@"No save files found in bench\save.");
            var settings = Path.Combine(store.Data, title.Id, "settings.ini");
            if (File.Exists(settings)) File.Copy(settings, Path.Combine(folder, "settings.ini"));
        }

        static bool CopySeed(DirectoryInfo seed, string dest)
        {
            if (seed.Attributes.HasFlag(FileAttributes.ReparsePoint))
                throw new IOException("Use a plain benchmark save copy without links.");
            bool copied = false;
            foreach (var item in seed.EnumerateFileSystemInfos())
            {
                if (item.Attributes.HasFlag(FileAttributes.ReparsePoint))
                    throw new IOException("Benchmark saves cannot include links.");
                string path = Path.Combine(dest, item.Name);
                if (item is DirectoryInfo dir) copied |= CopySeed(dir, path);
                else
                {
                    Directory.CreateDirectory(dest);
                    File.Copy(item.FullName, path);
                    copied = true;
                }
            }
            return copied;
        }

        internal static Runtime Prepare(Store store, Values settings, Hardware hardware)
        {
            var preset = new Values(settings)
            {
                ["Extra"] = "VINT_KEPT_MIPS_ADAPTIVE=1;VINT_FRAME_GENERATION=off",
                ["Console"] = "Series X", ["Resolution"] = "1440p", ["Upscaler"] = "FSR",
                ["UpscaleQuality"] = "Native", ["FsrVersion"] = "4.1 (FSR 4)", ["FrameRate"] = "60",
                ["Window"] = "Borderless", ["StreamBudget"] = "Auto", ["RayTracing"] = "Profile"
            };
            foreach (var key in "FrameGen AntiLag Hdr Ultrawide RayRegeneration Mods ModMenu Overlay".Split(' '))
                preset[key] = "Off";
            foreach (var option in Option.All.Where(o => o.Key.StartsWith("D_"))) preset[option.Key] = "Profile";
            var benchmark = new Benchmark(store, Title.Read(preset["GameDir"]));
            return new Runtime(store, preset, hardware, false, benchmark: benchmark);
        }

        internal void Configure(Values env)
        {
            Directory.CreateDirectory(logs);
            env["VINT_DRIVE_BENCH"] = env["VINT_DRIVE_LAPS"] = env["VINT_PERF_LOG"] = "1";
            env["VINT_DRIVE_GOD"] = env["VINT_FRAME_CSV"] = "1";
            env["VINT_DRIVE_SPEED"] = "45";
            env["VINT_DRIVE_SETTLE"] = "35";
            env["VINT_DRIVE_UP"] = "3";
            env["VINT_DRIVE_TAPS"] = "0";
            env["VINT_DRIVE_DIR"] = logs;
            env["VINT_DRIVE_DONE"] = Path.Combine(logs, "done.txt");
            if (File.Exists(Path.Combine(root, "bench", "card-times"))) env["VINT_CARD_TIMES"] = "1";
        }

        internal void Watch(int id)
        {
            using var child = Process.GetProcessById(id);
            var info = new ProcessStartInfo
            {
                FileName = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"),
                Arguments = $"-NoProfile -ExecutionPolicy RemoteSigned -File \"{script}\" -Dir \"{logs}\" " +
                    $"-ChildId {id} -StartTicks {child.StartTime.ToUniversalTime().Ticks}",
                WorkingDirectory = root, UseShellExecute = false, CreateNoWindow = true
            };
            using var watcher = Process.Start(info);
        }
    }
}
