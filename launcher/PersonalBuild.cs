using System;
using System.Threading;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Threading.Tasks;

namespace Vint.Launcher
{
    internal sealed class PersonalBuild
    {
        readonly Runtime runtime;
        readonly string root, session, original;
        string built;
        internal string Result => Path.Combine(session, "result", "vint.exe");
        internal static string Backup(Store store) => Path.Combine(store.Bin, "vint-before-training.exe");

        internal static string Hash(string file)
        {
            using var input = File.OpenRead(file);
            return RunnerAsset.Hash(input);
        }

        internal PersonalBuild(Runtime plan)
        {
            runtime = plan;
            var store = plan.Store;
            Runtime.CheckReady(store);
            original = Hash(store.Engine);
            string zip = Path.Combine(store.Root, "tools", "pgo-source.zip");
            if (!File.Exists(zip)) throw new FileNotFoundException("Get the CPU training ZIP for this version from the VINT releases page and extract it into the VINT folder.");
            string key = Hash(zip);
            if (!File.ReadLines(Path.Combine(store.Root, "SHA256SUMS.txt")).Contains(key + "  tools/pgo-source.zip"))
                throw new InvalidDataException("The training sources do not match the package.");
            root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "vint", "tune", key.Substring(0, 16));
            Paths.CheckOutput(root);
            session = Path.Combine(root, Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(session);
            Directory.CreateDirectory(store.Logs);
            Paths.CheckOutput(store.Logs);
            Paths.CheckOutput(plan.Cache);
            Paths.CheckOutput(plan.Data);
            // Extract into a fresh directory. Never execute a stale build script.
            ZipFile.ExtractToDirectory(zip, Path.Combine(session, "src"));
        }

        internal async Task Compile(bool prepare)
        {
            string python = (Environment.GetEnvironmentVariable("PATH") ?? "").Split(';')
                .Select(p => p.Trim('"')).Where(p => p.Length > 2 && p[1] == ':' && p[2] == '\\')
                .Select(p => Path.Combine(p, "python.exe")).FirstOrDefault(File.Exists)
                ?? throw new FileNotFoundException("Install Python 3.11 or later and add python.exe to PATH.");
            string step = prepare ? "trainer" : "optimized";
            string log = Path.Combine(runtime.Store.Logs, "pgo-" + Path.GetFileName(session) + "-" + step + ".log");
            string args = "-I -B tools/build_vint.py --cache \"" + Path.Combine(root, "build")
                + "\" --session \"" + session + "\"" + (prepare ? " --prepare" : "");
            int exit = await ChildProcess.Start(python, args, Path.Combine(session, "src"), new Values(), log);
            if (exit == 0 && !prepare) built = Hash(Result);
            if (exit != 0) throw new IOException("Build failed. Check Rust, llvm-tools-preview, the Windows SDK and C++ tools. See " + log + ".err");
        }

        static void Copy(string src, string dest)
        {
            if ((File.GetAttributes(src) & FileAttributes.ReparsePoint) != 0)
                throw new IOException("Training requires ordinary files and directories without links.");
            if (Directory.Exists(src))
            {
                Directory.CreateDirectory(dest);
                foreach (var entry in Directory.EnumerateFileSystemEntries(src))
                    Copy(entry, Path.Combine(dest, Path.GetFileName(entry)));
            }
            else File.Copy(src, dest);
        }

        internal async Task Record()
        {
            Runtime.CheckReady(runtime.Store);
            string data = Path.Combine(session, "data");
            string bin = Path.Combine(session, "bin");
            string src = Path.Combine(runtime.Data, runtime.Title.Id);
            string title = Path.Combine(data, runtime.Title.Id);
            Directory.CreateDirectory(title);
            foreach (string item in new[] { "saves", "settings.ini" })
                if (Directory.Exists(Path.Combine(src, item)) || File.Exists(Path.Combine(src, item)))
                    Copy(Path.Combine(src, item), Path.Combine(title, item));
            new GameSettings(data, runtime.Title).Write(runtime.Plan.Game);
            foreach (string name in new[] { "D3D12", "shader-replace", "SDL3.dll" })
                Copy(Path.Combine(runtime.Store.Bin, name), Path.Combine(bin, name));
            var env = runtime.EnvironmentForRun(Hardware.DualSensePresent());
            env["VINT_DATA_DIR"] = data;
            env.Remove("VINT_DRIVE_BENCH");
            env.Remove("VINT_DRIVE_DIR");
            env.Remove("VINT_INPUT_LIVE");
            env["VINT_NO_MODS"] = "1";
            string exe = Path.Combine(bin, "vint.exe");
            if (Hash(exe) != File.ReadAllText(Path.Combine(session, "trainer.sha256")).Trim())
                throw new InvalidDataException("Training executable changed.");
            int exit = await ChildProcess.Start(exe, runtime.Command(false), session, env,
                Path.Combine(session, "training.log"), training: true);
            if (exit != 0 || !File.Exists(Path.Combine(session, "capture.complete")))
                throw new IOException("No completed CPU recording. Start and stop with Shift+F9, then exit normally. Your runner is unchanged.");
        }

        internal void Install()
        {
            if (built == null || Hash(Result) != built) throw new IOException("The optimized build changed.");
            Replace(runtime.Store, Result, original);
        }

        internal static void Replace(Store store, string source, string expected)
        {
            using var mutex = new Mutex(false, @"Local\VINT-RunnerUpdate");
            try { if (!mutex.WaitOne(0)) throw new IOException("Another launcher is updating VINT."); }
            catch (AbandonedMutexException) { /* Recheck files under the acquired mutex. */ }
            try { ReplaceLocked(store, source, expected); }
            finally { mutex.ReleaseMutex(); }
        }

        static void ReplaceLocked(Store store, string source, string expected)
        {
            Runtime.CheckReady(store);
            RunnerUpdate.CheckLocation(store);
            if (File.Exists(Backup(store)) && (File.GetAttributes(Backup(store)) & FileAttributes.ReparsePoint) != 0)
                throw new IOException("The runner backup must be an ordinary file.");
            string stage = Path.Combine(store.Bin, ".pgo-" + Guid.NewGuid().ToString("N"));
            string next = Hash(source);
            File.Copy(source, stage);
            try
            {
                if (Hash(stage) != next || Hash(store.Engine) != expected)
                    throw new IOException("The runner changed during training. Start again.");
                Runtime.CheckReady(store);
                File.Replace(stage, store.Engine, Backup(store));
                if (Hash(store.Engine) != next)
                {
                    File.Replace(Backup(store), store.Engine, null);
                    throw new IOException("Install verification failed. Restored the previous build.");
                }
            }
            finally { if (File.Exists(stage)) File.Delete(stage); }
        }
    }

    internal partial class Shell
    {
        async void TrainRunner()
        {
            if (Busy || Running) return;
            if (Game == null) { Notify("Choose the game folder first.", true); return; }
            if (!await Ask("Train VINT on your gameplay?",
                "Building can take several minutes, use several GB and download dependencies. Mods stay off. In the training game, press Shift+F9, play a representative route, press Shift+F9 again and exit normally. Progress in the save copy stays separate. You can review before installing.", "Build and play")) return;
            if (!await ConfirmPlay()) return;
            CancelRunnerCheck();
            SetBusy(true);
            try
            {
                if (!await Flush()) return;
                var settings = new Values(Settings);
                Status.Text = "Building CPU trainer…";
                var build = await Task.Run(() => new PersonalBuild(new Runtime(Files, settings, Machine, false)));
                await build.Compile(true);
                Status.Text = "Shift+F9 to start and stop. Then exit the game.";
                await Task.Run(build.Record);
                Status.Text = "Building your optimized runner…";
                await build.Compile(false);
                if (!await Ask("Install your optimized build?",
                    "Replace only bin\\vint.exe and keep the current runner for Restore. Local builds can require a full package for future updates.", "Install")) return;
                await Task.Run(build.Install);
                Files.RefreshVersion();
                ShowVersion();
                Draw(true);
                Notify("Your personalized VINT is ready. Use Tools → Restore to switch back.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); Status.Text = "Settings loaded"; }
        }

        async void RestoreRunner()
        {
            if (Busy || Running || !await Ask("Restore the previous runner?", "Keep the current runner as the next backup.", "Restore")) return;
            SetBusy(true);
            try
            {
                await Task.Run(() => PersonalBuild.Replace(Files, PersonalBuild.Backup(Files), PersonalBuild.Hash(Files.Engine)));
                Files.RefreshVersion();
                ShowVersion();
                Notify("Restored the previous VINT runner.");
            }
            catch (Exception e) { Notify(e.Message, true); }
            finally { SetBusy(false); }
        }
    }
}
