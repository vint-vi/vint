use super::*;

pub(super) const ENABLE_XMA: u32 = 5;
pub(super) const ENABLE_XMAS: u32 = 6;
pub(super) const DISABLE_XMA: u32 = 7;
pub(super) const DISABLE_XMAS: u32 = 8;
pub(super) const ADVANCE_XMA_READ: u32 = 18;

pub(super) const BLOCK_BYTES: usize = 256;
pub(super) const SAMPLES_PER_BLOCK: usize = BLOCK_BYTES / 2;
pub(super) const INPUT_INVALID: u32 = 4;

pub(super) const CARRY_TAG: [u8; 4] = *b"VXO1";
pub(super) const CARRY_HEADER: usize = 10;

pub(super) fn carry_bytes(channels: usize) -> usize {
    CARRY_HEADER + xma::FRAME_SAMPLES / 2 * channels * 2
}

pub(super) fn save_carry(context: Context, decoder: &xma::Decoder) -> bool {
    let address = context.get(8);
    let channels = decoder.channels();
    if address == 0 {
        return false;
    }
    let Some(out) = heap_bytes(address, carry_bytes(channels)) else {
        return false;
    };
    let carry = decoder.carry();
    out[..4].copy_from_slice(&CARRY_TAG);
    out[4] = channels as u8;
    out[5] = 0;
    out[6..8].copy_from_slice(&carry.block_len[0].to_le_bytes());
    out[8..10].copy_from_slice(&carry.block_len[1].to_le_bytes());
    for (pair, s) in out[CARRY_HEADER..].as_chunks_mut::<2>().0.iter_mut().zip(&carry.samples) {
        pair.copy_from_slice(&s.to_le_bytes());
    }
    true
}

pub(super) fn resume_carry(context: Context, channels: usize, rate: u32) -> Option<xma::Decoder> {
    let address = context.get(8);
    if address == 0 {
        return None;
    }
    let bytes = heap_bytes(address, carry_bytes(channels))?;
    if bytes[..4] != CARRY_TAG || usize::from(bytes[4]) != channels {
        return None;
    }
    let carry = xma::Carry {
        block_len: [u16::from_le_bytes([bytes[6], bytes[7]]), u16::from_le_bytes([bytes[8], bytes[9]])],
        samples: bytes[CARRY_HEADER..].as_chunks::<2>().0.iter().map(|p| i16::from_le_bytes(*p)).collect(),
    };
    bytes[..4].fill(0);
    let mut decoder = xma::Decoder::new(channels, rate);
    decoder.resume(&carry).then_some(decoder)
}

pub(super) fn rate(context: Context) -> u32 {
    const RATES: [u32; 4] = [24_000, 32_000, 44_100, 48_000];
    RATES[context.field(1, 27, 2) as usize]
}

pub(super) struct Voice {
    pub(super) decoder: Option<xma::Decoder>,
    pub(super) pcm: VecDeque<i16>,
    pub(super) skip: usize,
    pub(super) ended: bool,
    pub(super) trace: Trace,
}

pub(super) struct Trace {
    pub(super) since: Instant,
    pub(super) produced: usize,
    pub(super) taken: usize,
    pub(super) takes: u32,
    pub(super) partial_takes: u32,
    pub(super) frames: u32,
    pub(super) bad_frames: u32,
    pub(super) peak: i16,
    pub(super) ended_ms: Option<u128>,
}

pub(super) struct Xma {
    pub(super) array: usize,
    pub(super) voices: Vec<Mutex<Option<Voice>>>,
}

impl Xma {
    pub(super) const EMPTY: Xma = Xma {
        array: 0,
        voices: Vec::new(),
    };
}

pub(super) static XMA: RwLock<Xma> = RwLock::new(Xma::EMPTY);

pub(super) fn xma() -> RwLockReadGuard<'static, Xma> {
    XMA.read().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy)]
pub(super) struct Context(pub(super) *mut u32);

impl Context {
    pub(super) fn get(self, word: usize) -> u32 {
        unsafe { self.0.add(word).read_volatile() }
    }

    pub(super) fn set(self, word: usize, value: u32) {
        unsafe { self.0.add(word).write_volatile(value) }
    }

    pub(super) fn field(self, word: usize, shift: u32, bits: u32) -> u32 {
        (self.get(word) >> shift) & ((1 << bits) - 1)
    }

    pub(super) fn set_field(self, word: usize, shift: u32, bits: u32, value: u32) {
        let mask = ((1u32 << bits) - 1) << shift;
        self.set(word, (self.get(word) & !mask) | ((value << shift) & mask));
    }

    pub(super) fn channels(self) -> usize {
        1 + self.field(1, 29, 1) as usize
    }
}

impl Xma {
    pub(super) fn context(&self, index: u32) -> Option<Context> {
        ((index as usize) < self.voices.len() && self.array != 0)
            .then(|| Context((self.array + index as usize * 64) as *mut u32))
    }

    pub(super) fn enable(&self, index: u32) {
        let Some(context) = self.context(index) else {
            return;
        };
        let mut slot = lock(&self.voices[index as usize]);
        enginehook_telemetry::count!(XMA_CONTEXTS_ENABLED);
        enginehook_telemetry::once! {
            tracing::info!(index, "first XMA context enabled: this title's audio uses XMA");
        }
        context.set_field(2, 26, 6, 0);
        tracing::debug!(
            index,
            words = ?(0..10).map(|w| format!("{:08x}", context.get(w))).collect::<Vec<_>>(),
            "XMA voice enabled"
        );
        #[cfg(feature = "diagnostics")]
        dump_input(index, context);
        let decoder = resume_carry(context, context.channels(), rate(context));
        if decoder.is_some() {
            tracing::debug!(index, "XMA voice goes on from its overlap buffer");
        }
        *slot = Some(Voice {
            decoder,
            pcm: VecDeque::new(),
            skip: context.field(1, 24, 3) as usize * xma::SUBFRAME_SAMPLES,
            ended: false,
            trace: Trace {
                since: Instant::now(),
                produced: 0,
                taken: 0,
                takes: 0,
                partial_takes: 0,
                frames: 0,
                bad_frames: 0,
                peak: 0,
                ended_ms: None,
            },
        });
        drop(slot);
        wake_decoder();
    }

    pub(super) fn disable(&self, index: u32) {
        let Some(context) = self.context(index) else {
            return;
        };
        let Some(voice) = lock(&self.voices[index as usize]).take() else {
            return;
        };
        let t = &voice.trace;
        tracing::debug!(
            index,
            ms = t.since.elapsed().as_millis(),
            produced = t.produced,
            taken = t.taken * SAMPLES_PER_BLOCK / context.channels(),
            takes = t.takes,
            partial_takes = t.partial_takes,
            frames = t.frames,
            bad_frames = t.bad_frames,
            peak = t.peak,
            input_ended_ms = ?t.ended_ms,
            read_bit = context.field(2, 0, 26),
            input_bits = context.field(0, 0, 12) * xma::PACKET_BYTES as u32 * 8,
            "XMA voice disabled"
        );
    }

    pub(super) fn advance_read(&self, index: u32, blocks: u32) {
        let Some(context) = self.context(index) else {
            return;
        };
        let mut slot = lock(&self.voices[index as usize]);
        let size = context.field(0, 22, 5).max(1);
        let read = (context.field(9, 0, 5) + blocks % size) % size;
        context.set_field(9, 0, 5, read);
        if blocks > 0 {
            context.set_field(1, 31, 1, 1);
        }
        if let Some(voice) = &mut *slot {
            let t = &mut voice.trace;
            t.taken += blocks as usize;
            t.takes += 1;
            t.partial_takes += u32::from(blocks < size);
        }
        drop(slot);
        wake_decoder();
    }

    /// Decodes every enabled voice into its output room. Answers how long
    /// the decoder may sleep before a voice with output room needs another
    /// look, `None` when no voice has room (only a kick can give it some).
    pub(super) fn pump(&self) -> Option<std::time::Duration> {
        let start = Instant::now();
        let mut active = 0;
        let mut wait: Option<std::time::Duration> = None;
        for index in 0..self.voices.len() as u32 {
            if let (Some(context), Some(voice)) =
                (self.context(index), &mut *lock(&self.voices[index as usize]))
            {
                pump(context, voice);
                active += 1;
                let size = context.field(0, 22, 5);
                if size != 0 && context.field(1, 31, 1) == 1 {
                    let buffered = (context.field(0, 27, 5) % size + size - context.field(9, 0, 5) % size) % size;
                    let this = refill_wait(buffered, context.channels(), rate(context));
                    wait = Some(wait.map_or(this, |w| w.min(this)));
                }
            }
        }
        let took = start.elapsed();
        if took.as_millis() >= 4 {
            tracing::debug!(active, ms = took.as_millis(), "slow XMA decoding pass");
        }
        wait
    }
}
