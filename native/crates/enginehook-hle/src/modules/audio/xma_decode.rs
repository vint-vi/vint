use std::time::Duration;

use super::*;

pub(super) fn pump(context: Context, voice: &mut Voice) {
    let size = context.field(0, 22, 5);
    if size == 0 {
        return;
    }
    while context.field(1, 31, 1) == 1 {
        for _ in 0..8 {
            if voice.pcm.len() >= SAMPLES_PER_BLOCK || !decode(context, voice) {
                break;
            }
        }
        if voice.pcm.is_empty() || (voice.pcm.len() < SAMPLES_PER_BLOCK && !voice.ended) {
            return;
        }
        let write = context.field(0, 27, 5) % size;
        let address = context.get(7) as usize + write as usize * BLOCK_BYTES;
        let Some(out) = heap_bytes(address as u32, BLOCK_BYTES) else {
            return;
        };
        for pair in out.as_chunks_mut::<2>().0 {
            let sample = voice.pcm.pop_front().unwrap_or(0);
            voice.trace.peak = voice.trace.peak.max(sample.saturating_abs());
            pair.copy_from_slice(&sample.to_le_bytes());
        }
        voice.trace.produced += SAMPLES_PER_BLOCK / context.channels();
        let write = (write + 1) % size;
        context.set_field(0, 27, 5, write);
        if write == context.field(9, 0, 5) % size {
            context.set_field(1, 31, 1, 0);
        }
    }
}

pub(super) fn decode(context: Context, voice: &mut Voice) -> bool {
    let valid = context.field(0, 20, 2);
    if voice.ended {
        if valid == 0 {
            return false;
        }
        voice.ended = false;
        if context.field(2, 26, 5) == INPUT_INVALID {
            context.set_field(2, 26, 6, 0);
        }
    }
    let channels = context.channels();
    let mut current = context.field(4, 31, 1);
    if valid & (1 << current) == 0 {
        if valid & (1 << (1 - current)) == 0 {
            if let Some(decoder) = &mut voice.decoder
                && !save_carry(context, decoder)
            {
                let mut tail = Vec::new();
                decoder.flush(&mut tail);
                voice.pcm.extend(tail);
            }
            voice.ended = true;
            voice.trace.ended_ms = Some(voice.trace.since.elapsed().as_millis());
            context.set_field(2, 26, 5, INPUT_INVALID);
            context.set_field(2, 31, 1, 1);
            return !voice.pcm.is_empty();
        }
        current = 1 - current;
        context.set_field(4, 31, 1, current);
        context.set_field(2, 0, 26, 0);
    }
    let (address, packets) = match current {
        0 => (context.get(5), context.field(0, 0, 12)),
        _ => (context.get(6), context.field(1, 0, 12)),
    };
    let Some(data) = heap_bytes(address & !0x7ff, packets as usize * xma::PACKET_BYTES) else {
        context.set_field(0, 20 + current, 1, 0);
        return true;
    };
    let mut at = context.field(2, 0, 26) as usize;
    if at < 32 {
        at = 32 + xma::packet(data, 0).map_or(0, |p| p.first_frame_bit as usize);
    }
    let Some(frame) = xma::read_frame(data, at) else {
        context.set_field(0, 20 + current, 1, 0);
        return true;
    };
    let decoder = voice.decoder.get_or_insert_with(|| xma::Decoder::new(channels, rate(context)));
    let mut pcm = Vec::with_capacity(xma::FRAME_SAMPLES * channels);
    voice.trace.frames += 1;
    enginehook_telemetry::count!(XMA_FRAMES_DECODED);
    if let Err(e) = decoder.decode(&frame.data, frame.bits, &mut pcm) {
        voice.trace.bad_frames += 1;
        if voice.trace.bad_frames <= 2 {
            tracing::debug!(
                at,
                bits = frame.bits,
                head = ?&frame.data[..frame.data.len().min(8)],
                %e,
                "XMA frame did not decode"
            );
        }
    }
    let mut next = frame.next.unwrap_or(0);
    let loops = context.field(0, 12, 8);
    let loop_end = context.field(4, 0, 26) as usize;
    let ends_loop = loop_end != 0
        && (frame.start == loop_end
            || (frame.start < loop_end && frame.next.is_none_or(|n| loop_end < n)));
    let looping = loops > 0 && ends_loop;
    if looping {
        let keep = (context.field(1, 12, 2) as usize + 1) * xma::SUBFRAME_SAMPLES * channels;
        pcm.truncate(keep);
        next = context.field(3, 0, 26) as usize;
        if loops != 255 {
            context.set_field(0, 12, 8, loops - 1);
        }
    }
    let skip = (voice.skip * channels).min(pcm.len());
    voice.skip -= skip / channels;
    voice.pcm.extend(&pcm[skip..]);
    if looping {
        voice.skip = context.field(1, 17, 3) as usize * xma::SUBFRAME_SAMPLES;
    }
    if next == 0 {
        context.set_field(0, 20 + current, 1, 0);
    }
    context.set_field(2, 0, 26, next as u32);
    true
}

#[cfg(feature = "diagnostics")]
pub(super) fn dump_input(index: u32, context: Context) {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let Some(dir) = std::env::var_os("ENGINEHOOK_XMA_DUMP") else {
        return;
    };
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if n >= 32 {
        return;
    }
    let dir = std::path::PathBuf::from(dir);
    let words: Vec<u8> = (0..16).flat_map(|w| context.get(w).to_le_bytes()).collect();
    let input = heap_bytes(
        context.get(5) & !0x7ff,
        context.field(0, 0, 12) as usize * xma::PACKET_BYTES,
    );
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(format!("{n:02}-{index}.ctx")), words);
    let _ = std::fs::write(dir.join(format!("{n:02}-{index}.xma")), input.unwrap_or_default());
}

#[cfg(feature = "diagnostics")]
pub(crate) fn voice_log_ms() -> Option<u128> {
    static MS: OnceLock<Option<u128>> = OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("ENGINEHOOK_VOICE_LOG")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|&ms| ms > 0)
    })
}

#[cfg(feature = "diagnostics")]
pub(super) fn voice_log(xma: &Xma) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let Some(ms) = voice_log_ms() else {
        return;
    };
    let mut last = lock(&LAST);
    if last.is_some_and(|t| t.elapsed().as_millis() < ms) {
        return;
    }
    *last = Some(Instant::now());
    drop(last);
    for (index, slot) in xma.voices.iter().enumerate() {
        let Some(context) = xma.context(index as u32) else {
            continue;
        };
        let voice = lock(slot);
        let Some(voice) = voice.as_ref() else {
            continue;
        };
        let taken = voice.trace.taken * SAMPLES_PER_BLOCK / context.channels();
        tracing::info!(
            index,
            ms = voice.trace.since.elapsed().as_millis(),
            produced = voice.trace.produced,
            taken,
            read_bit = context.field(2, 0, 26),
            ended = voice.ended,
            "XMA voice position"
        );
    }
}

/// Shortest and longest sleep of the decoder while a voice has output room.
pub(super) const MIN_WAIT: Duration = Duration::from_millis(2);
pub(super) const MAX_WAIT: Duration = Duration::from_millis(20);
/// Sleep for a voice whose output is drained: one 256-frame audio tick at
/// 48 kHz, the pace the title consumes at.
pub(super) const DRAINED_WAIT: Duration = Duration::from_micros(5_333);

/// How long the decoder may sleep for one voice with output room (pure):
/// half of the audio it has buffered ahead of the title, within
/// [`MIN_WAIT`]..[`MAX_WAIT`]; [`DRAINED_WAIT`] when nothing is buffered.
pub(super) fn refill_wait(buffered_blocks: u32, channels: usize, rate: u32) -> Duration {
    if buffered_blocks == 0 {
        return DRAINED_WAIT;
    }
    let frames = u64::from(buffered_blocks) * (SAMPLES_PER_BLOCK / channels.max(1)) as u64;
    let half = Duration::from_micros(frames * 1_000_000 / u64::from(rate.max(1)) / 2);
    half.clamp(MIN_WAIT, MAX_WAIT)
}

pub(super) fn wake_decoder() {
    static DECODER: OnceLock<std::thread::Thread> = OnceLock::new();
    DECODER
        .get_or_init(|| {
            let priority = std::env::var("ENGINEHOOK_XMA_PRIORITY")
                .ok()
                .and_then(|v| v.trim().parse::<i32>().ok())
                .map_or(1, |p| p.clamp(-2, 2));
            tracing::info!(priority, "XMA decoder: thread (ENGINEHOOK_XMA_PRIORITY)");
            std::thread::Builder::new()
                .name("eh-xma".into())
                .spawn(move || {
                    #[cfg(windows)]
                    {
                        if priority != 0 {
                            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
                            unsafe { SetThreadPriority(GetCurrentThread(), priority) };
                        }
                        enginehook_host::cpus::place_current(enginehook_host::cpus::Work::Waited);
                    }
                    // Woken by every kick (enable, advance read). The title
                    // marks input valid in the context without a kick, so a
                    // voice with output room is looked at again before the
                    // audio it has buffered runs out.
                    loop {
                        #[cfg(feature = "diagnostics")]
                        voice_log(&xma());
                        // The read guard ends here: the thread never sleeps
                        // holding the context table.
                        let wait = xma().pump();
                        match wait {
                            Some(wait) => std::thread::park_timeout(wait),
                            None => std::thread::park(),
                        }
                    }
                })
                .map_or_else(|_| std::thread::current(), |h| h.thread().clone())
        })
        .unpark();
}

pub(super) fn xma_command(command: u32, word: impl Fn(usize) -> Option<u32>) -> bool {
    let xma = xma();
    match command {
        ENABLE_XMA => xma.enable(word(0).unwrap_or(u32::MAX)),
        DISABLE_XMA => xma.disable(word(0).unwrap_or(u32::MAX)),
        ENABLE_XMAS | DISABLE_XMAS => {
            for i in 0..xma.voices.len() as u32 {
                if word(i as usize / 32).unwrap_or(0) & (1 << (i % 32)) != 0 {
                    match command {
                        ENABLE_XMAS => xma.enable(i),
                        _ => xma.disable(i),
                    }
                }
            }
        }
        ADVANCE_XMA_READ => xma.advance_read(word(0).unwrap_or(u32::MAX), word(1).unwrap_or(0)),
        _ => return false,
    }
    true
}
