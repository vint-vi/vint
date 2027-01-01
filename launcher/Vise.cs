using System;
using System.IO;
using System.IO.Compression;

namespace Vint.Launcher
{
    // Files from the verified VISE bundle that VINT ships. Nothing here is
    // downloaded, and an edited bundle is refused.
    public static partial class Vise
    {
        const string Bundle = @"addons\VISE-1.2.2.zip";
        const string Prefix = "VISE-Runner-Bundle-1.2.2-windows-x64/";
        const string Seed = @"vise-scripts\nofilter.luau";
        const string BundleSha = "06f92c6684e45f3eb51930889db33a2e8033fbecb0dd18bd5c2ab4086c249cdd";
        const string SeedSha = "47f89606b9300943b028f3b5bf1adf1f21942a0dc77ea65db5d40464314df885";

        internal static bool HasBundle(string root) => File.Exists(Path.Combine(root, Bundle));
        internal static bool HasSeed(string root) => File.Exists(Path.Combine(root, Seed));

        static string Digest(byte[] data) => RunnerAsset.Hash(new MemoryStream(data, false));

        static byte[] Verified(string root, string path, string digest)
        {
            string source = Path.Combine(root, path);
            if (!File.Exists(source)) throw new InvalidDataException("Missing " + path + ". Extract the complete VINT release.");
            byte[] data = File.ReadAllBytes(source);
            if (Digest(data) != digest)
                throw new InvalidDataException("SHA-256 mismatch for " + path + ". Extract a fresh VINT release.");
            return data;
        }

        static byte[] Bundled(string root, string name)
        {
            using var zip = new ZipArchive(new MemoryStream(Verified(root, Bundle, BundleSha), false), ZipArchiveMode.Read);
            return ReadBundleEntry(zip.GetEntry(Prefix + name));
        }

        static byte[] ReadBundleEntry(ZipArchiveEntry entry)
        {
            using var input = entry.Open();
            using var output = new MemoryStream();
            input.CopyTo(output);
            return output.ToArray();
        }

        // Upstream packs the Kerosene version it was tested with, without its loader and updater.
        internal static byte[] Kerosene(string root) => Bundled(root, "optional/kerosene.zip");
        internal static byte[] Menu(string root) => Bundled(root, "plugins/vise-menu.asi");
        internal static byte[] NoFilter(string root) => Verified(root, Seed, SeedSha);

        internal static string Target(string bin, string name)
        {
            string path = bin;
            foreach (string part in name.Split('/'))
            {
                if (part.Length == 0 || part == "." || part == ".." || part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
                    throw new InvalidDataException("Invalid VISE relative path.");
                path = Path.Combine(path, part);
                if ((File.Exists(path) || Directory.Exists(path)) && File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint))
                    throw new IOException("VISE needs a local file or folder at " + path + ".");
            }
            return path;
        }
    }
}
