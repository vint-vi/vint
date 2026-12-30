using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Controls;

namespace Vint.Launcher.Tests
{
    internal static partial class Program
    {
        const string First = "2026.12.15.9", Second = "2026.12.15.10", Third = "2026.12.16.1";
        const string Api = "https://api.github.com/repos/vint-vi/vint/releases/";

        static byte[] Payload(string value) => Encoding.UTF8.GetBytes(value);
        static string Digest(string value) => RunnerAsset.Hash(new MemoryStream(Payload(value)));

        static string Metadata(string version = Second, string data = null, bool duplicate = false, string notes = null)
        {
            data ??= version;
            string name = "vint-v" + version + "-windows-x64.exe";
            var runner = new { name, size = Payload(data).Length, state = "uploaded",
                digest = "sha256:" + Digest(data), browser_download_url = Runner(version) };
            var standard = new { name = "vint-v" + version + ".zip" };
            var native = new { name = "vint-v" + version + "-native.zip" };
            var full = new { name = "vint-v" + version + "-full.zip" };
            return new JavaScriptSerializer().Serialize(new
            {
                tag_name = "v" + version, draft = false, prerelease = false,
                body = notes ?? "Release notes.\r\n\r\n" + Sums(version, data),
                assets = duplicate ? new object[] { runner, runner } : new object[] { standard, full, native, runner }
            });
        }

        static string Runner(string version) => "https://github.com/vint-vi/vint/releases/download/v" + version +
            "/vint-v" + version + "-windows-x64.exe";
        const string Cdn = "https://release-assets.githubusercontent.com/github-production-release-asset/";
        static string Mirror(string version) => Cdn + "12345/asset?sig=fixture&version=" + version;
        static string Sums(string version = Second, string data = null) =>
            Digest("standard") + "  vint-v" + version + ".zip\r\n" +
            Digest("full") + "  vint-v" + version + "-full.zip\r\n" +
            Digest("native") + "  vint-v" + version + "-native.zip\r\n" +
            Digest(data ?? version) + "  vint-v" + version + "-windows-x64.exe\r\n";

        sealed class FakeServer : HttpMessageHandler
        {
            internal readonly List<string> Calls = new List<string>();
            internal string Latest = Second, Data, Redirect, Download, Json, Installed;
            internal bool RedirectApi, RedirectTwice;
            internal TaskCompletionSource<bool> Pause;
            internal readonly TaskCompletionSource<bool> Started = new TaskCompletionSource<bool>(
                TaskCreationOptions.RunContinuationsAsynchronously);

            protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancel)
            {
                string url = request.RequestUri.AbsoluteUri;
                Calls.Add(url);
                if (request.Method != HttpMethod.Get || request.Headers.Authorization != null ||
                    request.Headers.Contains("Cookie") || request.Headers.UserAgent.ToString() != "VINT-Launcher/1.0")
                    throw new InvalidOperationException("Release requests must be anonymous GETs.");
                string accept = url.StartsWith(Api, StringComparison.Ordinal) ?
                    "application/vnd.github+json" : "application/octet-stream";
                if (request.Headers.Accept.ToString() != accept)
                    throw new InvalidOperationException("Unexpected release content request.");
                string content;
                if (url == Api + "latest" && !RedirectApi) content = Json ?? Metadata(Latest, Data);
                else if (url == Api + "tags/v" + Second) content = Installed ?? Metadata();
                else if (Redirect != null && (url == Runner(Latest) || RedirectApi || RedirectTwice))
                {
                    var response = new HttpResponseMessage(HttpStatusCode.Found);
                    response.Headers.Location = new Uri(Redirect, UriKind.RelativeOrAbsolute);
                    return response;
                }
                else
                {
                    if (url != (Redirect ?? Runner(Latest)))
                        throw new InvalidOperationException("Unexpected request.");
                    Started.TrySetResult(true);
                    if (Pause != null)
                    {
                        using var registration = cancel.Register(() => Pause.TrySetCanceled());
                        await Pause.Task;
                    }
                    content = Download ?? Data ?? Latest;
                }
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(Payload(content)) };
            }
        }

        static Store InstallFixture()
        {
            var root = Path.Combine(scratch, "Update " + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(root, "bin"));
            File.WriteAllText(Path.Combine(root, "version.txt"), First);
            File.WriteAllText(Path.Combine(root, "SHA256SUMS.txt"), Digest(First) + "  bin/vint.exe\n");
            var store = new Store(root);
            File.WriteAllText(store.Engine, First);
            foreach (string relative in new[] { "data/0000/saves/slot", "cache/pipelines/state", "bin/scripts/nofilter.luau",
                "bin/plugins/extension.asi", "bin/fsr/provider.dll", "logs/profiles/sample.jsonl", "vint-launcher.exe",
                "vint.ini", "profiles.json", "bin/shader-replace/example.dxil", "bin/native/vint-native.exe",
                "bin/native/version.txt", "bin/native/SHA256SUMS.txt", "bin/native/D3D12/D3D12Core.dll" })
            {
                var full = Path.Combine(root, relative);
                Directory.CreateDirectory(Path.GetDirectoryName(full));
                File.WriteAllText(full, relative == "profiles.json" ? "{}" : "User file " + relative);
            }
            return store;
        }

        static string[] OtherFiles(Store store) => Directory.GetFiles(store.Root, "*", SearchOption.AllDirectories)
            .Where(path => path != store.Engine).OrderBy(path => path).Select(path =>
                path + " " + File.GetLastWriteTimeUtc(path).Ticks + " " + File.ReadAllText(path)).ToArray();

        static async Task<RunnerUpdate> Prepare(Store store, FakeServer http, Func<string,string> version = null)
        {
            using var feed = new ReleaseFeed(http);
            return await RunnerUpdate.PrepareAsync(store, feed, CancellationToken.None, null, version ?? File.ReadAllText);
        }

        static async Task Reject(Store store, FakeServer http, string message)
        {
            string before = File.ReadAllText(store.Engine);
            var snapshot = OtherFiles(store);
            try
            {
                (await Prepare(store, http))?.Install();
                throw new Exception("Unexpected update acceptance: " + message);
            }
            catch (InvalidDataException) { checks++; }
            Assert(File.ReadAllText(store.Engine) == before && snapshot.SequenceEqual(OtherFiles(store)), message);
        }

        static async Task VerifyRunnerFiles()
        {
            foreach (string value in new[] { "2026.02.29.1", "2026.02.28.01", "2026.02.28.65536",
                "2026.12.15.0", "2026.12.15.1-rc", "2026.12.15.1\n", "../2026.12.15.1", "2108.01.01.1" })
                Fails<InvalidDataException>(() => RunnerAsset.ParseVersion(value), "invalid date or revision");
            Assert(RunnerAsset.ParseVersion(Second) > RunnerAsset.ParseVersion(First), "Numeric revision order.");
            Assert(RunnerAsset.ParseVersion("2028.02.29.65535").Revision == 65535, "Leap day and maximum revision.");

            string valid = Metadata();
            foreach (string bad in new[] { valid.Replace("\"draft\":false", "\"draft\":true"),
                valid.Replace("\"prerelease\":false", "\"prerelease\":true"),
                valid.Replace("github.com/", "github.com.example/"),
                valid.Replace("github.com/vint-vi/", "github.com/other/"),
                valid.Replace("uploaded", "starter"), valid.Replace("sha256:", "sha512:"),
                valid.Replace("\"digest\"", "\"other\""), valid.Replace("\"state\"", "\"other\""),
                valid.Replace("sha256:" + Digest(Second), "sha256:" + Digest(First)),
                valid.Replace("sha256:" + Digest(Second), "sha256:"),
                valid.Replace("-windows-x64", "-arm64"), valid.Replace("\"size\":" + Second.Length, "\"size\":200000000"),
                valid.Replace("\"size\":" + Second.Length, "\"size\":0"), Metadata(Second, null, true), "{}" })
                Fails<InvalidDataException>(() => ReleaseFeed.Parse(Payload(bad)), "unsafe release");
            Fails<InvalidDataException>(() => ReleaseFeed.Parse(new byte[1024 * 1024 + 1]), "oversized metadata");
            Assert(ReleaseFeed.Parse(Payload(valid)).Url == Runner(Second), "Valid release.");
            foreach (string bad in new[] { "", Sums() + Sums(), Sums(Third), Sums().Replace("  vint", " *vint"),
                Sums().ToUpperInvariant(),
                "0" + Digest(Second) + "  vint-v" + Second + "-windows-x64.exe" })
                Fails<InvalidDataException>(() => ReleaseFeed.Parse(Payload(Metadata(notes: bad))), "unsafe checksums");

            var store = InstallFixture();
            Assert(RunnerUpdate.ReadVersion(store.Engine) == null, "Unstamped development runner.");
            var snapshot = OtherFiles(store);
            var noNetwork = new FakeServer();
            using (var feed = new ReleaseFeed(noNetwork))
            {
                try { await RunnerUpdate.PrepareAsync(store, feed, CancellationToken.None); }
                catch (InvalidDataException) { checks++; }
                Assert(noNetwork.Calls.Count == 0, "Unstamped builds never contact the server.");
            }
            foreach (string tag in new[] { First, "2026.12.15.8" })
            {
                var stable = new FakeServer { Latest = tag };
                Assert(await Prepare(store, stable) == null && stable.Calls.SequenceEqual(new[] { Api + "latest" }),
                    "No runner download on same or older tag.");
            }
            foreach (string redirect in new[] { Cdn.Replace("https:", "http:") + "a", Cdn + "../a",
                Cdn.Replace(".com/", ".com.evil.invalid/") + "a", Cdn.Replace(".com/", ".com:444/") + "a",
                Cdn.Replace("https://", "https://user@") + "a", Cdn + "a#fragment",
                "https://github.com/vint-vi/vint/", "https://objects.githubusercontent.com/other",
                "https://lucia.st/git/vint/vint/x", "/relative", "file:///C:/test" })
                await Reject(store, new FakeServer { Redirect = redirect }, "Disallowed asset redirect.");
            await Reject(store, new FakeServer { Redirect = Mirror(Second), RedirectApi = true }, "Redirected release API.");
            await Reject(store, new FakeServer { Redirect = Mirror(Second), RedirectTwice = true }, "Second CDN hop.");
            await Reject(store, new FakeServer { Download = First }, "Short runner.");
            await Reject(store, new FakeServer { Download = Third + "00" }, "Long runner.");
            await Reject(store, new FakeServer { Download = "2026.12.15.11" }, "Wrong SHA-256.");
            await Reject(store, new FakeServer { Json = Metadata(notes: Sums(Second, Third)) }, "Wrong published checksum.");
            await Reject(store, new FakeServer { Data = Third }, "Wrong embedded version.");
            var changed = await Prepare(store, new FakeServer());
            File.WriteAllText(store.Engine, "2026.12.15.7");
            Fails<InvalidDataException>(changed.Install, "installed file changed during download");
            Assert(File.ReadAllText(store.Engine) == "2026.12.15.7", "Concurrent changes retained.");
            await Reject(store, new FakeServer(), "Modified original runner.");
            File.WriteAllText(store.Engine, First);

            var rollback = await Prepare(store, new FakeServer(), path =>
                path == store.Engine && File.ReadAllText(path) == Second ? null : File.ReadAllText(path));
            Fails<InvalidDataException>(rollback.Install, "post-replacement identity check");
            Assert(File.ReadAllText(store.Engine) == First && OtherFiles(store).SequenceEqual(snapshot), "Failed validation restores original.");

            var good = new FakeServer { Redirect = Mirror(Second) };
            var update = await Prepare(store, good);
            Assert(good.Calls.SequenceEqual(new[] { Api + "latest", Runner(Second), Mirror(Second) }), "Approved download host.");
            update.Install();
            Assert(File.ReadAllText(store.Engine) == Second && OtherFiles(store).SequenceEqual(snapshot),
                "Only bin/vint.exe changes. No staging files remain.");
            await Reject(store, new FakeServer { Latest = Third, Installed = Metadata(First) }, "Wrong installed tag.");
            await Reject(store, new FakeServer { Latest = Third, Installed = Metadata(notes: Sums(Second, First)) },
                "Mismatched historical digest.");
            var repeat = new FakeServer { Latest = Third, Installed = Metadata(notes: "") };
            (await Prepare(store, repeat)).Install();
            Assert(File.ReadAllText(store.Engine) == Third && repeat.Calls[1] == Api + "tags/v" + Second &&
                OtherFiles(store).SequenceEqual(snapshot), "Second upgrade verifies the installed release without rewriting the manifest.");

            var guarded = InstallFixture();
            File.WriteAllText(Path.Combine(guarded.Root, ".vint-root"), "");
            var offline = new FakeServer();
            try { await Prepare(guarded, offline); throw new Exception("Source checkout permitted."); }
            catch (IOException) { Assert(offline.Calls.Count == 0, "No source tree updates."); }
        }

        static async Task VerifyUpdater()
        {
            await VerifyRunnerFiles();
            var ui = new Shell();
            var player = InstallFixture();
            var options = player.Load();
            options["AutoUpdate"] = "Off";
            await ui.LoadState(player, options, Radeon());
            ui.Navigate(Section.Tools);
            var muted = new FakeServer();
            await ui.CheckRunnerAsync(true, muted, File.ReadAllText);
            Assert(muted.Calls.Count == 0, "No startup request after opt-out.");
            var pending = new FakeServer { Pause = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously) };
            var job = ui.CheckRunnerAsync(false, pending, File.ReadAllText);
            Assert(await Task.WhenAny(pending.Started.Task, Task.Delay(5000)) == pending.Started.Task &&
                !ui.Busy && ui.RailPlay.IsEnabled && !Find<Button>(ui, "CheckRunner").IsEnabled,
                "Manual check honours offline preference and keeps Play available.");
            ui.CancelRunnerCheck();
            await job;
            Assert(File.ReadAllText(player.Engine) == First && !ui.Busy && Find<Button>(ui, "CheckRunner").IsEnabled,
                "Beginning Play cancels an in-flight download.");
            options["AutoUpdate"] = "On";
            var racing = new FakeServer { Pause = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously) };
            job = ui.CheckRunnerAsync(true, racing, File.ReadAllText);
            Assert(await Task.WhenAny(racing.Started.Task, Task.Delay(5000)) == racing.Started.Task, "Startup downloads when enabled.");
            ui.Running = true;
            racing.Pause.SetResult(true);
            await job;
            Assert(File.ReadAllText(player.Engine) == First, "No replacement during a session.");
            ui.Running = false;
            await ui.CheckRunnerAsync(true, new FakeServer { Json = "{}" }, File.ReadAllText);
            Assert(File.ReadAllText(player.Engine) == First && !ui.Busy && ui.RailPlay.IsEnabled, "Feed errors leave Play available.");
            await ui.CheckRunnerAsync(true, new FakeServer(), File.ReadAllText);
            Assert(File.ReadAllText(player.Engine) == Second && !ui.Busy, "Automatic update installs after a successful check.");
            ui.Close();
        }
    }
}
