using System;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Threading;
using System.Threading.Tasks;

namespace Vint.Launcher
{
    // Native input discovery may hang inside SDL_Init, including on a worker
    // thread. Keep the driver and its lifetime independent of the WPF process.
    internal sealed class PadReader : IDisposable
    {
        const string Sdl = "--launcher-pad-sdl", Xbox = "--launcher-pad-xinput";
        const int ConnectedBit = 1 << 16, SonyBit = 1 << 17, SdlBit = 1 << 18;
        const int TimeoutMs = 2500;
        readonly Controller edges = new Controller(true);
        bool xinputOnly, disabled;
        internal bool Connected { get; private set; }
        internal bool Sony { get; private set; }
        internal bool UsesSdl { get; private set; }
        internal bool Ready => session != null && session.Sample >= 0;

        internal static bool RunChild(string[] args)
        {
            if (args.Length != 1 || (args[0] != Sdl && args[0] != Xbox)) return false;
            if (!Console.IsInputRedirected || !Console.IsOutputRedirected) return true;
            // The parent owns the only write end. An abrupt launcher exit
            // must also release the device, even during driver initialization.
            var input = Console.OpenStandardInput();
            new Thread(() =>
            {
                // With a UTF-8 console .NET opens this pipe with a byte order mark. Only EOF means exit.
                try { while (input.ReadByte() >= 0) { } } catch (IOException) { }
                Environment.Exit(0);
            }) { IsBackground = true }.Start();
            using var pad = new Controller(args[0] == Xbox);
            using var output = new StreamWriter(Console.OpenStandardOutput(), new System.Text.UTF8Encoding(false)) { AutoFlush = true };
            try
            {
                while (true)
                {
                    int sample = (int)pad.Read(Environment.TickCount) | (pad.Connected ? ConnectedBit : 0)
                        | (pad.Sony ? SonyBit : 0) | (pad.UsesSdl ? SdlBit : 0);
                    output.WriteLine(sample.ToString(CultureInfo.InvariantCulture));
                    Thread.Sleep(25);
                }
            }
            catch (IOException) { return true; }
        }

        sealed class Session
        {
            internal Process Process;
            internal volatile int Sample = -1, Last;
        }
        Session session;

        internal static bool Stalled(int now, int last) => unchecked((uint)(now - last)) >= TimeoutMs;

        internal Pad Poll()
        {
            if (disabled) return 0;
            if (session == null)
            {
                var current = new Session { Last = Environment.TickCount };
                var info = new ProcessStartInfo(Assembly.GetExecutingAssembly().Location, xinputOnly ? Xbox : Sdl)
                {
                    UseShellExecute = false, CreateNoWindow = true,
                    RedirectStandardOutput = true, RedirectStandardInput = true
                };
                try
                {
                    current.Process = Process.Start(info) ?? throw new InvalidOperationException("Controller reader did not start.");
                    session = current;
                    current.Process.OutputDataReceived += (_, e) =>
                    {
                        if (!int.TryParse(e.Data, NumberStyles.None, CultureInfo.InvariantCulture, out int sample)) return;
                        current.Sample = sample;
                        current.Last = Environment.TickCount;
                    };
                    current.Process.BeginOutputReadLine();
                }
                catch (Exception e) when (e is Win32Exception || e is IOException || e is InvalidOperationException)
                {
                    Dispose();
                    disabled = true;
                }
                return 0;
            }
            // An STA process wait can pump window messages. Deactivation may
            // release the reader during HasExited. Never use a stale sample or
            // stop a replacement reader in that case.
            var active = session;
            int now = Environment.TickCount;
            bool failed;
            try { failed = Stalled(now, active.Last) || active.Process.HasExited; }
            catch (InvalidOperationException) { failed = true; }
            catch (Win32Exception) { failed = true; }
            if (session != active) return 0;
            if (failed)
            {
                Dispose();
                disabled = xinputOnly;
                xinputOnly = true;
                return 0;
            }
            int value = active.Sample;
            if (value < 0) return 0;
            Connected = (value & ConnectedBit) != 0;
            Sony = (value & SonyBit) != 0;
            UsesSdl = (value & SdlBit) != 0;
            return edges.Edge((Pad)(value & 0xffff), now, Connected);
        }

        public void Dispose()
        {
            var child = session?.Process;
            session = null;
            Connected = Sony = UsesSdl = false;
            edges.Edge(0, Environment.TickCount, false);
            if (child == null) return;
            try { child.StandardInput.Close(); }
            catch (IOException) { } // The helper may already have closed its pipe.
            _ = Task.Run(() =>
            {
                using (child)
                {
                    try { if (!child.WaitForExit(500)) child.Kill(); }
                    catch (InvalidOperationException) { }
                    catch (Win32Exception) { }
                }
            });
        }
    }
}
