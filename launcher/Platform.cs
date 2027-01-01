using System;
using System.ComponentModel;
using System.IO;
using System.Linq;
using System.Management;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;

namespace Vint.Launcher
{
    internal static class Paths
    {
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern SafeFileHandle CreateFile(string name, uint access, uint sharing, IntPtr attr, uint mode, uint flags, IntPtr template);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern uint GetFinalPathNameByHandle(SafeFileHandle handle, StringBuilder path, uint chars, uint flags);

        // File.Exists can silently report a missing marker beyond MAX_PATH.
        // Only add the Windows prefix after resolving relative components.
        internal static string Extended(string full)
        {
            if (full.Length < 260 || full.StartsWith(@"\\?\", StringComparison.Ordinal) ||
                full.StartsWith(@"\\.\", StringComparison.Ordinal)) return full;
            return full.StartsWith(@"\\", StringComparison.Ordinal) ? @"\\?\UNC\" + full.Substring(2) : @"\\?\" + full;
        }

        // Mirror vint-core's marker policy before producing any data. Check both
        // the path as typed and the nearest existing ancestor after junctions.
        internal static void CheckOutput(string name)
        {
            string full = Path.GetFullPath(name);
            CheckMarker(full);
            string ancestor = full;
            while (!Directory.Exists(Extended(ancestor)) && !File.Exists(Extended(ancestor)))
                ancestor = Path.GetDirectoryName(ancestor) ?? throw new DirectoryNotFoundException("Output volume unavailable.");
            using var handle = CreateFile(Extended(ancestor), 0, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero);
            if (handle.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error());
            var path = new StringBuilder(32768);
            var count = GetFinalPathNameByHandle(handle, path, (uint)path.Capacity, 0);
            if (count == 0 || count >= path.Capacity) throw new Win32Exception(Marshal.GetLastWin32Error());
            var resolved = path.ToString();
            if (resolved.StartsWith(@"\\?\UNC\", StringComparison.OrdinalIgnoreCase)) resolved = @"\\" + resolved.Substring(8);
            else if (resolved.StartsWith(@"\\?\", StringComparison.OrdinalIgnoreCase)) resolved = resolved.Substring(4);
            if (!string.Equals(ancestor, resolved, StringComparison.OrdinalIgnoreCase)) CheckMarker(resolved);
        }

        static void CheckMarker(string folder)
        {
            for (var dir = folder; dir != null; dir = Path.GetDirectoryName(dir))
                if (File.Exists(Extended(Path.Combine(dir, ".vint-root"))))
                    throw new IOException("Run the packaged launcher outside the source tree. Select output paths outside the repository.");
        }
    }

    internal sealed class Hardware
    {
        internal string DriverVersion = "";
        internal string Gpu = "Unknown GPU", Cpu = "Unknown CPU";
        internal int Width = 1920, Height = 1080, Threads = Environment.ProcessorCount, Ram, Vram;
        internal bool Hdr;
        internal bool Amd => Regex.IsMatch(Gpu, "AMD|Radeon", RegexOptions.IgnoreCase);
        internal bool Low => Vram < 10 || Ram < 15 || Regex.IsMatch(Gpu, @"RX\s*\d{4}\s*M\b|Radeon\s*\d{3}M|8\d0M", RegexOptions.IgnoreCase);
        internal string Generation => Regex.IsMatch(Gpu, @"RX\s*9\d{3}") ? "RDNA4"
            : Regex.IsMatch(Gpu, @"RX\s*7\d{3}") ? "RDNA3"
            : Regex.IsMatch(Gpu, @"RX\s*6\d{3}") ? "RDNA2"
            : Regex.IsMatch(Gpu, @"Radeon\s*(8\d{2}0S|8\d0M)") ? "RDNA3.5" : "Other";
        internal string Series => Generation == "RDNA4" ? "RX 9000" :
            Generation.StartsWith("RDNA3") ? "RX 7000" : Generation == "RDNA2" ? "RX 6000" : "Other";

        [DllImport("user32.dll")] static extern int GetSystemMetrics(int index);
        [DllImport("kernel32.dll")] static extern bool GlobalMemoryStatusEx([In, Out] byte[] buffer);
        [DllImport("user32.dll")] static extern int GetDisplayConfigBufferSizes(uint flags, out uint paths, out uint modes);
        [DllImport("user32.dll")] static extern int QueryDisplayConfig(uint flags, ref uint p, [Out] byte[] paths, ref uint m, [Out] byte[] modes, IntPtr topology);
        [DllImport("user32.dll")] static extern int DisplayConfigGetDeviceInfo([In, Out] byte[] packet);

        // QDC_ONLY_ACTIVE_PATHS without virtual mode indices. A source
        // mode starts at byte 16 of DISPLAYCONFIG_MODE_INFO, with its
        // desktop position at +12. The primary source is always at (0,0).
        internal static bool PrimarySource(byte[] modes, uint count, uint index)
        {
            if (index >= count || index >= modes.Length / 64) return false;
            int start = (int)index * 64;
            return BitConverter.ToUInt32(modes, start) == 1
                && BitConverter.ToInt32(modes, start + 28) == 0
                && BitConverter.ToInt32(modes, start + 32) == 0;
        }

        internal void ReadDisplay()
        {
            Width = Math.Max(GetSystemMetrics(0), 1);
            Height = Math.Max(GetSystemMetrics(1), 1);
            Hdr = false;
            const int activePaths = 2;
            if (GetDisplayConfigBufferSizes(activePaths, out uint nPaths, out uint nModes) != 0) return;
            var paths = new byte[nPaths * 72];
            var modes = new byte[nModes * 64];
            if (QueryDisplayConfig(activePaths, ref nPaths, paths, ref nModes, modes, IntPtr.Zero) != 0) return;
            for (int i = 0; i < nPaths; i++)
            {
                if (!PrimarySource(modes, nModes, BitConverter.ToUInt32(paths, i * 72 + 12))) continue;
                // Windows 11 24H2 distinguishes WCG-only from HDR.
                var detail = new byte[36];
                detail[0] = 15; // DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2
                detail[4] = 36;
                Array.Copy(paths, i * 72 + 20, detail, 8, 12);
                if (DisplayConfigGetDeviceInfo(detail) == 0)
                {
                    Hdr = BitConverter.ToUInt32(detail, 32) == 2; // activeColorMode HDR
                    return;
                }
                var query = new byte[32];
                query[0] = 9; // DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO
                query[4] = 32;
                Array.Copy(paths, i * 72 + 20, query, 8, 12);
                if (DisplayConfigGetDeviceInfo(query) == 0 && (query[20] & 2) != 0) { Hdr = true; return; }
            }
        }

        internal static Hardware Detect()
        {
            var hw = new Hardware();
            hw.ReadDisplay();
            var status = new byte[64];
            status[0] = 64;
            if (GlobalMemoryStatusEx(status)) hw.Ram = Gigabytes(BitConverter.ToUInt64(status, 8));
            using (var cpu = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\CentralProcessor\0"))
                hw.Cpu = (cpu?.GetValue("ProcessorNameString") as string)?.Trim() ?? hw.Cpu;
            // WMI identifies attached adapters. Its AdapterRAM is only 32 bits,
            // so prefer the matching driver's 64-bit memory value.
            try
            {
                using var query = new ManagementObjectSearcher("SELECT Name, AdapterRAM, DriverVersion FROM Win32_VideoController");
                query.Options.Timeout = TimeSpan.FromSeconds(3);
                using var adapters = query.Get();
                foreach (ManagementObject gpu in adapters)
                {
                    using (gpu)
                    {
                        var name = gpu["Name"] as string;
                        if (string.IsNullOrWhiteSpace(name)) continue;
                        bool discrete = Regex.IsMatch(name, "AMD|Radeon|Intel.*Arc", RegexOptions.IgnoreCase)
                            && !name.EndsWith("Graphics", StringComparison.OrdinalIgnoreCase);
                        if (hw.Gpu != "Unknown GPU" && !discrete) continue;
                        hw.Gpu = name.Trim();
                        hw.DriverVersion = gpu["DriverVersion"] as string ?? "";
                        hw.Vram = Gigabytes(Convert.ToUInt64(gpu["AdapterRAM"] ?? 0));
                        if (discrete) break;
                    }
                }
            }
            catch (Exception e) when (e is InvalidOperationException || e is ManagementException || e is COMException || e is UnauthorizedAccessException) { }
            using var drivers = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}");
            if (drivers == null) return hw;
            bool fallback = hw.Gpu == "Unknown GPU";
            foreach (var key in drivers.GetSubKeyNames().Where(name => Regex.IsMatch(name, @"^\d+$")))
            {
                using var driver = drivers.OpenSubKey(key);
                if (!(driver?.GetValue("DriverDesc") is string name) ||
                    (!fallback && !string.Equals(name, hw.Gpu, StringComparison.OrdinalIgnoreCase))) continue;
                var raw = driver.GetValue("HardwareInformation.qwMemorySize");
                int gb = raw is long v && v > 0 ? Gigabytes((ulong)v) :
                    raw is byte[] b && b.Length >= 8 ? Gigabytes(BitConverter.ToUInt64(b, 0)) : 0;
                if (gb <= hw.Vram) continue;
                hw.Gpu = name; hw.Vram = gb;
                if (fallback || hw.DriverVersion.Length == 0) hw.DriverVersion = driver.GetValue("DriverVersion") as string ?? "";
            }
            return hw;
        }

        static int Gigabytes(ulong bytes) => (int)Math.Round(bytes / 1073741824.0);

        [StructLayout(LayoutKind.Sequential)]
        struct InputDevice { public IntPtr Handle; public uint Type; }

        [DllImport("user32.dll")] static extern uint GetRawInputDeviceList([Out] InputDevice[] list, ref uint count, uint size);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern uint GetRawInputDeviceInfo(IntPtr handle, uint command, StringBuilder path, ref uint count);

        internal static bool DualSensePresent()
        {
            uint count = 0;
            uint size = (uint)Marshal.SizeOf(typeof(InputDevice));
            if (GetRawInputDeviceList(null, ref count, size) != 0 || count == 0) return false;
            var list = new InputDevice[count];
            if (GetRawInputDeviceList(list, ref count, size) == uint.MaxValue) return false;
            foreach (var device in list)
            {
                if (device.Type != 2) continue; // HID
                var path = new StringBuilder(1024);
                var n = (uint)path.Capacity;
                if (GetRawInputDeviceInfo(device.Handle, 0x20000007, path, ref n) == uint.MaxValue) continue;
                if (Regex.IsMatch(path.ToString(), @"VID[_&](0002)?054C[_&]PID[_&](0CE6|0DF2)", RegexOptions.IgnoreCase)) return true;
            }
            return false;
        }
    }
}
