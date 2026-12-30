using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;

namespace Vint.Launcher
{
    // Offline installer for the desktop launcher. Never merge a Vint update
    // cache with a runner bundle or use it as a source of executable files.
    public static partial class Vise
    {
        const string Bundle = @"addons\VISE-1.2.2.zip";
        const string Prefix = "VISE-Runner-Bundle-1.2.2-windows-x64/";
        const string Seed = @"vise-scripts\nofilter.luau";
        const string BundleSha = "06f92c6684e45f3eb51930889db33a2e8033fbecb0dd18bd5c2ab4086c249cdd";
        const string SeedSha = "47f89606b9300943b028f3b5bf1adf1f21942a0dc77ea65db5d40464314df885";
        const string Proxy = "xinput1_4.dll";
        const string ProxySha = "f8a26120ae1c9b181015f38b3100db9c3caef97576c24a3360761a4e44a3a9e6";
        const string CoreSha = "a6651556d28a47e885c646d39a0126f80bf26df468030cbd034b14ec56a455a9";

        // VISE 0.5.0 files that changed, as earlier VINT releases installed them.
        // Only an exact match is replaced, so a file the user edited stays.
        static readonly Dictionary<string,string> Earlier = new Dictionary<string,string>(StringComparer.Ordinal)
        {
            ["plugins/vise-luau.asi"] = "381eb7b42e640f5bcc8b5a29455cbe134db13aae390ed5f4a4677a834f2d0761",
            ["plugins/vise-menu.asi"] = "d420f330c89ad503ab2d8bbfb5078db450292d0f11e555eb62227efe3b608717",
            ["plugins/vise-vfs.asi"] = "e3d4ca65801c0f9a030474c01a7645ec146de99e12572854e87c115decfee510",
            ["profiles/1.0.2.1.json"] = "4716aff968e8541f5920d983673c901961a6a1db96353110e928ff70d6bdfa22",
            ["scripts/lib/entity_meta.luau"] = "2b4599ffc681eca96b72038ad486b9e592d6d21a42c7e5a2256a6573f8e03883",
            ["scripts/lib/game_ui_native.luau"] = "38e87b6aecfebcf903c94c7fd07ff3c02a6a5668a2c39e138916405b1fe30478",
            ["scripts/lib/game_ui.luau"] = "160131cbf8a0ae7fd6da53cf7a5c2ef8511b96ded95865476962cbff0d36d752",
            ["scripts/lib/list_menu_helpers.luau"] = "91f236a840787efb1cb57859a88c8787d62fb689e8987f611d54e1f43f19fba9",
            ["scripts/lib/math_helpers.luau"] = "4da881799701c4d0aeecf6af6af8ca2ef6428b0a2a842ce73a131f3ffc33f399",
            ["scripts/lib/npc_director.luau"] = "3d6c59bf15fe44416e90f133b7d8d890b27fc190e04e9f23d7eab473fcdcf341",
            ["scripts/lib/phone_app.luau"] = "5f0320756fe474bed05e099256f447c9eca3358b82ee4210fad8e660e09cc6dd",
            ["scripts/lib/ui_kit_draw.luau"] = "173867fd7590d223b30c53a6334232227b111a2fbd7263630b1b2b3e0d7587ea",
            ["scripts/lib/ui_kit_font.luau"] = "9fff5a08e7a84949ff05ff105773b39c500fdec5daa230e61e4098dce78d7d8e",
            ["scripts/lib/ui_kit_pause.luau"] = "f80d60159afc6b88ace494fd0ca29a035d5baa043017104c5bd45cdbce284856",
            ["scripts/lib/ui_kit.luau"] = "d7ba6f9015b95154caf00e5c3baa26cf24c1f39861671e1ebd5a9c367b6ca843",
            ["scripts/lib/vehicle_helpers.luau"] = "c4d44bd9d50c649b9b84594a0cae7fe2ec69c64a58eeff195b02f9bbe82bb9ce",
            ["scripts/lib/vise_helpers.luau"] = "fefd58a42a5a5e49335fa8a998b1666d52b68c0a21965c5971e5b81fd2e8feb5",
            ["scripts/lib/world_helpers.luau"] = "3eea6b05c2c9ec5d29ef1941827db2155c390348763ec98421b7ca12aafd05b0",
            ["ViceHook.dll"] = "531a82814c1a90b8e08b4ddeae24e07a546ba2901b5073322b9155210981956e",
            ["vise_core.dll"] = "29628e9c740115b4adc17cda8beeaf73d738c59cff14c8867cd890ad94e19089",
            ["vise-bundle.json"] = "19d84f23450390159a0a077c441c86896caf9a100ee93838d27378ff174a842a",
            ["xinput1_4.dll"] = "539808b156bc66ad216337bf502f876e78e6137d894dee915204a5189df49e6b",
        };

        internal static bool HasBundle(string root) => File.Exists(Path.Combine(root, Bundle));

        internal static bool Bundled(string root) => HasBundle(root) || File.Exists(Path.Combine(root, Seed));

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

        // Upstream packs the Kerosene version it was tested with, without its loader and updater.
        internal static byte[] Kerosene(string root)
        {
            using var zip = new ZipArchive(new MemoryStream(Verified(root, Bundle, BundleSha), false), ZipArchiveMode.Read);
            using var input = zip.GetEntry(Prefix + "optional/kerosene.zip").Open();
            using var output = new MemoryStream();
            input.CopyTo(output);
            return output.ToArray();
        }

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

        // A user-edited config or library always takes precedence. Refuse
        // mismatched runtime binaries before writing any part of a new set.
        static bool Required(string name) => name == Proxy || name == "vise_core.dll" ||
            name == "ViceHook.dll" || name == "vise-bundle.json" ||
            name == "plugins/vise-luau.asi" || name == "plugins/vise-menu.asi" ||
            name == "plugins/vise-vfs.asi" || name == "plugins/vise-textures.asi" || name.StartsWith("profiles/", StringComparison.Ordinal);

        static bool Ours(string name, string path, string current)
        {
            string digest = Digest(File.ReadAllBytes(path));
            return digest == current || digest == Earlier[name];
        }

        // VISE 1.x asks GitHub for newer versions and draws a notice in game.
        // VINT ships the version it was tested with, so that stays off unless the user sets it.
        static string Quiet(string ini)
        {
            if (Regex.IsMatch(ini, @"^\s*(update_reminder|check_updates)\s*=", RegexOptions.Multiline)) return ini;
            return new Regex(@"^\[vise\][ \t]*(?=\r?$)", RegexOptions.Multiline).Replace(ini, "$0\r\nupdate_reminder = false", 1);
        }

        public static string Configure(string root, bool enabled)
        {
            root = Path.GetFullPath(root);
            string bin = Path.Combine(root, "bin");
            Paths.CheckOutput(bin);
            if (File.GetAttributes(bin).HasFlag(FileAttributes.ReparsePoint))
                throw new IOException("VISE cannot install through a linked bin folder.");
            string proxy = Target(bin, Proxy);
            string core = Target(bin, "vise_core.dll");
            if (!enabled)
            {
                // Only our reviewed VISE build can be removed. Leave unrelated
                // input libraries and all user settings, plugins and scripts alone.
                bool ourCore = File.Exists(core) && Ours("vise_core.dll", core, CoreSha);
                if (File.Exists(proxy))
                {
                    if (Ours(Proxy, proxy, ProxySha)) File.Delete(proxy);
                    else if (File.Exists(core)) throw new IOException("Unknown XInput and VISE installation. Disable it with its own installer first.");
                }
                if (ourCore) File.Delete(core);
                return "VISE off";
            }

            var archive = Verified(root, Bundle, BundleSha);
            var seed = Verified(root, Seed, SeedSha);
            using var zip = new ZipArchive(new MemoryStream(archive, false), ZipArchiveMode.Read);
            var pending = new List<(string Path, byte[] Data, byte[] Old)>();
            void Plan(string name, byte[] data, bool required)
            {
                string path = Target(bin, name);
                // The Mods page can switch the menu off. Its plugin then waits in .disabled.
                if (name == "plugins/vise-menu.asi" && File.Exists(Target(bin, "plugins/.disabled/vise-menu.asi")))
                {
                    path = Target(bin, "plugins/.disabled/vise-menu.asi");
                    required = false;
                }
                if (Directory.Exists(path)) throw new IOException("A directory blocks the VISE file " + path + ".");
                if (File.Exists(path))
                {
                    byte[] old = File.ReadAllBytes(path);
                    if (old.SequenceEqual(data)) return;
                    if (Earlier.TryGetValue(name, out string earlier) && Digest(old) == earlier) pending.Add((path, data, old));
                    else if (required)
                        throw new IOException("VISE left an existing file untouched. Back it up or uninstall the previous version first. " + path);
                    return;
                }
                pending.Add((path, data, null));
            }

            foreach (var entry in zip.Entries)
            {
                if (!entry.FullName.StartsWith(Prefix, StringComparison.Ordinal)) throw new InvalidDataException("Unexpected VISE layout.");
                string name = entry.FullName.Substring(Prefix.Length);
                bool required = Required(name);
                if (!required && name != "vise.ini" && !name.StartsWith("licenses/", StringComparison.Ordinal)
                    && !name.StartsWith("scripts/lib/", StringComparison.Ordinal) && !name.StartsWith("mods/", StringComparison.Ordinal)
                    && !name.StartsWith("plugins/locales/", StringComparison.Ordinal))
                    continue;
                using var input = entry.Open();
                using var output = new MemoryStream();
                input.CopyTo(output);
                byte[] data = output.ToArray();
                if (name == "vise.ini")
                {
                    data = Encoding.UTF8.GetBytes(Quiet(Encoding.UTF8.GetString(data).Replace("[vise]", "[vise]\r\nenable_overlay = true")));
                    string ini = Target(bin, name);
                    if (File.Exists(ini))
                    {
                        byte[] old = File.ReadAllBytes(ini);
                        string text = Encoding.UTF8.GetString(old), quiet = Quiet(text);
                        if (quiet != text) pending.Add((ini, Encoding.UTF8.GetBytes(quiet), old));
                        continue;
                    }
                }
                Plan(name, data, required);
            }

            // ViceHook reloads plugins on Insert unless told otherwise, and Insert opens the VISE menu.
            // Scroll Lock is what VISE's own installer sets.
            Plan("ViceHook.ini", Encoding.ASCII.GetBytes("[keys]\r\nreload_key=145\r\n"), false);

            bool disabled = File.Exists(Target(bin, "scripts/.disabled/nofilter.luau")) ||
                            File.Exists(Target(bin, "scripts/nofilter.luau.off"));
            if (!disabled) Plan("scripts/nofilter.luau", seed, false);
            // Activate last. A failure puts every file back as it was.
            var undo = new Stack<Action>();
            try
            {
                foreach (var file in pending.OrderBy(item => item.Path == proxy))
                {
                    Directory.CreateDirectory(Path.GetDirectoryName(file.Path));
                    if (file.Old == null)
                    {
                        using var output = new FileStream(file.Path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                        undo.Push(() => File.Delete(file.Path));
                        output.Write(file.Data, 0, file.Data.Length);
                    }
                    else
                    {
                        // Swap whole files, so an interrupted update can always be resumed.
                        string next = file.Path + ".vint-new";
                        File.WriteAllBytes(next, file.Data);
                        undo.Push(() => File.Delete(next));
                        File.Replace(next, file.Path, null);
                        undo.Push(() => File.WriteAllBytes(file.Path, file.Old));
                    }
                    if (!File.ReadAllBytes(file.Path).SequenceEqual(file.Data))
                        throw new IOException("VISE file verification failed for " + file.Path);
                }
            }
            catch
            {
                foreach (var step in undo)
                {
                    try { step(); }
                    catch (IOException) { }
                    catch (UnauthorizedAccessException) { }
                }
                throw;
            }
            return "VISE 1.2.2 verified, ASI / Luau / VFS, No Filter " + (disabled ? "disabled" : "installed");
        }
    }
}
