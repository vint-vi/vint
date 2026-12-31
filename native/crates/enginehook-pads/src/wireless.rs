//! DualSense Bluetooth haptic audio. Wire format and signed sample scale
//! follow the Windows ds5-bt-haptics bridge (itself based on DS5Dongle):
//! https://github.com/yyusvf/ds5-bt-haptics/tree/3b07d4e0978dcf6924ea3d6c9b89f78dd03b3dac/DS5BtHaptics
//! The mixer already supplies the two actuator channels. No virtual USB
//! device, microphone, speaker or headset stream is involved.

use std::sync::LazyLock;

use crate::playstation::out::crc32;

const STRIDE: usize = 16; // 48 kHz to 3 kHz
const SAMPLES: usize = 32;
const INPUT: usize = SAMPLES * STRIDE;
const HISTORY: usize = 192;

// Unit-gain Blackman-windowed sinc. The filter delays both actuators by
// 96 input samples (2 ms). Evaluate only the output samples we keep.
static WEIGHTS: LazyLock<[f64; HISTORY + 1]> = LazyLock::new(|| {
    use std::f64::consts::PI;
    let cutoff = 2.0 * PI * 900.0 / 48_000.0;
    let taps = std::array::from_fn(|i| {
        let x = i as f64 - (HISTORY / 2) as f64;
        let angle = 2.0 * PI * x / HISTORY as f64;
        let window = 0.42 + 0.5 * angle.cos() + 0.08 * (2.0 * angle).cos();
        let value = if x == 0.0 {
            cutoff
        } else {
            (cutoff * x).sin() / x
        };
        value * window
    });
    let sum: f64 = taps.iter().sum();
    taps.map(|tap| tap / sum)
});

/// One instance per uninterrupted stream, owned by the output worker.
pub(crate) struct Encoder {
    samples: [[f32; 2]; HISTORY + INPUT],
}

impl Default for Encoder {
    fn default() -> Self {
        Self {
            samples: [[0.0; 2]; HISTORY + INPUT],
        }
    }
}

impl Encoder {
    /// Two consecutive mixer blocks make one 32-sample stereo frame.
    /// Rejected input leaves the previous filter history intact.
    pub(crate) fn offer(&mut self, samples: &[[f32; 2]], gain: f32) -> Option<[u8; 64]> {
        if samples.len() != INPUT || !gain.is_finite() || gain < 0.0 {
            return None;
        }
        for (dst, src) in self.samples[HISTORY..].iter_mut().zip(samples) {
            *dst = src.map(|v| if v.is_finite() { v } else { 0.0 });
        }
        let taps = &*WEIGHTS;
        let mut block = [0; SAMPLES * 2];
        for (i, pair) in block.chunks_exact_mut(2).enumerate() {
            let end = HISTORY + (i + 1) * STRIDE;
            let window = &self.samples[end - taps.len()..end];
            let mut channels = [0.0; 2];
            for (&weight, &[left, right]) in taps.iter().zip(window) {
                channels[0] += weight * f64::from(left);
                channels[1] += weight * f64::from(right);
            }
            // Rust's float-to-i8 conversion truncates and saturates.
            pair.copy_from_slice(&channels.map(|v| (v as f32 * 127.0 * gain) as i8 as u8));
        }
        self.samples.copy_within(INPUT.., 0);
        Some(block)
    }
}

// Keep the checksum at the end of the actual report even when Windows
// needs additional padding in the buffer passed to WriteFile.
fn finish(sequence: u8, mut report: [u8; 142]) -> [u8; 142] {
    report[0] = 0x32;
    report[1] = (sequence & 15) << 4;
    report[2] = 0x91;
    let crc = crc32(&[&[0xa2], &report[..138]]);
    report[138..].copy_from_slice(&crc.to_le_bytes());
    report
}

/// Audio control only. This consumes a report sequence but no audio frame.
pub(crate) fn start(sequence: u8) -> [u8; 142] {
    let mut report = [0; 142];
    report[3..5].copy_from_slice(&[1, 2]);
    finish(sequence, report)
}

/// The transport owns the four-bit sequence shared with effects and the
/// separate eight-bit frame counter. A successful pair advances them by 1 and 2.
pub(crate) fn audio_pair(
    sequence: u8,
    counter: u8,
    first: &[u8; 64],
    second: &[u8; 64],
) -> [u8; 142] {
    let mut report = [0; 142];
    report[3..10].copy_from_slice(&[4, 0x66, 48, 48, counter, 0xd2, 64]);
    report[10..74].copy_from_slice(first);
    report[74..138].copy_from_slice(second);
    finish(sequence, report)
}

#[cfg(test)]
pub(crate) fn audio(sequence: u8, counter: u8, block: &[u8; 64]) -> [u8; 142] {
    let mut report = [0; 142];
    report[3..10].copy_from_slice(&[4, 0x66, 48, 48, counter, 0x92, 64]);
    report[10..74].copy_from_slice(block);
    finish(sequence, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bluetooth_reports_have_wire_length_and_independent_crc_vectors() {
        // Golden checksums from zlib.crc32(0xa2 followed by bytes 0..138).
        let init = start(16);
        assert_eq!(init[..5], [0x32, 0, 0x91, 1, 2]);
        assert_eq!(init[5..138], [0; 133]);
        assert_eq!(init[138..], 0x49a7_07de_u32.to_le_bytes());

        let samples = std::array::from_fn(|i| if i % 2 == 0 { 64 } else { 192 });
        let single = audio(15, 255, &samples);
        assert_eq!(
            single[..10],
            [0x32, 0xf0, 0x91, 4, 0x66, 48, 48, 255, 0x92, 64]
        );
        assert_eq!(single[10..74], samples);
        assert_eq!(single[74..138], [0; 64]);
        assert_eq!(single[138..], 0x73b0_5083_u32.to_le_bytes());

        let first = std::array::from_fn(|i| i as u8);
        let second = std::array::from_fn(|i| (64 + i) as u8);
        let pair = audio_pair(31, 254, &first, &second);
        assert_eq!(
            pair[..10],
            [0x32, 0xf0, 0x91, 4, 0x66, 48, 48, 254, 0xd2, 64]
        );
        assert_eq!(pair[10..74], first);
        assert_eq!(pair[74..138], second);
        assert_eq!(pair[138..], 0xccfe_373a_u32.to_le_bytes());

        // Match the Windows bridge's SelfTest.cs vector for the initial
        // double frame, signed samples -64 through 63 on the wire.
        let negative = std::array::from_fn(|i| (i as i8 - 64) as u8);
        let pair = audio_pair(0, 0, &negative, &first);
        assert_eq!(pair[138..], 0x0734_dcfe_u32.to_le_bytes());
    }

    #[test]
    fn signed_stereo_clips_and_nonfinite_channels_do_not_poison_the_stream() {
        let mut encoder = Encoder::default();
        for (source, gain, expected) in [
            ([0.5, -0.5], 1.0, [63, 193]),
            ([0.75, -0.75], 2.0, [127, 128]),
            ([f32::NAN, -1.0], 1.0, [0, 129]),
            ([1.0, f32::INFINITY], 1.0, [127, 0]),
        ] {
            let block = encoder.offer(&[source; INPUT], gain).unwrap();
            assert!(block[24..].chunks_exact(2).all(|pair| pair == expected));
        }
    }

    #[test]
    fn an_impulse_crosses_the_packet_boundary_even_after_rejected_input() {
        let mut encoder = Encoder::default();
        let mut source = [[0.0; 2]; INPUT];
        source[INPUT - 1][0] = 1.0;
        encoder.offer(&source, 1.0).unwrap();
        assert!(encoder.offer(&source[..INPUT / 2], 1.0).is_none());
        assert!(encoder.offer(&source, f32::NAN).is_none());
        let tail = encoder.offer(&[[0.0; 2]; INPUT], 1.0).unwrap();
        assert!(
            tail[10] >= 4,
            "impulse peak must appear 96 input samples later"
        );
        assert!(tail.iter().skip(1).step_by(2).all(|&x| x == 0));
        assert_eq!(tail[24..], [0; 40]);
    }

    #[test]
    fn preserve_road_frequencies_and_reject_aliases_before_decimation() {
        let mut encoder = Encoder::default();
        let mut power = [0.0; 2];
        for packet in 0..4 {
            let source: [[f32; 2]; INPUT] = std::array::from_fn(|i| {
                let t = (packet * INPUT + i) as f32 * std::f32::consts::TAU / 48_000.0;
                [(300.0 * t).sin(), (2_700.0 * t).sin()]
            });
            let block = encoder.offer(&source, 1.0).unwrap();
            for pair in block.chunks_exact(2).skip(if packet == 0 { 12 } else { 0 }) {
                for ch in 0..2 {
                    power[ch] += (pair[ch] as i8 as f32).powi(2);
                }
            }
        }
        assert!((power[0] / 116.0_f32).sqrt() > 87.0);
        assert_eq!(power[1], 0.0, "2.7 kHz must not alias to 300 Hz");
    }
}
