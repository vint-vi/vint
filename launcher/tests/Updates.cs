using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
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

        static string PackageUrl(string version, bool full = true) =>
            ReleaseFeed.Download(version, "vint-v" + version + (full ? "-full.zip" : ".zip"));

        static Dictionary<string, string> Contents(string version, string data = null, bool full = true)
        {
            var list = new Dictionary<string, string> {
                ["bin/vint.exe"] = data ?? version, ["version.txt"] = version,
                ["vint-launcher.exe"] = "Launcher " + version, ["bin/fsr/provider.dll"] = "FSR " + version,
                ["tools/pgo-source.zip"] = "Training " + version,
                [version == First ? "bin/shader-replace/obsolete.dxil" : "bin/shader-replace/new.dxil"] = "Shader"
            };
            string Checksums(string prefix) => string.Concat(list.Where(p => p.Key.StartsWith(prefix, StringComparison.Ordinal))
                .Select(p => Digest(p.Value) + "  " + p.Key + "\n"));
            list["SHA256SUMS.txt"] = Checksums("");
            if (full)
            {
                list["bin/native/vint-native.exe"] = "Full renderer " + version;
                list["bin/native/version.txt"] = version;
                list["bin/native/D3D12/D3D12Core.dll"] = "Agility " + version;
                list["bin/native/SHA256SUMS.txt"] = Checksums("bin/native/");
            }
            else list.Remove("tools/pgo-source.zip");
            return list;
        }

        static byte[] Package(string version, string data = null, bool full = true, string extra = null)
        {
            using var bytes = new MemoryStream();
            using (var zip = new ZipArchive(bytes, ZipArchiveMode.Create, true))
            {
                void Add(string name, string value)
                {
                    var entry = zip.CreateEntry(name);
                    entry.LastWriteTime = new DateTimeOffset(2026, 12, 15, 0, 0, 0, TimeSpan.Zero);
                    using var write = entry.Open();
                    var content = Payload(value);
                    write.Write(content, 0, content.Length);
                }
                foreach (var item in Contents(version, data, full)) Add(item.Key, item.Value);
                if (extra != null) Add(extra, "Unlisted file");
            }
            return bytes.ToArray();
        }

        static string Metadata(string version = Second, string data = null, bool duplicate = false, string notes = null,
            string extra = null)
        {
            data ??= version;
            object Asset(string url, byte[] contents) => new { name = Path.GetFileName(url), size = contents.Length,
                state = "uploaded", digest = "sha256:" + RunnerAsset.Hash(new MemoryStream(contents)), browser_download_url = url };
            var runner = Asset(Runner(version), Payload(data));
            var standard = Asset(PackageUrl(version, false), Package(version, data, false));
            var full = Asset(PackageUrl(version), Package(version, data, true, extra));
            return new JavaScriptSerializer().Serialize(new
            {
                tag_name = "v" + version, draft = false, prerelease = false,
                body = notes ?? "Release notes.\r\n\r\n" + Sums(version, data, extra),
                assets = duplicate ? new[] { full, runner, runner } : new[] { standard, full, runner }
            });
        }

        static string Runner(string version) => "https://github.com/vint-vi/vint/releases/download/v" + version +
            "/vint-v" + version + "-windows-x64.exe";
        const string Cdn = "https://release-assets.githubusercontent.com/github-production-release-asset/";
        static string Mirror(string version) => Cdn + "12345/asset?sig=fixture&version=" + version;
        static string Sums(string version = Second, string data = null, string extra = null) =>
            RunnerAsset.Hash(new MemoryStream(Package(version, data, false))) + "  vint-v" + version + ".zip\r\n" +
            RunnerAsset.Hash(new MemoryStream(Package(version, data, true, extra))) + "  vint-v" + version + "-full.zip\r\n" +
            Digest(data ?? version) + "  vint-v" + version + "-windows-x64.exe\r\n";

        sealed class FakeServer : HttpMessageHandler
        {
            internal readonly List<string> Calls = new List<string>();
            internal string Latest = Second, Data, Redirect, Download, Json, Installed, Extra;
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
                if (url == Api + "latest" && !RedirectApi) content = Json ?? Metadata(Latest, Data, extra: Extra);
                else if (url == Api + "tags/v" + Second) content = Installed ?? Metadata();
                else if (Redirect != null && (url == PackageUrl(Latest) || RedirectApi || RedirectTwice))
                {
                    var response = new HttpResponseMessage(HttpStatusCode.Found);
                    response.Headers.Location = new Uri(Redirect, UriKind.RelativeOrAbsolute);
                    return response;
                }
                else
                {
                    if (url != (Redirect ?? PackageUrl(Latest)) && url != PackageUrl(Latest, false))
                        throw new InvalidOperationException("Unexpected request.");
                    Started.TrySetResult(true);
                    if (Pause != null)
                    {
                        using var registration = cancel.Register(() => Pause.TrySetCanceled());
                        await Pause.Task;
                    }
                    var bytes = Package(Latest, Data, url != PackageUrl(Latest, false), Extra);
                    if (Download != null)
                    {
                        if (Download == First) Array.Resize(ref bytes, bytes.Length - 1);
                        else if (Download.Length > Second.Length) Array.Resize(ref bytes, bytes.Length + 1);
                        else bytes[0] ^= 1;
                    }
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(bytes) };
                }
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(Payload(content)) };
            }
        }

        static Store InstallFixture(bool full = true)
        {
            var root = Path.Combine(scratch, "Update " + Guid.NewGuid().ToString("N"));
            foreach (var item in Contents(First, full: full))
            {
                var path = Path.Combine(root, item.Key);
                Directory.CreateDirectory(Path.GetDirectoryName(path));
                File.WriteAllText(path, item.Value);
            }
            var store = new Store(root);
            foreach (string relative in new[] { "data/0000/saves/slot", "cache/pipelines/state", "bin/scripts/nofilter.luau",
                "bin/plugins/extension.asi", "logs/profiles/sample.jsonl", "native-cache/store",
                "vint.ini", "profiles.json", "bin/shader-replace/example.dxil" })
            {
                var file = Path.Combine(root, relative);
                Directory.CreateDirectory(Path.GetDirectoryName(file));
                File.WriteAllText(file, relative == "profiles.json" ? "{}" : "User file " + relative);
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
                using var update = await Prepare(store, http);
                update?.Install();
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
            foreach (var extra in new[] { "../escape", "bin/../vint.ini", "bin/vint.exe:ads", "bin/vint.exe",
                "bin/fsr/PROVIDER.dll", "bin/fsr/NUL.dll", "bin/fsr/unlisted.dll", "bin/scripts/nofilter.luau",
                "data/0000/saves/slot", "profiles.json", "bin/plugins/extension.asi", "native-cache/store" })
                await Reject(store, new FakeServer { Extra = extra }, "Unsafe or unlisted package entry.");
            using (var changed = await Prepare(store, new FakeServer()))
            {
                File.WriteAllText(store.Engine, "2026.12.15.7");
                Fails<InvalidDataException>(changed.Install, "installed file changed during download");
            }
            Assert(File.ReadAllText(store.Engine) == "2026.12.15.7", "Concurrent changes retained.");
            await Reject(store, new FakeServer(), "Modified original runner.");
            File.WriteAllText(store.Engine, First);
            var launcher = Path.Combine(store.Root, "vint-launcher.exe");
            File.WriteAllText(launcher, "local");
            await Reject(store, new FakeServer(), "Modified launcher.");
            File.WriteAllText(launcher, "Launcher " + First);

            var snapshot = OtherFiles(store);
            using (var rollback = await Prepare(store, new FakeServer(), path =>
                path == store.Engine && File.ReadAllText(path) == Second ? null : File.ReadAllText(path)))
                Fails<InvalidDataException>(rollback.Install, "post-replacement identity check");
            Assert(File.ReadAllText(store.Engine) == First && OtherFiles(store).SequenceEqual(snapshot),
                "Failed validation restores launcher, runner, native files, metadata and removed shaders.");

            var good = new FakeServer { Redirect = Mirror(Second) };
            using (var update = await Prepare(store, good))
            {
                Assert(good.Calls.SequenceEqual(new[] { Api + "latest", PackageUrl(Second), Mirror(Second) }), "Approved download host.");
                update.Install();
            }
            var expected = Contents(Second);
            Assert(expected.All(p => File.ReadAllText(Path.Combine(store.Root, p.Key)) == p.Value) &&
                !File.Exists(Path.Combine(store.Root, "bin/shader-replace/obsolete.dxil")) &&
                !Directory.EnumerateDirectories(store.Root, ".vint-update-*").Any(), "All shipped files updated and staging cleared.");
            Assert(Directory.EnumerateFiles(Path.Combine(store.Root, "backups"), "vint-launcher.exe", SearchOption.AllDirectories)
                .Any(p => File.ReadAllText(p) == "Launcher " + First), "Launcher backup retained.");
            foreach (var name in new[] { "data/0000/saves/slot", "native-cache/store", "cache/pipelines/state", "bin/scripts/nofilter.luau",
                "bin/plugins/extension.asi", "vint.ini", "profiles.json", "bin/shader-replace/example.dxil" })
                Assert(File.ReadAllText(Path.Combine(store.Root, name)) == (name == "profiles.json" ? "{}" : "User file " + name),
                    "User data preserved " + name);
            store.RefreshVersion();
            Assert(store.PackageVersion == Second, "Refresh reads the new package.");
            var partial = InstallFixture();
            File.WriteAllText(partial.Engine, Second);
            await Reject(partial, new FakeServer { Latest = Third, Installed = Metadata(First) }, "Wrong installed tag.");
            await Reject(partial, new FakeServer { Latest = Third, Installed = Metadata(notes: Sums(Second, First)) },
                "Mismatched historical digest.");
            var repeat = new FakeServer { Latest = Third, Installed = Metadata(notes: "") };
            using (var update = await Prepare(partial, repeat)) update.Install();
            Assert(File.ReadAllText(partial.Engine) == Third && repeat.Calls[1] == Api + "tags/v" + Second &&
                File.ReadAllText(Path.Combine(partial.Root, "version.txt")) == Third, "Upgrade from a runner-only installation.");

            var standard = InstallFixture(false);
            File.WriteAllText(standard.Engine, Second);
            var small = new FakeServer();
            using (var update = await Prepare(standard, small)) update.Install();
            Assert(small.Calls.SequenceEqual(new[] { Api + "latest", PackageUrl(Second) }) &&
                Contents(Second).All(p => File.ReadAllText(Path.Combine(standard.Root, p.Key)) == p.Value),
                "An installation without the renderer always receives the full package.");

            // An older launcher installs the smaller package, which has no renderer.
            // The new launcher must finish that at the same version.
            var incomplete = InstallFixture(false);
            foreach (var file in Contents(Second, full: false)) File.WriteAllText(Path.Combine(incomplete.Root, file.Key), file.Value);
            File.Delete(Path.Combine(incomplete.Root, "bin/shader-replace/obsolete.dxil"));
            incomplete.RefreshVersion();
            Assert(!FullRenderer.Enabled(incomplete), "The smaller package has no renderer.");
            using (var update = await Prepare(incomplete, new FakeServer())) update.Install();
            Assert(FullRenderer.Enabled(incomplete) && File.ReadAllText(Path.Combine(incomplete.Root, "data/0000/saves/slot")) == "User file data/0000/saves/slot" &&
                await Prepare(incomplete, new FakeServer()) == null, "The same version is completed once and saves stay in place.");

            foreach (var mixed in new[] { First, Third })
            {
                var split = InstallFixture();
                foreach (var file in Contents(Second).Where(p => !p.Key.StartsWith("bin/native/")))
                    File.WriteAllText(Path.Combine(split.Root, file.Key), file.Value);
                foreach (var file in Contents(mixed).Where(p => p.Key.StartsWith("bin/native/")))
                    File.WriteAllText(Path.Combine(split.Root, file.Key), file.Value);
                split.RefreshVersion();
                using var update = await Prepare(split, new FakeServer());
                if (mixed == Third) Assert(update == null, "Do not downgrade a newer native overlay.");
                else
                {
                    update.Install();
                    Assert(File.ReadAllText(Path.Combine(split.Root, "bin/native/version.txt")) == Second,
                        "Update a stale native overlay even with an up-to-date runner.");
                }
            }
            var interrupted = InstallFixture();
            File.WriteAllText(Path.Combine(interrupted.Root, ".vint-update-pending.txt"), "Previous update");
            await Reject(interrupted, new FakeServer(), "Preserve a recovery note after interruption.");
            var guarded = InstallFixture();
            File.WriteAllText(Path.Combine(guarded.Root, ".vint-root"), "");
            var offline = new FakeServer();
            try { await Prepare(guarded, offline); throw new Exception("Source checkout permitted."); }
            catch (IOException) { Assert(offline.Calls.Count == 0, "No source tree updates."); }
        }

        static async Task VerifyUpdater()
        {
            await VerifyRunnerFiles();
            const string native = @"bin\native\vint-native.exe";
            var direct = InstallFixture();
            File.Delete(direct.Engine);
            var available = new Shell();
            await available.LoadState(direct, direct.Load(), Radeon());
            available.Navigate(Section.Tools);
            Assert(available.RendererPresent && !available.Message.Text.Contains(@"bin\vint.exe") &&
                Find<Button>(available, "CheckRunner").IsEnabled, "Direct works without the compatibility stub.");
            await available.CheckRunnerAsync(false, new FakeServer(), File.ReadAllText);
            Assert(File.ReadAllText(Path.Combine(direct.Root, native)) == "Full renderer " + Second,
                "An intact Direct package can update without the old stub.");
            available.Close();

            var damaged = InstallFixture();
            File.Delete(damaged.Engine);
            File.WriteAllText(Path.Combine(damaged.Root, native), "changed");
            var blocked = new FakeServer();
            try
            {
                using var update = await Prepare(damaged, blocked);
                throw new Exception("A modified renderer cannot stand in for a missing stub.");
            }
            catch (InvalidDataException) { Assert(blocked.Calls.Count == 0, "Check Direct's manifest before networking."); }

            var missing = InstallFixture();
            File.Delete(Path.Combine(missing.Root, native));
            var repair = new Shell();
            await repair.LoadState(missing, missing.Load(), Radeon());
            Assert(!repair.RendererPresent && repair.Message.Text.Contains(native), "The missing file notice names the renderer.");
            repair.Navigate(Section.Tools);
            var ignored = new FakeServer();
            await repair.CheckRunnerAsync(true, ignored, File.ReadAllText);
            Assert(ignored.Calls.Count == 0 && !Find<Button>(repair, "CheckRunner").IsEnabled,
                "A compatibility stub alone does not enable ordinary updates.");
            await repair.CheckRunnerAsync(false, new FakeServer { Latest = First }, File.ReadAllText, downloadRenderer: true);
            Assert(FullRenderer.Enabled(missing), "Download renderer restores a missing binary at the installed version.");
            repair.Close();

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
