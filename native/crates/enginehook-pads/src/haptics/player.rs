//! Shared-mode WASAPI playback. No default-device fallback. The first two
//! controller channels are speakers and must remain silent.

use super::{AUDIO, BACKLOG, CAPTURING, RATE, STOPPING, gain_from_env, interleave};
use std::sync::atomic::Ordering;
use std::time::Duration;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE, IAudioClient, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::CoUninitialize;
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::core::GUID;

/// `PKEY_Device_FriendlyName`.
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};
/// Buffer asked of WASAPI and how full we keep it (100 ns units / frames).
const BUFFER_HNS: i64 = 400_000;
const TARGET_FRAMES: u32 = RATE / 1000 * 25;
/// `WAVE_FORMAT_IEEE_FLOAT` and `WAVE_FORMAT_EXTENSIBLE`.
const FLOAT_TAG: u16 = 3;
const EXTENSIBLE_TAG: u16 = 0xfffe;
/// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT`.
const FLOAT_SUBTYPE: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

fn wait_for_retry() {
    // HID changes and shutdown wake this wait. A wake that arrived during
    // the probe also counts, so a newly plugged pad gets another try now.
    if !STOPPING.load(Ordering::Acquire) {
        std::thread::park_timeout(Duration::from_secs(3));
    }
}

#[test]
fn reconnect_during_a_probe_wakes_the_retry() {
    let worker = std::thread::spawn(|| {
        let started = std::time::Instant::now();
        wait_for_retry();
        started.elapsed()
    });
    worker.thread().unpark();
    assert!(worker.join().unwrap() < Duration::from_secs(2));
}

pub(super) fn run() {
    // SAFETY: this worker owns all COM objects and drops them before CoUninitialize.
    if let Err(e) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok() {
        tracing::warn!(%e, "USB haptics: COM unavailable");
        return;
    }
    let gain = gain_from_env();
    let mut announced = false;
    while !STOPPING.load(Ordering::Acquire) {
        // SAFETY: probes use only the COM apartment of this thread.
        match unsafe { find() } {
            Ok(Some((device, name))) => {
                announced = false;
                // SAFETY: the selected device remains alive throughout the call.
                if let Err(error) = unsafe { play(&device, &name, gain) }
                    && !STOPPING.load(Ordering::Acquire)
                {
                    tracing::warn!(%error, "USB haptics: playback stopped, retrying");
                }
            }
            Ok(None) if !announced => {
                tracing::info!("USB haptics waiting for a four-channel 48 kHz DualSense audio endpoint");
                announced = true;
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "USB haptics: could not list audio endpoints"),
        }
        wait_for_retry();
    }
    // SAFETY: matching the successful initialization above.
    unsafe { CoUninitialize() };
}

/// Whether an endpoint name is the controller's.
pub(super) fn is_dualsense(name: &str) -> bool {
    name.contains("DualSense") || name.contains("Wireless Controller")
}

/// Picks the first matching DualSense candidate whose probed channel count
/// is 4, skipping non-DualSense endpoints and any candidate whose probe
/// fails (e.g. a stale or asleep Bluetooth "Wireless Controller" endpoint).
pub(super) fn select_endpoint<D, E, I, F>(
    candidates: I,
    mut probe_channels: F,
) -> Option<(D, String)>
where
    I: IntoIterator<Item = (D, String)>,
    F: FnMut(&D, &str) -> Result<u16, E>,
    E: std::fmt::Display,
{
    for (device, name) in candidates {
        if !is_dualsense(&name) {
            continue;
        }
        match probe_channels(&device, &name) {
            Ok(4) => return Some((device, name)),
            Ok(channels) => {
                tracing::debug!(
                    name,
                    channels,
                    "haptics: skipping non-4-channel controller endpoint"
                );
            }
            Err(error) => {
                tracing::debug!(name, %error, "haptics: skipping unavailable controller endpoint");
            }
        }
    }
    None
}

/// The mixer and shared-mode endpoint must have the same clock. Report no
/// usable channels at other rates so a later eligible endpoint can still win.
fn mixer_channels(channels: u16, rate: u32) -> u16 {
    if rate == RATE { channels } else { 0 }
}

#[test]
fn only_four_channel_endpoints_at_the_mixer_rate_can_start() {
    let candidate = |rate| (rate, "Speakers (DualSense Wireless Controller)".to_owned());
    let probe = |&rate: &u32, _: &str| Ok::<_, &'static str>(mixer_channels(4, rate));
    let rejected = [candidate(44_100), candidate(96_000)];
    assert!(select_endpoint(rejected, probe).is_none());
    assert_eq!(
        select_endpoint([candidate(44_100), candidate(48_000)], probe),
        Some(candidate(48_000))
    );
    assert_ne!(mixer_channels(2, RATE), 4);
}

/// The controller's endpoint: a render endpoint by its name, with 4 channels at 48 kHz.
unsafe fn find() -> windows::core::Result<Option<(IMMDevice, String)>> {
    // SAFETY: COM calls with parameters built here; the property and the
    // mix format are read, then freed.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let count = list.GetCount()?;
        let mut candidates = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(device) = list.Item(i) else {
                continue;
            };
            let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
                continue;
            };
            let Ok(mut value) = store.GetValue(&FRIENDLY_NAME) else {
                continue;
            };
            let inner = &value.Anonymous.Anonymous;
            let name = if inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null() {
                inner.Anonymous.pwszVal.to_string().unwrap_or_default()
            } else {
                String::new()
            };
            let _ = PropVariantClear(&mut value);
            candidates.push((device, name));
        }
        Ok(select_endpoint(candidates, |device, _| {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            if format.is_null() {
                return Ok(0);
            }
            let channels = mixer_channels((*format).nChannels, (*format).nSamplesPerSec);
            CoTaskMemFree(Some(format as *const _));
            Ok::<u16, windows::core::Error>(channels)
        }))
    }
}

/// Release the USB channel selection on all exits, including device loss.
struct Playback<'a>(&'a IAudioClient);

impl Drop for Playback<'_> {
    fn drop(&mut self) {
        CAPTURING.store(false, Ordering::Release);
        // SAFETY: the running client is still held by play on this thread.
        let _ = unsafe { self.0.Stop() };
    }
}

const PCM_SUBTYPE: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

unsafe fn play(device: &IMMDevice, name: &str, gain: f32) -> windows::core::Result<()> {
    // SAFETY: the render buffer is accessed only between GetBuffer and
    // ReleaseBuffer and only in the verified four-channel sample format.
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = client.GetMixFormat()?;
        if format.is_null() {
            return Ok(());
        }
        let f = *format;
        let extended = f.wFormatTag == EXTENSIBLE_TAG && f.cbSize >= 22;
        let subtype = extended.then(|| {
            (format as *const u8)
                .add(24)
                .cast::<GUID>()
                .read_unaligned()
        });
        let float = f.wFormatTag == FLOAT_TAG || subtype == Some(FLOAT_SUBTYPE);
        let pcm = f.wFormatTag == 1 || subtype == Some(PCM_SUBTYPE);
        let bits = f.wBitsPerSample;
        let rate = f.nSamplesPerSec;
        let channels = usize::from(f.nChannels);
        // Check the newly activated client's format again. Windows can
        // change it between discovery and playback. Leave grip rumble on
        // unless the output can consume the mix without resampling.
        if mixer_channels(f.nChannels, rate) != 4
            || !(float && bits == 32 || pcm && bits == 16)
            || f.nBlockAlign != bits / 8 * 4
        {
            CoTaskMemFree(Some(format as *const _));
            tracing::warn!(channels, bits, rate, "USB haptics: unsupported mix format");
            return Ok(());
        }
        let result = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, BUFFER_HNS, 0, format, None);
        CoTaskMemFree(Some(format as *const _));
        result?;
        let target = TARGET_FRAMES.min(client.GetBufferSize()?);
        let render: IAudioRenderClient = client.GetService()?;
        let mut frames = vec![[0.0; 2]; target as usize];
        let mut mixed = vec![0.0; target as usize * channels];
        if STOPPING.load(Ordering::Acquire) {
            return Ok(());
        }
        client.Start()?;
        let _active = Playback(&client);
        let mut cursor = AUDIO.tail();
        CAPTURING.store(true, Ordering::Release);
        tracing::info!(
            name,
            gain,
            rate,
            bits,
            "USB haptics playing on controller channels 3 and 4"
        );
        while !STOPPING.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(3));
            if STOPPING.load(Ordering::Acquire) {
                break;
            }
            // Poll even when there are no samples to notice an unplug during silence.
            let padding = client.GetCurrentPadding()?;
            if padding >= target {
                continue;
            }
            let want = (target - padding) as usize;
            let got = AUDIO.pop(&mut cursor, BACKLOG, &mut frames[..want]);
            if got == 0 {
                continue;
            }
            let out = &mut mixed[..got * channels];
            interleave(&frames[..got], gain, channels, out);
            let data = render.GetBuffer(got as u32)?;
            if float {
                std::ptr::copy_nonoverlapping(out.as_ptr(), data.cast::<f32>(), out.len());
            } else {
                let data = std::slice::from_raw_parts_mut(data.cast::<i16>(), out.len());
                for (d, &s) in data.iter_mut().zip(out.iter()) {
                    *d = (s * 32767.0) as i16;
                }
            }
            render.ReleaseBuffer(got as u32, 0)?;
        }
        Ok(())
    }
}
