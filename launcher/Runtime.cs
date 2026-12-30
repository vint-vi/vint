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
    internal enum ActionKind { Play, Precompile, Benchmark }

    // Empty has no list of the game's pipelines, so Compile has nothing to
    // work from yet. Listed has the list and none of the compiled files.
    internal enum CacheState { Empty, Listed, Compiled }

    internal sealed class Runtime
    {
        internal readonly Store Store;
        internal readonly Values Settings;
        internal readonly Hardware Hardware;
        internal readonly Title Title;
        internal readonly LaunchPlan Plan;
        internal readonly string Cache, Data;
        readonly GameSettings game;
        readonly Benchmark benchmark;
        internal const int RestartExit = 0x56494E54;

        internal Runtime(Store store, Values copy, Hardware hw, bool sync, ISet<string> edited = null, Benchmark benchmark = null)
        {
            Store = store;
            Settings = copy;
            Hardware = hw;
            Title = Title.Read(copy["GameDir"]);
            Settings["GameDir"] = Title.Directory;
            Plan = new LaunchPlan(store, copy, hw, !File.Exists(Path.Combine(store.Logs, "dred-once")));
            string RuntimePath(string key, string fallback) => Plan.Env[key].Length > 0
                ? Path.GetFullPath(Path.Combine(store.Root, Plan.Env[key])) : fallback;
            this.benchmark = benchmark;
            Data = benchmark?.Data ?? RuntimePath("VINT_DATA_DIR", store.Data);
            Cache = RuntimePath("VINT_CACHE_DIR", store.Cache(copy));
            game = new GameSettings(Data, Title);
            if (sync && game.Sync(copy, Plan.Game, edited))
                Plan = new LaunchPlan(store, copy, hw, Plan.FirstDred);
        }

        internal CacheState CacheState => StateOf(Cache);
        internal string PrecompileLog { get; private set; }

        static bool HasRecipes(string cache)
        {
            var list = new FileInfo(Path.Combine(cache, @"pipelines\created-pipelines.bin"));
            return list.Exists && list.Length != 0;
        }

        internal static CacheState StateOf(string cache)
        {
            if (!HasRecipes(cache)) return CacheState.Empty;
            var compiled = new DirectoryInfo(Path.Combine(cache, @"pipelines\blobs"));
            return compiled.Exists && compiled.EnumerateFiles("*", SearchOption.AllDirectories).Any()
                ? CacheState.Compiled : CacheState.Listed;
        }

        internal static void CheckReady(Store store)
        {
            Paths.CheckOutput(store.Root);
            if (!File.Exists(store.Engine)) throw new FileNotFoundException(@"Missing bin\vint.exe. Open the launcher in the extracted VINT package.");
            CheckIdle();
        }

        internal static void CheckIdle()
        {
            foreach (string name in new[] { "vint", "vint-native", "enginehook" })
            {
                var existing = Process.GetProcessesByName(name);
                foreach (var process in existing) process.Dispose();
                if (existing.Length != 0) throw new InvalidOperationException(
                    "A renderer is running. Close the game or finish preparation first.");
            }
        }

        internal string SetupIssue()
        {
            bool Has(string path) => File.Exists(Path.Combine(Store.Root, path));
            bool Enabled(string setting) => Settings[setting] == "On";
            if (!Has(@"bin\D3D12\D3D12Core.dll")) return @"Missing bin\D3D12\D3D12Core.dll. Extract the full VINT package.";
            if (Plan.Env.TryGetValue("VINT_ULTRAWIDE_DLL", out string wide) && !Has(wide))
                return @"Install ultrawide\ultrawide-mod.dll or turn off Ultrawide in Display.";
            if (Plan.Env.ContainsKey("VINT_XESS_FG"))
            {
                string folder = Plan.Env["VINT_XESS_PATH"];
                if (folder.Length == 0) folder = @"bin\xess";
                if (!Has(Path.Combine(folder, "libxess_fg.dll")) || !Has(Path.Combine(folder, "libxell.dll")))
                    return @"Install libxess_fg.dll and libxell.dll in the XeSS folder or choose FSR frame generation in Display.";
            }
            if (Vise.Bundled(Store.Root)) return null;
            bool vise = Has(@"bin\vise_core.dll");
            if (Enabled("ModMenu") != vise || vise && (!Has(@"bin\xinput1_4.dll") || !Has(@"bin\plugins\vise-menu.asi") && !Has(@"bin\plugins\.disabled\vise-menu.asi")
                || !Has(@"bin\plugins\vise-luau.asi") || !Has(@"bin\plugins\vise-vfs.asi")
                || Has(@"vise\ViceHook.dll") && !Has(@"bin\ViceHook.dll")))
                return "Extract the full VINT package to restore the VISE bundle or match the installed menu setting.";
            return null;
        }

        internal Values EnvironmentForRun(bool dualSense, bool precompile = false)
        {
            var env = new Values(Plan.Env)
            {
                ["VINT_GAME_DIR"] = Title.Directory, ["VINT_CACHE_DIR"] = Cache, ["VINT_DATA_DIR"] = Data
            };
            foreach (var name in new[] { "fsr", "xess" })
            {
                var key = "VINT_" + name.ToUpperInvariant() + "_PATH";
                if (!env.ContainsKey(key)) env[key] = Path.Combine(Store.Bin, name);
            }
            if (dualSense && !env.ContainsKey("VINT_SDL_PATH") && !Regex.IsMatch(Settings["Extra"],
                @"VINT_(DS_TRIGGERS|DUALSENSE)\s*=\s*(0|off|false|no)\b", RegexOptions.IgnoreCase))
                env["VINT_SDL_PATH"] = Path.Combine(Store.Bin, "no-sdl");
            // Play only prepares compute used before. Compile covers every
            // listed one, unless Extra sets the switch either way.
            if (precompile && env["VINT_COMPUTE_ALL"].Length == 0) env["VINT_COMPUTE_ALL"] = "1";
            return env;
        }

        internal string Command(bool precompile) => precompile ? "precompile" :
            "run \"" + Title.Executable + "\" --execute " + Plan.Arguments + " --" + (Settings["Intro"] == "Skip" ? " -skipToIIS" : "");

        internal Task<int> Begin(bool precompile)
        {
            CheckReady(Store);
            if (!precompile && SetupIssue() is string issue) throw new IOException(issue);
            Paths.CheckOutput(Cache);
            Paths.CheckOutput(Data);
            Paths.CheckOutput(Store.Logs);
            if (precompile && !HasRecipes(Cache)) return Task.FromResult(3);
            if (!precompile) OptiScaler.Configure(Store, Plan);
            string vise = precompile ? "VISE unchanged during pipeline warmup" : Vise.Bundled(Store.Root)
                ? Vise.Configure(Store.Root, Settings["ModMenu"] == "On")
                : "VISE legacy setup";
            Directory.CreateDirectory(Store.Logs);
            Directory.CreateDirectory(Cache);
            Directory.CreateDirectory(Data);
            var stamp = DateTime.Now.ToString("yyyyMMdd-HHmmss-fff");
            if (!precompile)
            {
                if (benchmark == null)
                {
                    string title = Path.Combine(Data, Title.Id);
                    using (LockSaves(title)) Backup(title);
                }
                ConfigureUltrawide();
                game.Write(Plan.Game);
            }
            string summary = Hardware.Gpu + "  /  " + Hardware.Vram + " GB VRAM  /  " + Hardware.Ram + " GB RAM\r\n" +
                Plan.Arguments + "\r\n" + vise + "\r\n" + Plan.Game.Serialize();
            // Environment overrides can contain secrets or private paths. Keep
            // diagnostic summaries limited to non-sensitive settings.
            Store.Write(Path.Combine(Store.Logs, "settings-" + stamp + ".txt"), summary);
            var log = Path.Combine(Store.Logs, (precompile ? "precompile-" : "run-") + stamp + ".log");
            if (precompile) PrecompileLog = log;
            var env = EnvironmentForRun(!precompile && Hardware.DualSensePresent(), precompile);
            benchmark?.Configure(env);
            var completion = ChildProcess.Start(Store.Engine, Command(precompile), Store.Root,
                env, log, highPriority: !precompile, benchmark: benchmark);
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
