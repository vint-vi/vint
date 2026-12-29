using System;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;
using System.Web.Script.Serialization;

namespace Vint.Launcher
{
    // The stable public feed is the trust boundary. Never use an asset name or
    // URL from a release to construct a local path, launch a child or open a ZIP.
    internal sealed class RunnerAsset
    {
        internal const int MaxBytes = 128 * 1024 * 1024;
        internal readonly string Version, Digest;
        internal readonly int Length;
        internal string Name => "vint-v" + Version + "-windows-x64.exe";
        internal string Url => ReleaseFeed.Download(Version, Name);

        internal RunnerAsset(string version, string digest, long length)
        {
            ParseVersion(version);
            if (!Regex.IsMatch(digest ?? "", @"\A[0-9a-f]{64}\z") || length < 1 || length > MaxBytes)
                throw new InvalidDataException("Missing or invalid runner checksum or size.");
            Version = version;
            Digest = digest;
            Length = (int)length;
        }

        internal static System.Version ParseVersion(string value)
        {
            if (!Regex.IsMatch(value ?? "", @"\A[0-9]{4}\.[0-9]{2}\.[0-9]{2}\.[1-9][0-9]{0,4}\z") ||
                !DateTime.TryParseExact(value.Substring(0, 10), "yyyy.MM.dd", CultureInfo.InvariantCulture,
                    DateTimeStyles.None, out var date) || date.Year < 1980 || date.Year > 2107 ||
                !System.Version.TryParse(value, out var version) || version.Revision > 65535)
                throw new InvalidDataException("Invalid VINT release version.");
            return version;
        }

        internal static string Hash(Stream data)
        {
            using var sha = SHA256.Create();
            return BitConverter.ToString(sha.ComputeHash(data)).Replace("-", "").ToLowerInvariant();
        }

        internal void Verify(Stream data)
        {
            if (data.Length != Length || data.Position != 0 || Hash(data) != Digest)
                throw new InvalidDataException("The runner failed its SHA-256 check.");
        }
    }

    internal sealed class ReleaseFeed : IDisposable
    {
        const string Host = "https://git.gtahub.st/";
        const string Api = Host + "api/v1/repos/vint/vint/releases/";
        const int MaxJson = 1024 * 1024;

        internal static string Download(string version, string name) =>
            Host + "vint/vint/releases/download/v" + version + "/" + name;

        readonly HttpClient client;

        internal ReleaseFeed(HttpMessageHandler handler = null)
        {
            client = new HttpClient(handler ?? new HttpClientHandler
            {
                AllowAutoRedirect = false, UseCookies = false, UseDefaultCredentials = false
            });
            client.DefaultRequestHeaders.UserAgent.ParseAdd("VINT-Launcher/1.0");
        }

        public void Dispose() => client.Dispose();

        sealed class Release
        {
            public string tag_name { get; set; }
            public string body { get; set; }
            public bool? draft { get; set; }
            public bool? prerelease { get; set; }
            public Asset[] assets { get; set; }
        }

        sealed class Asset
        {
            public string name { get; set; }
            public string browser_download_url { get; set; }
            public long size { get; set; }
        }

        // The server lists sizes but no hashes. The release notes carry the digest,
        // so the hosts that deliver the files are not trusted with it.
        internal static RunnerAsset Parse(byte[] json)
        {
            if (json.Length > MaxJson) throw new InvalidDataException("Release metadata is too large.");
            var serializer = new JavaScriptSerializer { MaxJsonLength = MaxJson, RecursionLimit = 24 };
            var release = serializer.Deserialize<Release>(new UTF8Encoding(false, true).GetString(json));
            if (release?.draft != false || release.prerelease != false || release.assets == null ||
                release.tag_name?.StartsWith("v", StringComparison.Ordinal) != true)
                throw new InvalidDataException("Expected a stable VINT release.");
            string version = release.tag_name.Substring(1);
            RunnerAsset.ParseVersion(version);
            string name = "vint-v" + version + "-windows-x64.exe";
            var matches = release.assets.Where(a => a?.name == name).ToArray();
            var lines = (release.body ?? "").Split('\n').Select(line => line.TrimEnd('\r'))
                .Where(line => line.EndsWith("  " + name, StringComparison.Ordinal)).ToArray();
            if (matches.Length != 1 || lines.Length != 1 || lines[0].Length != 64 + 2 + name.Length)
                throw new InvalidDataException("No verified Windows x64 runner is available for this release.");
            var asset = new RunnerAsset(version, lines[0].Substring(0, 64), matches[0].size);
            if (matches[0].browser_download_url != asset.Url)
                throw new InvalidDataException("Unexpected runner download location.");
            return asset;
        }

        internal async Task<RunnerAsset> ReleaseAsync(CancellationToken token, string version = null)
        {
            if (version != null) RunnerAsset.ParseVersion(version);
            using var timer = CancellationTokenSource.CreateLinkedTokenSource(token);
            timer.CancelAfter(TimeSpan.FromSeconds(10));
            var url = Api + (version == null ? "latest" : "tags/v" + version);
            var release = Parse(await ReadAsync(url, null, timer.Token).ConfigureAwait(false));
            if (version != null && release.Version != version)
                throw new InvalidDataException("Installed release metadata did not match.");
            return release;
        }

        internal async Task<byte[]> DownloadAsync(RunnerAsset asset, CancellationToken token)
        {
            using var timer = CancellationTokenSource.CreateLinkedTokenSource(token);
            timer.CancelAfter(TimeSpan.FromSeconds(120));
            var data = await ReadAsync(asset.Url, asset.Length, timer.Token).ConfigureAwait(false);
            using var stream = new MemoryStream(data, false);
            asset.Verify(stream);
            return data;
        }

        // The server hands release files to one download host.
        static bool AllowedRedirect(Uri uri) => uri != null && uri.IsAbsoluteUri &&
            uri.Scheme == Uri.UriSchemeHttps && uri.IsDefaultPort && uri.UserInfo == "" && uri.Fragment == "" &&
            uri.Host == "lucia.st" && uri.AbsolutePath.StartsWith("/git/vint/vint/", StringComparison.Ordinal);

        async Task<byte[]> ReadAsync(string url, int? expected, CancellationToken token)
        {
            for (int hop = 0; ; hop++)
            {
                using var request = new HttpRequestMessage(HttpMethod.Get, url);
                request.Headers.Accept.ParseAdd(expected.HasValue ? "application/octet-stream" : "application/json");
                using var response = await client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, token)
                    .ConfigureAwait(false);
                if (response.StatusCode == HttpStatusCode.Found || response.StatusCode == HttpStatusCode.TemporaryRedirect)
                {
                    var next = response.Headers.Location;
                    if (!expected.HasValue || hop >= 1 || !AllowedRedirect(next))
                        throw new InvalidDataException("Unexpected release redirect.");
                    url = next.AbsoluteUri;
                    continue;
                }
                if (response.StatusCode != HttpStatusCode.OK)
                    throw new HttpRequestException("The release server returned HTTP " + (int)response.StatusCode + ".");
                int limit = expected ?? MaxJson;
                long? length = response.Content.Headers.ContentLength;
                if (length > limit || (expected.HasValue && length.HasValue && length != expected))
                    throw new InvalidDataException("Unexpected release size.");
                using var source = await response.Content.ReadAsStreamAsync().ConfigureAwait(false);
                // .NET Framework response streams can ignore ReadAsync cancellation.
                using var cancelRead = token.Register(source.Dispose);
                using var buffer = new MemoryStream(expected ?? 0);
                var block = new byte[65536];
                while (true)
                {
                    int count = await source.ReadAsync(block, 0, block.Length, token).ConfigureAwait(false);
                    if (count == 0) break;
                    if (buffer.Length + count > limit) throw new InvalidDataException("Unexpected release size.");
                    buffer.Write(block, 0, count);
                }
                token.ThrowIfCancellationRequested();
                if (expected.HasValue && buffer.Length != expected)
                    throw new InvalidDataException("Incomplete runner download.");
                // The runner buffer is exactly full. Avoid holding a second copy of it.
                return expected.HasValue ? buffer.GetBuffer() : buffer.ToArray();
            }
        }
    }
}
