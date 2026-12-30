# Upscalers

An upscaler lets the game draw fewer pixels and builds the full picture from them, for more
fps. At 100 % it does not raise the fps: it only smooths the edges.

EngineHook has two, under **Upscaler** in the launcher and in the F10 menu: AMD's FSR 4 and
the game's own. Any other one, such as DLSS or XeSS, you add yourself with a separate
program called OptiScaler.

## Why the others are not included

- The game does not have them. It has FSR 4, and OptiScaler works through that: it takes
  over the game's FSR 4 calls and draws with the upscaler you choose.
- OptiScaler and the upscalers' own files get new versions often, and OptiScaler has several
  forks. A copy in our package would soon be old. This way you choose the version, and
  update it without a new EngineHook.
- Each has a licence of its own. EngineHook does not ship them and downloads nothing.

## Add an upscaler

DLSS is the example. For another one only steps 5 and 6 change.

1. In the EngineHook launcher, under Settings > Display, set **Upscaler** to FSR 4 and
   **FSR 4 model** to Auto. Do this first: with INT8 or INT8 Lite the game stops at the
   start with `fsr4-model-own-upscaler`. Then close the launcher.
2. Download OptiScaler and unpack it into a folder of its own:
   https://github.com/optiscaler/OptiScaler/releases
3. Keep a copy of our two files `amd_fidelityfx_loader_dx12.dll` and
   `amd_fidelityfx_upscaler_dx12.dll`: OptiScaler may bring its own. Then copy all files of
   OptiScaler into the folder of `enginehook.exe`.
4. There rename `OptiScaler.dll` to `dxgi.dll`.
5. Add the file of the upscaler, if OptiScaler does not bring it.
   - **DLSS:** you need an NVIDIA RTX card and `nvngx_dlss.dll` from NVIDIA, in the same
     folder and with this name (the button "Download raw file"):
     https://github.com/NVIDIA/DLSS/blob/main/lib/Windows_x86_64/rel/nvngx_dlss.dll
6. Open `OptiScaler.ini` with a text editor and choose the upscaler: find
   `Dx12Upscaler=auto` and write its name in place of `auto`.
   - **DLSS:** `Dx12Upscaler=dlss`
   - **XeSS:** `Dx12Upscaler=xess`
   - **On an AMD or Intel card** also write `Dxgi=false` under `[Spoofing]`. Otherwise
     OptiScaler tells EngineHook that the card is an NVIDIA one.
7. Start the game. F10 shows "Your own upscaler". The Insert key opens OptiScaler's menu,
   which shows the upscaler in use and can change it.

**Render scale** says how many pixels the game draws: with DLSS 67 % is Quality, 50 % is
Performance and 100 % is DLAA. Leave OptiScaler's frame generation off.

## Update it or take it out

To update, replace OptiScaler's files, or the file of the upscaler, with the newer ones.

To take it out, delete OptiScaler's files and the file of the upscaler from the folder of
`enginehook.exe`, put our two `amd_fidelityfx_...` files back, and choose the upscaler again.

## If it does not work

- **The upscaler is greyed out in OptiScaler's menu:** its file is missing. For DLSS,
  `nvngx_dlss.dll` has to be beside `enginehook.exe`, with this exact name.
- **F10 does not show "Your own upscaler":** OptiScaler is not loaded. Look at the name
  `dxgi.dll` and its folder. If both are right, name the file `winmm.dll` instead.
- **The game stops with `fsr4-model-own-upscaler`:** set **FSR 4 model** to Auto (step 1).
- **Linux:** OptiScaler's menu, and some of its shaders, are compiled while the game runs. If
  its log shows shader errors, or it closes the game, install Microsoft's compiler in the
  Proton prefix: `protontricks <app id> d3dcompiler_47`. EngineHook itself does not need it.
- **Anything else:** write `LogToFile=true` in `OptiScaler.ini`, start the game once more,
  and send `OptiScaler.log` together with EngineHook's own log.

## Other FidelityFX files

If you have other FidelityFX DLLs in place of ours (`amd_fidelityfx_loader_dx12.dll` and
`amd_fidelityfx_upscaler_dx12.dll`), put both in a folder and name it in
`data/enginehook-settings.ini`: `fsr4_dll_dir = "D:/my-upscaler"`. This does not work for
OptiScaler, which has to be beside `enginehook.exe`.
