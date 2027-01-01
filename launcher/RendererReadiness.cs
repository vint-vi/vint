using System;
using System.ComponentModel;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Web.Script.Serialization;

namespace Vint.Launcher
{
    internal sealed class RendererRecall
    {
        internal FullRendererStatus State;
        internal string Reason = "";
        internal bool Resume;
    }

    internal sealed partial class FullRenderer
    {
        // Display only. No caller of Play, Prepare or Remove may use this
        // receipt instead of checking the current files under the native lock.
        sealed class Receipt
        {
            public int Format { get; set; }
            public string Result { get; set; }
            public string Game { get; set; }
            public string Executable { get; set; }
            public string Manifest { get; set; }
            public string Cache { get; set; }
            public string Mode { get; set; }
            public string Renderer { get; set; }
            public string Gpu { get; set; }
            public string Driver { get; set; }
            public string Effects { get; set; }
            public long UsedBytes { get; set; } = -1;

            internal bool Valid => Format == 1 && Result is "ready" or "resume" && UsedBytes >= 0 &&
                Mode is "direct" or "selective" or "full" && Driver != null && Effects?.Length == 4 &&
                Effects.All(c => c == '0' || c == '1') &&
                !new[] { Game, Executable, Manifest, Cache, Renderer, Gpu }.Any(string.IsNullOrWhiteSpace);

            internal string Difference(Receipt now)
            {
                bool Same(string a, string b) => string.Equals(a, b, StringComparison.OrdinalIgnoreCase);
                if (!Same(Game, now.Game)) return "Your game folder changed. Checking.";
                if (!Same(Executable, now.Executable) || Manifest != now.Manifest) return "Your game files changed. Checking.";
                if (!Same(Cache, now.Cache)) return "Your cache folder changed. Checking.";
                if (Mode != now.Mode) return "Your storage mode changed. Checking.";
                if (Renderer != now.Renderer) return "VINT changed. Checking.";
                if (Gpu != now.Gpu) return "Your graphics card changed. Checking.";
                if (Driver != now.Driver) return "Your graphics driver changed. Checking.";
                return Effects != now.Effects ? "Your screen effects changed. Checking." : "";
            }
        }

        internal static string ReadinessFile(Store files) => Path.Combine(files.Data, "renderer-readiness.json");

        static bool Unavailable(Exception error) => error is IOException or UnauthorizedAccessException or
            InvalidDataException or InvalidOperationException or ArgumentException or NotSupportedException or
            Win32Exception or System.Xml.XmlException or System.Security.SecurityException or FormatException or
            InvalidCastException or OverflowException;

        static Receipt ReadReceipt(Store files)
        {
            try
            {
                string path = ReadinessFile(files);
                Plain(path);
                var file = new FileInfo(path);
                if (!file.Exists || file.Length is <= 0 or > 65536) return null;
                var json = new JavaScriptSerializer { MaxJsonLength = 65536, RecursionLimit = 4 };
                var stamp = json.Deserialize<Receipt>(File.ReadAllText(path));
                return stamp?.Valid == true ? stamp : null;
            }
            catch (Exception e) when (Unavailable(e)) { return null; }
        }

        static string FileIdentity(string path)
        {
            Plain(path);
            var file = new FileInfo(path);
            return file.Length.ToString(CultureInfo.InvariantCulture) + "/" +
                file.LastWriteTimeUtc.Ticks.ToString(CultureInfo.InvariantCulture);
        }

        // Match the four switches passed to precompile::left_out, with 1
        // meaning the game keeps the effect. The aim vignette is a boot patch.
        internal static string ShaderEffects(Values values)
        {
            string Bit(string key, string fallback) => values[key] switch {
                "on" => "1", "off" => "0", "" => fallback,
                _ => throw new InvalidDataException("Unknown screen effect.")
            };
            return Bit("effect_depth_of_field", "1") + Bit("effect_vignette", "0") +
                Bit("effect_dark_edges", "0") + Bit("effect_heat_haze", "1");
        }

        Receipt Identify(Title title, Values settings, Hardware hardware, out string preview)
        {
            string Optional(string dir, string name)
            {
                string path = Path.Combine(dir, name);
                Plain(path);
                return Store.ReadOptional(path);
            }
            string current = Optional(home, "enginehook-settings.ini");
            string previous = Optional(home, "vint-settings.json");
            var pending = ReadNative(MergeSettings(current, previous, NativeOptions(settings, hardware)));
            var saved = ReadNative(current);
            // The original status command is sufficient if disk already
            // matches. Older binaries safely refuse the new flags otherwise.
            preview = "";
            if (pending["storage_mode"] is not ("direct" or "selective" or "full"))
                throw new InvalidDataException("Unknown storage mode.");
            if (saved["storage_mode"] != pending["storage_mode"])
                preview += " --storage-mode " + pending["storage_mode"];
            string effects = ShaderEffects(pending);
            // Before the defaults marker the native reader ignores an old
            // "on" for vignette or dark edges. Play writes a marked INI, so
            // the same text can have a different meaning in the preview.
            if (effects != ShaderEffects(saved) || !saved.ContainsKey("defaults") &&
                (saved["effect_vignette"] == "on" || saved["effect_dark_edges"] == "on"))
                preview += " --effects " + effects;
            // A manually replaced executable may leave the old package stamp.
            string version = Optional(Path.GetDirectoryName(exe), "version.txt").Trim();
            return new Receipt {
                Format = 1, Game = title.Directory.TrimEnd('\\'), Cache = folder.TrimEnd('\\'),
                Executable = title.Executable + "|" + FileIdentity(title.Executable),
                Manifest = FileIdentity(Path.Combine(title.Directory, "MicrosoftGame.Config")),
                Mode = pending["storage_mode"], Renderer = version + "|" + FileIdentity(exe),
                Gpu = hardware.Gpu, Driver = hardware.DriverVersion ?? "", Effects = effects
            };
        }

        internal static Task<RendererRecall> ReadStartupAsync(Store store, Values settings, Hardware hardware)
        {
            try { return new FullRenderer(store, settings["FullRendererFolder"]).RecallAsync(settings, hardware); }
            catch (Exception e) when (Unavailable(e)) { return Task.FromResult(new RendererRecall()); }
        }

        internal Task<RendererRecall> RecallAsync(Values settings, Hardware hardware)
        {
            var copy = new Values(settings);
            return Task.Run(() =>
            {
                var result = new RendererRecall();
                try
                {
                    var stamp = ReadReceipt(store);
                    if (stamp == null || string.IsNullOrWhiteSpace(copy["GameDir"])) return result;
                    var title = Title.Read(copy["GameDir"]);
                    var now = Identify(title, copy, hardware, out _);
                    result.Reason = stamp.Difference(now);
                    if (result.Reason.Length != 0 || !Directory.Exists(Path.GetPathRoot(folder))) return result;
                    result.Resume = stamp.Result == "resume";
                    result.State = new FullRendererStatus {
                        // Display only. Maintenance needs a current size and space check.
                        Type = "remembered", Ready = !result.Resume, CanPrepare = result.Resume,
                        Stage = result.Resume ? "stopped" : "ready", UsedBytes = stamp.UsedBytes,
                        Message = result.Resume ? "Resume preparation where it stopped." : "Ready to play."
                    };
                }
                catch (Exception e) when (Unavailable(e)) { }
                return result;
            });
        }

        static readonly object ReceiptLock = new object();

        static void SaveReceipt(Store files, Receipt receipt, bool quiet, CancellationToken token = default)
        {
            lock (ReceiptLock)
            {
                string path = ReadinessFile(files);
                Plain(path);
                Paths.CheckOutput(path);
                token.ThrowIfCancellationRequested();
                if (receipt == null)
                {
                    if (File.Exists(path)) File.Delete(path);
                    return;
                }
                if (!receipt.Valid || quiet && !Directory.Exists(files.Data)) return;
                string text = new JavaScriptSerializer().Serialize(receipt);
                if (!File.Exists(path) || new FileInfo(path).Length > 65536 || File.ReadAllText(path) != text)
                    Store.Write(path, text, false);
            }
        }

        bool MatchingResume(Receipt now)
        {
            var last = ReadReceipt(store);
            return last?.Result == "resume" && last.Difference(now).Length == 0;
        }

        internal static Task ForgetAsync(Store files) => Task.Run(() =>
        {
            try { SaveReceipt(files, null, false); }
            catch (Exception e) when (Unavailable(e)) { }
        });

        internal Task RememberAsync(Values settings, Hardware hardware, FullRendererStatus state)
        {
            if (state == null || state.Type == "remembered") return Task.CompletedTask;
            var copy = new Values(settings);
            return Task.Run(() =>
            {
                try
                {
                    bool stopped = state.Type == "stopped";
                    bool incomplete = !stopped && !state.Ready && state.Type != "started";
                    if (incomplete && state.Type != "status") return;
                    var stamp = Identify(Title.Read(copy["GameDir"]), copy, hardware, out _);
                    if (incomplete && !MatchingResume(stamp))
                    {
                        SaveReceipt(store, null, false);
                        return;
                    }
                    stamp.Result = stopped || incomplete ? "resume" : "ready";
                    stamp.UsedBytes = state.UsedBytes;
                    SaveReceipt(store, stamp, false);
                }
                catch (Exception e) when (Unavailable(e)) { }
            });
        }
    }
}
