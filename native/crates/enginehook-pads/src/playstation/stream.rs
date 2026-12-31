//! One Bluetooth output queue per opted-in DualSense. Neither a delayed HID
//! write nor audio filtering can block input or the title's mixer.
use std::time::{Duration, Instant};

use super::Sony;
use super::out::{self, Out};
use crate::haptics::{self, Wireless};
use crate::settings::Strength;
use crate::wireless::{self, Encoder};

const PERIOD: Duration = Duration::from_nanos(1_024_000_000_000 / 48_000);
type Pair = [[u8; 64]; 2];

struct Writer {
    length: usize,
    sequence: u8,
    counter: u8,
    sent: Out,
    first: bool,
    lit: Option<Instant>,
    strength: Strength,
    quiet: u8,
    failed: bool,
    padded: Vec<u8>,
}

impl Writer {
    fn new(length: usize, strength: Strength) -> Self {
        Self {
            length,
            sequence: 0,
            counter: 0,
            sent: Out::default(),
            first: true,
            lit: None,
            strength,
            quiet: 0,
            failed: false,
            padded: vec![0; length],
        }
    }

    fn advance(&mut self) {
        self.sequence = (self.sequence + 1) & 15;
    }

    fn effects(
        &mut self,
        mut wanted: Out,
        audio: bool,
        force: bool,
        write: &mut impl FnMut(&[u8]) -> bool,
    ) -> bool {
        wanted.audio = audio;
        if audio {
            // No rumble flags in any effects packet during audio playback.
            // Keep the trigger motor levels and the original mailbox intact.
            wanted.motors.low = 0;
            wanted.motors.high = 0;
        }
        if !force && !out::due(&self.sent, &wanted, self.lit.map(|t| t.elapsed())) {
            return true;
        }
        let packet = out::numbered(
            Sony::DualSense,
            true,
            self.length,
            &wanted,
            self.first,
            self.strength,
            self.sequence,
        );
        if !write(&packet) {
            return false;
        }
        if self.sent.light != wanted.light {
            self.lit = Some(Instant::now());
        }
        self.first = false;
        self.sent = wanted;
        self.advance();
        true
    }

    fn send(&mut self, packet: [u8; 142], write: &mut impl FnMut(&[u8]) -> bool) -> bool {
        // Windows needs the descriptor size. The CRC covers the actual
        // report only. Bytes following its checksum stay zero.
        self.padded[..142].copy_from_slice(&packet);
        if !write(&self.padded) {
            return false;
        }
        self.advance();
        true
    }

    fn pair(&mut self, wanted: Out, pair: &Pair, write: &mut impl FnMut(&[u8]) -> bool) -> bool {
        if pair.iter().flatten().all(|&v| v == 0) {
            // Drain a short tail, then give the game its ordinary grip
            // motors back. An idle mixer must not take them away.
            if !self.sent.audio || self.quiet >= 2 {
                return self.effects(wanted, false, false, write);
            }
            self.quiet += 1;
        } else {
            self.quiet = 0;
        }
        if !self.sent.audio && !self.send(wireless::start(self.sequence), write) {
            return false;
        }
        if !self.effects(wanted, true, false, write) {
            return false;
        }
        let packet = wireless::audio_pair(self.sequence, self.counter, &pair[0], &pair[1]);
        if !self.send(packet, write) {
            return false;
        }
        self.counter = self.counter.wrapping_add(2);
        true
    }

    fn update(
        &mut self,
        wanted: Out,
        available: bool,
        pair: Option<&Pair>,
        write: &mut impl FnMut(&[u8]) -> bool,
    ) {
        if self.failed || !available {
            self.effects(wanted, wanted.audio, false, write);
            return;
        }
        let ok = match pair {
            Some(frames) => self.pair(wanted, frames, write),
            None => self.effects(wanted, self.sent.audio, false, write),
        };
        if !ok {
            // Do not repeatedly stall on a device that rejects streaming.
            // A reconnect starts a new writer, counters and filter history.
            self.failed = true;
            tracing::warn!(
                "Bluetooth haptics: write failed, restoring ordinary rumble until reconnect"
            );
            self.effects(wanted, false, true, write);
        }
    }
}

fn next_tick(deadline: Instant, now: Instant) -> Instant {
    let next = deadline + PERIOD;
    // Never send a burst of stale audio after the writer was descheduled.
    if next <= now { now + PERIOD } else { next }
}

pub(super) fn run(
    id: u64,
    length: usize,
    state: impl Fn() -> Option<(Out, bool)>,
    mut write: impl FnMut(&[u8]) -> bool,
) {
    let mut writer = Writer::new(length, Strength::configured());
    let gain = haptics::gain_from_env();
    let mut source = None;
    let mut encoder = Encoder::default();
    let mut samples = [[0.0; 2]; 1024];
    let mut deadline = Instant::now();
    while let Some((wanted, connected)) = state() {
        let now = Instant::now();
        if !connected || writer.failed || !Wireless::available(id) {
            // Release the lease only after handing the actuators back.
            writer.update(wanted, false, None, &mut write);
            source = None;
            std::thread::park_timeout(PERIOD);
            continue;
        } else if source.is_none()
            && let Some(owner) = Wireless::claim(id)
        {
            // The previous USB endpoint can leave the HID side in audio
            // mode. Restore the current request until we have a fresh pair.
            writer.update(wanted, false, None, &mut write);
            source = Some(owner);
            encoder = Encoder::default();
            deadline = now + PERIOD;
        }
        let mut pair = None;
        if now >= deadline {
            deadline = next_tick(deadline, now);
            if let Some(input) = &mut source {
                let got = input.read(&mut samples);
                samples[got..].fill([0.0; 2]);
                if got > 0 || writer.sent.audio {
                    let (first, second) = samples.split_at(512);
                    pair = encoder
                        .offer(first, gain)
                        .zip(encoder.offer(second, gain))
                        .map(|(a, b)| [a, b]);
                }
            }
        }
        let before = writer.sent.audio;
        writer.update(wanted, source.is_some(), pair.as_ref(), &mut write);
        if !before && writer.sent.audio {
            tracing::debug!("Bluetooth DualSense audio haptics started");
        }
        if writer.failed {
            source = None;
        }
        std::thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
    }
    // The reader still owns the handle through join. Release any outstanding
    // trigger and grip request when leaving an otherwise live controller.
    writer.effects(Out::default(), false, false, &mut write);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motors::Motors;
    use crate::trigger::Trigger;

    fn grips() -> Out {
        Out {
            motors: Motors {
                low: 0x4000,
                high: 0x8000,
                ..Motors::OFF
            },
            ..Out::default()
        }
    }

    fn step(
        writer: &mut Writer,
        wanted: Out,
        available: bool,
        pair: Option<&Pair>,
    ) -> Vec<Vec<u8>> {
        let mut writes = Vec::new();
        writer.update(wanted, available, pair, &mut |bytes| {
            writes.push(bytes.to_vec());
            true
        });
        writes
    }

    #[test]
    fn interleaved_effects_and_audio_share_one_sequence_and_keep_crc_before_padding() {
        let mut writer = Writer::new(547, Strength::Strong);
        writer.sequence = 14;
        writer.counter = 254;
        let mut request = grips();
        let mut reports = step(&mut writer, request, true, Some(&[[1; 64], [2; 64]]));
        request.light = Some([12, 34, 56]);
        request.triggers[0] = Trigger::Weapon {
            start: 2,
            end: 5,
            strength: 7,
        };
        reports.extend(step(&mut writer, request, true, None));
        reports.extend(step(&mut writer, request, true, Some(&[[3; 64]; 2])));
        assert_eq!(
            reports.iter().map(|r| r[0]).collect::<Vec<_>>(),
            [0x32, 0x31, 0x32, 0x31, 0x32]
        );
        assert_eq!((reports[2][7], reports[4][7], writer.counter), (254, 0, 2));
        for (i, report) in reports.iter().enumerate() {
            assert_eq!(report.len(), 547);
            assert_eq!(report[1], ((14 + i as u8) & 15) << 4);
            let crc_at = if report[0] == 0x31 {
                assert_eq!(report[3] & 3, 0);
                assert_eq!(report[4] & 0x60, 0x60);
                assert_eq!(report[42], 1);
                assert_eq!(&report[5..7], &[0, 0]);
                74
            } else {
                138
            };
            let crc = out::crc32(&[&[0xa2], &report[..crc_at]]);
            assert_eq!(report[crc_at..crc_at + 4], crc.to_le_bytes());
            assert!(report[crc_at + 4..].iter().all(|&b| b == 0));
        }
        assert_eq!(&reports[3][47..50], &[12, 34, 56]);
        assert!(reports[3][13] == 0x25 || reports[3][24] == 0x25);
    }

    #[test]
    fn silence_returns_current_grip_request_and_a_new_burst_rearms() {
        let mut writer = Writer::new(142, Strength::Medium);
        let silent = Some(&[[0; 64]; 2]);
        let sound = Some(&[[42; 64]; 2]);
        assert!(step(&mut writer, Out::default(), true, silent).is_empty());
        assert_eq!(step(&mut writer, grips(), true, sound).len(), 3);
        for _ in 0..2 {
            assert_eq!(step(&mut writer, grips(), true, silent)[0][0], 0x32);
        }
        let handback = step(&mut writer, grips(), true, silent);
        assert_eq!(&handback[0][5..7], &[0x80, 0x40]);
        assert_eq!(handback[0][3] & 3, 3);
        assert!(step(&mut writer, grips(), true, silent).is_empty());
        assert_eq!(step(&mut writer, grips(), true, sound)[0][3..5], [1, 2]);
    }

    #[test]
    fn rejected_stream_falls_back_on_the_same_connection() {
        for reject in 0..3 {
            let mut writer = Writer::new(547, Strength::Weak);
            let mut writes = Vec::new();
            writer.update(grips(), true, Some(&[[1; 64]; 2]), &mut |bytes| {
                writes.push(bytes.to_vec());
                writes.len() != reject + 1
            });
            assert!(writer.failed && !writer.sent.audio);
            assert_eq!(writer.counter, 0);
            assert_eq!(writer.sequence as usize, reject + 1);
            let back = writes.last().unwrap();
            assert_eq!((back[0], back[3] & 3), (0x31, 3));
            assert_eq!(&back[5..7], &[0x80, 0x40]);
            assert!(step(&mut writer, grips(), true, Some(&[[1; 64]; 2])).is_empty());
        }
    }

    #[test]
    fn a_usb_twin_preserves_audio_but_an_unrelated_endpoint_does_not_own_this_pad() {
        let mut writer = Writer::new(547, Strength::Strong);
        let sound = Some(&[[1; 64]; 2]);
        step(&mut writer, grips(), true, sound);
        let twin = Out {
            audio: true,
            ..grips()
        };
        assert!(step(&mut writer, twin, false, None).is_empty());
        let ordinary = step(&mut writer, grips(), false, None);
        assert_eq!(ordinary[0][3] & 3, 3);
        assert_eq!(step(&mut writer, grips(), true, sound)[0][0], 0x32);
    }

    #[test]
    fn audio_clock_stays_on_sample_time_and_does_not_replay_late_packets() {
        let start = Instant::now();
        let mut next = start;
        for _ in 0..1500 {
            next = next_tick(next, next + Duration::from_millis(1));
        }
        assert!((next - start).abs_diff(Duration::from_secs(32)) < Duration::from_micros(1));
        let late = next + PERIOD * 5;
        assert_eq!(next_tick(next, late), late + PERIOD);
    }
}
