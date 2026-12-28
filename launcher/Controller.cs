using System;
using System.Runtime.InteropServices;

[assembly: DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory | DllImportSearchPath.System32)]

namespace Vint.Launcher
{
    // Positions shared by SDL (including DualSense over USB/Bluetooth) and XInput.
    [Flags]
    internal enum Pad
    {
        Up=1, Down=2, Left=4, Right=8, Start=16, Back=32,
        Prev=256, Next=512, Select=4096, Cancel=8192, Delete=16384, Search=32768
    }

    internal sealed class Controller : IDisposable
    {
        const string SDL = @"bin\SDL3.dll";
        [DllImport(SDL)] static extern void SDL_SetMainReady();
        [DllImport(SDL)] static extern byte SDL_Init(uint flags);
        [DllImport(SDL)] static extern void SDL_Quit();
        [DllImport(SDL)] static extern void SDL_UpdateGamepads();
        [DllImport(SDL)] static extern void SDL_SetGamepadEventsEnabled(byte enabled);
        [DllImport(SDL)] static extern void SDL_SetJoystickEventsEnabled(byte enabled);
        [DllImport(SDL)] static extern IntPtr SDL_GetGamepads(out int count);
        [DllImport(SDL)] static extern void SDL_free(IntPtr list);
        [DllImport(SDL)] static extern IntPtr SDL_OpenGamepad(uint id);
        [DllImport(SDL)] static extern void SDL_CloseGamepad(IntPtr pad);
        [DllImport(SDL)] static extern byte SDL_GamepadConnected(IntPtr pad);
        [DllImport(SDL)] static extern byte SDL_GetGamepadButton(IntPtr pad, int button);
        [DllImport(SDL)] static extern short SDL_GetGamepadAxis(IntPtr pad, int axis);
        [DllImport(SDL)] static extern int SDL_GetGamepadType(IntPtr pad);

        [StructLayout(LayoutKind.Explicit, Size=16)]
        struct State
        {
            [FieldOffset(4)] public ushort Buttons;
            [FieldOffset(8)] public short X;
            [FieldOffset(10)] public short Y;
        }
        [DllImport("xinput1_4.dll"), DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
        static extern int XInputGetState(int index, out State state);
        internal static readonly Pad[] Buttons = { Pad.Select, Pad.Cancel, Pad.Delete, Pad.Search,
            Pad.Back, 0, Pad.Start, 0, 0, Pad.Prev, Pad.Next, Pad.Up, Pad.Down, Pad.Left, Pad.Right };
        IntPtr device;
        bool sdl, fallback, neutral;
        int nextScan, repeat;
        Pad last;
        internal bool UsesSdl => sdl;
        internal bool Sony { get; private set; }
        internal bool Connected { get; private set; }

        internal static Pad Stick(int x, int y) => Math.Max(Math.Abs(x), Math.Abs(y)) < 17000 ? 0 :
            Math.Abs(x) > Math.Abs(y) ? (x < 0 ? Pad.Left : Pad.Right) : (y < 0 ? Pad.Up : Pad.Down);

        internal Controller(bool xinputOnly = false) { fallback = xinputOnly; }

        internal Pad Read(int now)
        {
            if (!sdl && !fallback)
            {
                try
                {
                    SDL_SetMainReady();
                    sdl = SDL_Init(0x2000) != 0;
                    if (sdl)
                    {
                        SDL_SetGamepadEventsEnabled(0);
                        SDL_SetJoystickEventsEnabled(0);
                    }
                }
                catch (Exception e) when (e is DllNotFoundException || e is BadImageFormatException || e is EntryPointNotFoundException)
                { Dispose(); }
                fallback = !sdl;
            }
            if (!Connected && nextScan != 0 && unchecked(now - nextScan) < 0) return 0;
            if (sdl)
            {
                SDL_UpdateGamepads();
                if (device != IntPtr.Zero && SDL_GamepadConnected(device) == 0)
                {
                    SDL_CloseGamepad(device);
                    device = IntPtr.Zero;
                    neutral = false;
                }
                if (device == IntPtr.Zero)
                {
                    var ids = SDL_GetGamepads(out int count);
                    try
                    {
                        for (int i=0; i<count && device == IntPtr.Zero; i++)
                            device = SDL_OpenGamepad((uint)Marshal.ReadInt32(ids, i*4));
                    }
                    finally { SDL_free(ids); }
                }
                if (device != IntPtr.Zero)
                {
                    Connected = true;
                    int type = SDL_GetGamepadType(device);
                    Sony = type >= 4 && type <= 6;
                    var held = Stick(SDL_GetGamepadAxis(device,0), SDL_GetGamepadAxis(device,1));
                    for (int i=0; i<Buttons.Length; i++)
                        if (SDL_GetGamepadButton(device,i) != 0) held |= Buttons[i];
                    return held;
                }
            }
            for (int i=0; i<4; i++)
                if (XInputGetState(i, out var state) == 0)
                {
                    Connected = true;
                    Sony = false;
                    return (Pad)state.Buttons | Stick(state.X,-state.Y);
                }
            Connected = false;
            nextScan = unchecked(now + 750);
            return 0;
        }

        internal Pad Edge(Pad held, int now, bool connected)
        {
            if (!connected || held == 0) neutral = connected;
            Pad pressed = held & ~last;
            if (held != last) repeat = unchecked(now + 370);
            else if (unchecked(now - repeat) >= 0)
            {
                pressed = held & (Pad.Up | Pad.Down | Pad.Left | Pad.Right);
                repeat = unchecked(now + 95);
            }
            last = held;
            return neutral ? pressed : 0;
        }

        public void Dispose()
        {
            if (device != IntPtr.Zero) SDL_CloseGamepad(device);
            if (sdl) SDL_Quit();
            device = IntPtr.Zero;
            sdl = neutral = Connected = false;
            nextScan = 0;
        }
    }
}
