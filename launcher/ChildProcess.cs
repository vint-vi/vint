using System;
using System.Collections;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.Win32.SafeHandles;

namespace Vint.Launcher
{
    internal static class ChildProcess
    {
        // Give the child actual log files. There is no line-by-line managed pipe
        // or launcher lifetime dependency. Only these three handles are inherited.
        [StructLayout(LayoutKind.Sequential)]
        struct Startup
        {
            public int Size;
            public IntPtr Reserved, Desktop, Title;
            public uint X, Y, Width, Height, CharsX, CharsY, Fill, Flags;
            public ushort Show, ReservedSize;
            public IntPtr ReservedData, Input, Output, Error, Attributes;
        }
        [StructLayout(LayoutKind.Sequential)]
        struct Information
        {
            public IntPtr Process, Thread;
            public int Id, ThreadId;
        }
        [StructLayout(LayoutKind.Sequential)]
        struct Security
        {
            public int Size;
            public IntPtr Descriptor;
            public int Inherit;
        }

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        static extern SafeFileHandle CreateFile(string file, uint access, uint share, ref Security attr, uint mode, uint flags, IntPtr template);

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        static extern bool CreateProcess(string executable, StringBuilder command, IntPtr procAttr, IntPtr threadAttr,
            bool inherit, uint flags, string environment, string directory, ref Startup start, out Information info);
        [DllImport("kernel32.dll", SetLastError = true)]
        static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr bytes);
        [DllImport("kernel32.dll", SetLastError = true)]
        static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr key, IntPtr value, IntPtr bytes, IntPtr old, IntPtr length);
        [DllImport("kernel32.dll")] static extern void DeleteProcThreadAttributeList(IntPtr list);
        [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
        [DllImport("kernel32.dll", SetLastError = true)]
        static extern bool GetExitCodeProcess(SafeWaitHandle process, out int code);

        internal static string EnvironmentBlock(Values vars, bool training = false, bool restart = false)
        {
            var map = new SortedDictionary<string,string>(StringComparer.OrdinalIgnoreCase);
            foreach (DictionaryEntry entry in Environment.GetEnvironmentVariables())
            {
                var name = (string)entry.Key;
                if (name.StartsWith("VINT_", StringComparison.OrdinalIgnoreCase)) continue;
                map[name] = (string)entry.Value;
            }
            foreach (var pair in vars)
            {
                if (!LaunchPlan.Allowed(pair.Key) || pair.Value.Contains('\0'))
                    throw new InvalidDataException("Invalid runtime variable.");
                map[pair.Key] = pair.Value;
            }
            if (restart)
            {
                using var parent = System.Diagnostics.Process.GetCurrentProcess();
                map["VINT_DESKTOP_RESTART"] = parent.Id.ToString();
            }
            if (training)
            {
                // Dedicated working directory. These are never Tools overrides.
                map["LLVM_PROFILE_FILE"] = "personal.profraw";
                map["VINT_PGO_CAPTURE"] = "1";
            }
            // P/Invoke adds the final second NUL.
            return string.Join("\0", map.Select(x => x.Key + "=" + x.Value)) + "\0";
        }

        static FileStream Log(string path) => new FileStream(path, FileMode.CreateNew, FileAccess.Write,
            FileShare.Read | FileShare.Inheritable);

        internal static Task<int> Start(string executable, string arguments, string root, Values vars, string log, bool highPriority = false, bool training = false, Benchmark benchmark = null)
        {
            Paths.CheckOutput(log);
            using var stdout = Log(log);
            using var stderr = Log(log + ".err");
            // EOF immediately if the game ever reads stdin.
            var security = new Security { Size = Marshal.SizeOf(typeof(Security)), Inherit = 1 };
            using var stdin = CreateFile("NUL", 0x80000000, 3, ref security, 3, 0, IntPtr.Zero);
            if (stdin.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error());
            var si = new Startup
            {
                Size = Marshal.SizeOf(typeof(Startup)),
                Flags = 0x100, // STARTF_USESTDHANDLES
                Input = stdin.DangerousGetHandle(),
                Output = stdout.SafeFileHandle.DangerousGetHandle(),
                Error = stderr.SafeFileHandle.DangerousGetHandle()
            };
            var size = IntPtr.Zero;
            InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref size);
            if (size == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
            si.Attributes = Marshal.AllocHGlobal(size);
            var handleList = Marshal.AllocHGlobal(IntPtr.Size * 3);
            bool initialized = false;
            try
            {
                initialized = InitializeProcThreadAttributeList(si.Attributes, 1, 0, ref size);
                if (!initialized) throw new Win32Exception(Marshal.GetLastWin32Error());
                Marshal.Copy(new[] { si.Input, si.Output, si.Error }, 0, handleList, 3);
                if (!UpdateProcThreadAttribute(si.Attributes, 0, new IntPtr(0x20002), handleList, new IntPtr(3 * IntPtr.Size), IntPtr.Zero, IntPtr.Zero))
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                const uint flags = 0x08000000 | 0x00080000 | 0x00000400; // no console, startupinfoex, Unicode
                const uint highPriorityClass = 0x80;
                var line = "\"" + executable + "\" " + arguments;
                var environment = EnvironmentBlock(vars, training, !training && benchmark == null && arguments.StartsWith("run "));
                if (!CreateProcess(executable, new StringBuilder(line), IntPtr.Zero, IntPtr.Zero, true,
                    flags | (highPriority ? highPriorityClass : 0u), environment, root, ref si, out var child))
                {
                    int error = Marshal.GetLastWin32Error();
                    // Retry only a refused creation. CreateProcess may modify its command buffer.
                    if (!highPriority || (error != 5 && error != 1314)) throw new Win32Exception(error);
                    if (!CreateProcess(executable, new StringBuilder(line), IntPtr.Zero, IntPtr.Zero, true,
                        flags, environment, root, ref si, out child))
                        throw new Win32Exception(Marshal.GetLastWin32Error());
                }
                CloseHandle(child.Thread);
                var exit = WaitForExit(child.Process);
                benchmark?.Watch(child.Id);
                return exit;
            }
            finally
            {
                if (initialized) DeleteProcThreadAttributeList(si.Attributes);
                Marshal.FreeHGlobal(handleList);
                Marshal.FreeHGlobal(si.Attributes);
            }
        }

        static async Task<int> WaitForExit(IntPtr handle)
        {
            using var signal = new EventWaitHandle(false, EventResetMode.AutoReset);
            signal.SafeWaitHandle = new SafeWaitHandle(handle, true);
            var completion = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            var wait = ThreadPool.RegisterWaitForSingleObject(signal, (_, _) => completion.TrySetResult(true), null, Timeout.Infinite, true);
            try
            {
                await completion.Task.ConfigureAwait(false);
                if (!GetExitCodeProcess(signal.SafeWaitHandle, out int exit)) throw new Win32Exception(Marshal.GetLastWin32Error());
                return exit;
            }
            finally { wait.Unregister(null); }
        }
    }
}
