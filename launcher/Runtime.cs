using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text.RegularExpressions;
using System.Threading.Tasks;

namespace Vint.Launcher
{
    internal enum ActionKind { Play, Precompile, Benchmark, Classic, ManagedPlay }

    internal sealed class Runtime
    {
        internal readonly Store Store;
        internal readonly Values Settings;
        internal readonly Hardware Hardware;
        internal readonly Title Title;
        internal readonly LaunchPlan Plan;
        internal readonly string Cache, Data;
        readonly GameSettings game;

        internal Runtime(Store store, Values copy, Hardware hw, bool sync, ISet<string> edited = null)
        {
            Store = store;
            Settings = copy;
            Hardware = hw;
            Title = Title.Read(copy["GameDir"]);
            Settings["GameDir"] = Title.Directory;
            Plan = new LaunchPlan(store, copy, hw, !File.Exists(Path.Combine(store.Logs, "dred-once")));
            string RuntimePath(string key, string fallback) => Plan.Env[key].Length > 0
                ? Path.GetFullPath(Path.Combine(store.Root, Plan.Env[key])) : fallback;
            Data = RuntimePath("VINT_DATA_DIR", store.Data);
            Cache = RuntimePath("VINT_CACHE_DIR", store.Cache(copy));
            game = new GameSettings(Data, Title);
            if (sync && game.Sync(copy, Plan.Game, edited))
                Plan = new LaunchPlan(store, copy, hw, Plan.FirstDred);
        }

        internal static void CheckReady(Store store)
        {
            Paths.CheckOutput(store.Root);
            if (!File.Exists(store.Engine)) throw new FileNotFoundException(@"Missing bin\vint.exe. Open the launcher in the extracted VINT package.");
            var existing = Process.GetProcessesByName("vint");
            foreach (var process in existing) process.Dispose();
            if (existing.Length != 0) throw new InvalidOperationException("VINT is already running. Close the game or finish compilation first.");
        }

        internal string NeedsClassic()
        {
            bool Has(string path) => File.Exists(Path.Combine(Store.Root, path));
            bool Enabled(string setting) => Settings[setting] == "On";
            if (!Has(@"bin\D3D12\D3D12Core.dll")) return "The DirectX runtime is missing.";
            if (Plan.UseOpti || Has(@"bin\OptiScaler.vint") || Enabled("FixOwnOpti") && Has(@"bin\OptiScaler.ini"))
                return "Your OptiScaler setup requires Classic tools.";
            if (Plan.Env.ContainsKey("VINT_ULTRAWIDE_DLL") && !Has(@"ultrawide\ultrawide-mod.dll")) return "The ultrawide add-on is missing.";
            if ((Plan.Env["VINT_UPSCALER"] == "xess" || Plan.Env.ContainsKey("VINT_XESS_FG"))
                && new[] { "libxess.dll", "libxess_fg.dll", "libxell.dll" }.Any(x => !Has(@"bin\xess\" + x)))
                return "Intel XeSS components are missing.";
            if (Enabled("Multiplayer") || Has(@"mods\sixm_host.dll")) return "Multiplayer needs Classic tools to prepare the mod folder.";
            if (Enabled("Kerosene") || Has(@"mods\Kerosene.asi")) return "Kerosene needs Classic tools to prepare the mod folder.";
            if (Has(@"bin\menyooStuff\vint-copy.txt") && Has(@"bin\dxgi.dll")) return "An older mod needs to be restored by Classic tools.";
            if (Vise.Bundled(Store.Root)) return null;
            bool vise = Has(@"bin\vise_core.dll");
            if (Enabled("ModMenu") != vise || vise && (!Has(@"bin\xinput1_4.dll") || !Has(@"bin\plugins\vise-menu.asi")
                || !Has(@"bin\plugins\vise-luau.asi") || !Has(@"bin\plugins\vise-vfs.asi")
                || Has(@"vise\ViceHook.dll") && !Has(@"bin\ViceHook.dll")))
                return "Classic tools need to update the installed VISE menu to match your settings.";
            return null;
        }

        internal Values EnvironmentForRun(bool dualSense)
        {
            var env = new Values(Plan.Env)
            {
                ["VINT_GAME_DIR"] = Title.Directory, ["VINT_CACHE_DIR"] = Cache, ["VINT_DATA_DIR"] = Data
            };
            foreach (var name in new[] { "fsr", "dlss", "xess" })
            {
                var key = "VINT_" + name.ToUpperInvariant() + "_PATH";
                if (!env.ContainsKey(key)) env[key] = Path.Combine(Store.Bin, name);
            }
            if (dualSense && !env.ContainsKey("VINT_SDL_PATH") && !Regex.IsMatch(Settings["Extra"],
                @"VINT_(DS_TRIGGERS|DUALSENSE)\s*=\s*(0|off|false|no)\b", RegexOptions.IgnoreCase))
                env["VINT_SDL_PATH"] = Path.Combine(Store.Bin, "no-sdl");
            return env;
        }

        internal string Command(bool precompile) => precompile ? "precompile" :
            "run \"" + Title.Executable + "\" --execute " + Plan.Arguments + " --" + (Settings["Intro"] == "Skip" ? " -skipToIIS" : "");

        internal Task<int> Begin(bool precompile)
        {
            CheckReady(Store);
            Paths.CheckOutput(Cache);
            Paths.CheckOutput(Data);
            Paths.CheckOutput(Store.Logs);
            string vise = Vise.Bundled(Store.Root)
                ? Vise.Configure(Store.Root, !precompile && Settings["ModMenu"] == "On")
                : "VISE legacy setup";
            Directory.CreateDirectory(Store.Logs);
            Directory.CreateDirectory(Cache);
            Directory.CreateDirectory(Data);
            var stamp = DateTime.Now.ToString("yyyyMMdd-HHmmss-fff");
            if (!precompile)
            {
                Backup(Path.Combine(Data, Title.Id));
                ConfigureUltrawide();
                game.Write(Plan.Game);
            }
            string summary = Hardware.Gpu + "  /  " + Hardware.Vram + " GB VRAM  /  " + Hardware.Ram + " GB RAM\r\n" +
                Plan.Arguments + "\r\n" + vise + "\r\n" + Plan.Game.Serialize();
            // Environment overrides can contain secrets or private paths. Keep
            // diagnostic summaries limited to non-sensitive settings.
            Store.Write(Path.Combine(Store.Logs, "settings-" + stamp + ".txt"), summary);
            var log = Path.Combine(Store.Logs, (precompile ? "precompile-" : "run-") + stamp + ".log");
            var completion = ChildProcess.Start(Store.Engine, Command(precompile), Store.Root,
                EnvironmentForRun(!precompile && Hardware.DualSensePresent()), log);
            if (Plan.FirstDred)
            {
                try { Store.Write(Path.Combine(Store.Logs, "dred-once"), ""); }
                catch (IOException) { } // The process already started. Retry the marker next time.
                catch (UnauthorizedAccessException) { }
            }
            return completion;
        }

        void ConfigureUltrawide()
        {
            if (!Plan.Env.ContainsKey("VINT_ULTRAWIDE_DLL") || !Regex.IsMatch(Plan.Resolution, @"^\d+x\d+$")) return;
            string file = Path.Combine(Store.Root, "ultrawide", "uw-options.ini");
            var size = Plan.Resolution.Split('x');
            string text = Store.ReadOptional(file);
            foreach (var pair in new Values { ["auto_res"] = "false", ["res_x"] = size[0], ["res_y"] = size[1] })
            {
                var pattern = @"(?m)^[ \t]*" + pair.Key + @"[ \t]*=[^\r\n]*";
                var line = pair.Key + " = " + pair.Value;
                text = Regex.IsMatch(text, pattern) ? Regex.Replace(text, pattern, line) : text.TrimEnd() + "\r\n" + line + "\r\n";
            }
            Store.Write(file, text, false);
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
            // Rotate only our own three archives, never Classic folders or user exports.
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

        internal static ProcessStartInfo ClassicInfo(Store store, ActionKind kind)
        {
            if (!File.Exists(store.Classic)) throw new FileNotFoundException("vint.ps1 is missing. Extract the full release to use Classic tools.");
            Paths.CheckOutput(store.Root);
            string args = kind switch
            {
                ActionKind.Classic => "",
                ActionKind.Benchmark => " -NoGui -Benchmark",
                ActionKind.ManagedPlay => " -NoGui",
                _ => throw new ArgumentException("Unsupported Classic action.")
            };
            if (kind == ActionKind.Benchmark)
            {
                string seed = Path.Combine(store.Root, "bench", "save");
                if (!File.Exists(Path.Combine(store.Root, "bench-watch.ps1")) || !Directory.Exists(seed) ||
                    File.GetAttributes(seed).HasFlag(FileAttributes.ReparsePoint) || !Directory.EnumerateFileSystemEntries(seed).Any())
                    throw new IOException(@"The benchmark needs bench-watch.ps1 and a prepared copy in bench\save.");
                Paths.CheckOutput(Path.Combine(store.Root, "bench-data"));
            }
            var info = new ProcessStartInfo
            {
                FileName = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"),
                Arguments = "-NoLogo -NoProfile -ExecutionPolicy RemoteSigned -File \"" + store.Classic + "\"" + args,
                WorkingDirectory = store.Root, UseShellExecute = false, CreateNoWindow = true
            };
            foreach (var name in info.EnvironmentVariables.Keys.Cast<string>().ToArray())
                if (name.StartsWith("VINT_", StringComparison.OrdinalIgnoreCase))
                    info.EnvironmentVariables.Remove(name);
            return info;
        }
    }
}
