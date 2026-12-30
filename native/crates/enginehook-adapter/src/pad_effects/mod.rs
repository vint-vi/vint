//! Seam `input/pad-effects`: what the title orders of a pad beyond its grip
//! motors (the light's colour, what each trigger does against the finger)
//! reaches the pads of the PC.
//!
//! The title builds small effect objects and sends each to a pad through one
//! function; its own pad code then acts on those for the grip motors and
//! lets the others pass unused. The three calls of that function come here:
//! the object is decoded once into a plain order ([`decode`]), the order is
//! stored for the player ([`enginehook_pads::orders`], one atomic store), and
//! the title's function runs as before. Nothing is written to a pad on this
//! thread.

mod decode;
mod install;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_pads::orders;

use decode::Order;

pub use install::{audit, install, install_table};

/// Seam of the title's pad effects.
pub const SEAM: &str = "input/pad-effects";

const NOT_INSTALLED: Refusal = Refusal::new("pad-effects-hook-without-install");
const UNKNOWN_PAD: Refusal = Refusal::new("pad-effects-unknown-pad");

/// An effect object: its target, and where its values start.
const TARGET: usize = 0x8;
const VALUES: usize = 0x10;
/// The title's pads: four objects in a row, this far apart.
const PADS: usize = 4;
const PAD_SIZE: usize = 0x4B0;

/// The title's function that sends an effect to a pad, and the first of its
/// pads; set by `install`.
static SEND: AtomicUsize = AtomicUsize::new(0);
static FIRST_PAD: AtomicUsize = AtomicUsize::new(0);

/// Which of the title's pads `pad` is, given the first of them.
fn player_of(pad: usize, first: usize) -> Option<usize> {
    let offset = pad.checked_sub(first)?;
    (first != 0 && offset % PAD_SIZE == 0 && offset / PAD_SIZE < PADS).then_some(offset / PAD_SIZE)
}

/// In place of the title's `send(pad, effect)`, on the title's thread.
extern "system" fn send(pad: usize, effect: usize) {
    let title = SEND.load(Ordering::Acquire);
    if title == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    if effect != 0 {
        take(pad, effect);
    }
    // SAFETY: the function this call named, with the call's own arguments.
    let title = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize)>(title) };
    title(pad, effect);
}

/// Reads one effect object and stores its order for the pad's player.
fn take(pad: usize, effect: usize) {
    // SAFETY: an object the title built and is sending: its table first, the
    // kind's getter second in the table, as the title's own pad code calls it.
    let kind = unsafe {
        let table = (effect as *const *const usize).read();
        std::mem::transmute::<usize, extern "system" fn(usize) -> i32>(table.add(1).read())(effect)
    };
    // SAFETY: every effect object has its target here.
    let target = unsafe { ((effect + TARGET) as *const u32).read() };
    let mut values = [0u8; 11];
    let values = &mut values[..decode::values(kind)];
    // SAFETY: the bytes the constructor of this kind writes, no more.
    unsafe { std::ptr::copy_nonoverlapping((effect + VALUES) as *const u8, values.as_mut_ptr(), values.len()) };
    let player = player_of(pad, FIRST_PAD.load(Ordering::Relaxed));
    let order = decode::decode(kind, target, values).and_then(|order| Ok((player.ok_or(UNKNOWN_PAD)?, order)));
    if first(kind, target) {
        said(kind, target, player, values, order.err());
    }
    let Ok((player, order)) = order else { return };
    match order {
        Order::Motor => {}
        Order::Light(colour) => {
            orders::light(player, colour);
            if let Some(colour) = colour.filter(|_| !PULSE_SAID.load(Ordering::Relaxed)) {
                pulse(colour);
            }
        }
        Order::Trigger(side, effect) => orders::trigger(player, side, effect),
    }
}

/// One bit for each kind (0 to 15) and target (0 to 7) seen.
static SEEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether this is the first effect of `kind` for `target`; any beyond the
/// table count as one.
fn first(kind: i32, target: u32) -> bool {
    let bit = (kind.clamp(0, 15) as u32) * 8 + target.min(7);
    let (word, bit) = (&SEEN[(bit / 64) as usize], 1u64 << (bit % 64));
    word.load(Ordering::Relaxed) & bit == 0 && word.fetch_or(bit, Ordering::Relaxed) & bit == 0
}

/// One line for the first effect of a kind for a target: what the title
/// sends, and the name of the refusal when it is not carried out.
#[cold]
fn said(kind: i32, target: u32, player: Option<usize>, values: &[u8], refused: Option<Refusal>) {
    let values = values.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    match refused {
        None => tracing::info!(kind, target, ?player, values, "pad-effects: first effect of this kind for this target"),
        Some(refusal) => tracing::warn!(
            kind,
            target,
            ?player,
            values,
            refusal = refusal.name(),
            "pad-effects: an effect that is not carried out (said once for its kind and target)"
        ),
    }
}

static PULSE_SAID: AtomicBool = AtomicBool::new(false);
static PULSE: Mutex<Pulse> = Mutex::new(Pulse { last: 0, rising: false, peak: None });

/// A light that changes with every update: how bright it was, whether it was
/// getting brighter, and when it was last brightest.
struct Pulse {
    last: u32,
    rising: bool,
    peak: Option<Instant>,
}

impl Pulse {
    /// Takes the next brightness at `now`; the time between two peaks, once
    /// the second is passed.
    fn step(&mut self, bright: u32, now: Instant) -> Option<std::time::Duration> {
        let (was_rising, last) = (self.rising, std::mem::replace(&mut self.last, bright));
        if bright == last {
            return None;
        }
        self.rising = bright > last;
        if !was_rising || self.rising {
            return None;
        }
        self.peak.replace(now).map(|before| now.duration_since(before))
    }
}

/// Says once how long a pulse of the title's light is.
#[cold]
fn pulse(colour: [u8; 3]) {
    let bright = colour.iter().map(|&c| u32::from(c)).sum();
    let period = PULSE.lock().unwrap_or_else(PoisonError::into_inner).step(bright, Instant::now());
    if let Some(period) = period
        && !PULSE_SAID.swap(true, Ordering::Relaxed)
    {
        tracing::info!(period_ms = period.as_millis() as u64, "pad-effects: the title pulses the light; one pulse lasts this long");
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_pad_is_one_of_the_titles_four_or_unknown() {
        let first = 0x1000_0000;
        assert_eq!(player_of(first, first), Some(0));
        assert_eq!(player_of(first + 3 * PAD_SIZE, first), Some(3));
        assert_eq!(player_of(first + 4 * PAD_SIZE, first), None);
        assert_eq!(player_of(first + 8, first), None);
        assert_eq!(player_of(first - PAD_SIZE, first), None);
        assert_eq!(player_of(first, 0), None, "not installed");
    }

    #[test]
    fn each_kind_and_target_is_first_once() {
        // Kinds and targets no other test of this program sends.
        assert!(first(14, 6));
        assert!(!first(14, 6));
        assert!(first(14, 7) && !first(14, 9), "targets beyond the table count as one");
        assert!(first(15, 6) && !first(99, 6));
    }

    #[test]
    fn a_pulse_is_the_time_between_two_peaks() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut pulse = Pulse { last: 0, rising: false, peak: None };
        let mut said = Vec::new();
        for (ms, bright) in [(0, 10), (100, 50), (200, 90), (300, 60), (400, 20), (500, 20), (600, 70), (700, 95), (800, 40)] {
            said.extend(pulse.step(bright, at(ms)));
        }
        assert_eq!(said, [Duration::from_millis(500)], "peaks passed at 300 and at 800");
        // A fixed colour sent again and again is no pulse.
        let mut fixed = Pulse { last: 0, rising: false, peak: None };
        assert!((0..10).all(|n| fixed.step(300, at(n * 16)).is_none()));
    }
}
