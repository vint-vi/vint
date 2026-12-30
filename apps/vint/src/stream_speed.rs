//! How fine the title may ask for newly approached textures while the
//! player drives fast (`VINT_STREAM_SPEED`).
//!
//! From 28 m/s in a land vehicle the title lowers every rising band
//! (`vint_game::hooks` `StreamMotion` has its rule): what is large and
//! ahead stops one level short of the finest, what is seen while the
//! camera is turned off the travel stops two short, and the rest gets the
//! coarsest only. That spares a console's drive. Here it leaves the road
//! under the car coarse until the car slows.
//!
//! `VINT_STREAM_SPEED`:
//! - `0`: the title's function, untouched;
//! - `count`: the title's rule, counted;
//! - unset or `1`: large surfaces keep the band their distance asks for while the
//!   camera looks along the travel; the rest is the title's rule;
//! - `2`: as `1`, and so do requests that come without a size;
//! - `3`: everything keeps its band while the camera looks along the travel.
//!
//! The title's distance bands, view caps, memory budget and job limits all
//! still apply to what is asked. The counts are logged when the variable
//! is set.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Count,
    Large,
    LargeAndUnsized,
    Ahead,
}

fn mode_of(value: Option<&str>) -> Option<Mode> {
    match value.map(str::trim) {
        Some("count") => Some(Mode::Count),
        Some("2") => Some(Mode::LargeAndUnsized),
        Some("3") => Some(Mode::Ahead),
        Some("0") => None,
        _ => Some(Mode::Large),
    }
}

/// What a request is of, as the title's rule sorts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    Unsized,
    Small,
    Large,
}

/// The size from which the title's rule takes a thing as large.
const LARGE: f32 = 7.0;

fn sort(size: Option<f32>) -> Of {
    match size {
        None => Of::Unsized,
        // As the title compares: an unordered size is small.
        Some(s) if s >= LARGE => Of::Large,
        Some(_) => Of::Small,
    }
}

/// The title's answer for a rising band at speed.
fn title_band(new: u8, of: Of, turned: bool) -> u8 {
    match of {
        Of::Unsized | Of::Small => 0,
        Of::Large if turned => 1,
        Of::Large => new.min(2),
    }
}

fn band(mode: Mode, new: u8, of: Of, turned: bool) -> u8 {
    let keep = !turned
        && match mode {
            Mode::Count => false,
            Mode::Large => of == Of::Large,
            Mode::LargeAndUnsized => of != Of::Small,
            Mode::Ahead => true,
        };
    if keep {
        new
    } else {
        title_band(new, of, turned)
    }
}

/// 1 to 4: the mode; set before the hook is placed.
static MODE: AtomicUsize = AtomicUsize::new(0);
/// The title's motion state, in the image.
static MOTION: AtomicUsize = AtomicUsize::new(0);

/// Rising requests: seen in all, seen at speed, then at speed by kind
/// (unsized, small, large) and with the camera turned; those the title's
/// rule lowers; those kept from it.
static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
/// Whether the counts are logged: the variable is set.
static SAYS: AtomicBool = AtomicBool::new(false);
/// When the counts were last said, in ms from the first request.
static SAID: AtomicU64 = AtomicU64::new(0);
const SAY_EVERY_MS: u64 = 5000;

fn say(speed: f32) {
    static START: OnceLock<Instant> = OnceLock::new();
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    let last = SAID.load(Relaxed);
    if now < last + SAY_EVERY_MS || SAID.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let [rising, fast, unsized_, small, large, turned, lowered, kept] =
        std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    tracing::info!(
        "stream speed: {speed:.1} m/s now; {rising} rising requests, {fast} at speed \
         ({unsized_} unsized, {small} small, {large} large; {turned} with the camera turned): \
         the title's rule lowers {lowered}, {kept} of them kept"
    );
}

/// In place of `tex_stream_band_motion_demote_q(new, current, record)`:
/// the bands in cl and dl, the owner's record or null in r8, the band in
/// eax. Its callers read al or the whole register, so the result is
/// zero-extended as the title's is.
extern "system" fn motion_band(new: u8, current: u8, record: *const u8) -> u32 {
    if new <= current {
        return u32::from(new);
    }
    COUNTS[0].fetch_add(1, Relaxed);
    let motion = MOTION.load(Relaxed) as *const u8;
    // SAFETY: the title's motion state, inside its image, read as the
    // function this stands in for reads it.
    let (speed, driving, turned, threshold) = unsafe {
        (
            motion.add(0x10).cast::<f32>().read_volatile(),
            motion.add(0x1D).read_volatile() == 1,
            motion.add(0x20).read_volatile() != 0,
            motion.add(0x30).cast::<f32>().read_volatile(),
        )
    };
    if SAYS.load(Relaxed) {
        say(speed);
    }
    // As the title compares: an unordered speed is below.
    if !driving || !(speed >= threshold) {
        return u32::from(new);
    }
    let size = if record.is_null() {
        None
    } else {
        // SAFETY: the record the title passed, alive through its own call,
        // read as the function this stands in for reads it.
        Some(unsafe { record.add(0xC8).cast::<f32>().read_unaligned() })
    };
    let of = sort(size);
    let mode = match MODE.load(Relaxed) {
        2 => Mode::Large,
        3 => Mode::LargeAndUnsized,
        4 => Mode::Ahead,
        _ => Mode::Count,
    };
    let title = title_band(new, of, turned);
    let result = band(mode, new, of, turned);
    COUNTS[1].fetch_add(1, Relaxed);
    COUNTS[2 + of as usize].fetch_add(1, Relaxed);
    COUNTS[5].fetch_add(u64::from(turned), Relaxed);
    COUNTS[6].fetch_add(u64::from(title < new), Relaxed);
    COUNTS[7].fetch_add(u64::from(result > title), Relaxed);
    u32::from(result)
}

/// Replaces the title's rule in the image at `base` unless
/// `VINT_STREAM_SPEED` is `0`. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let value = std::env::var("VINT_STREAM_SPEED").ok();
    let Some(mode) = mode_of(value.as_deref()) else {
        return;
    };
    let Some(m) = vint_game::hooks::hooks(blake3_hex).and_then(|h| h.stream_motion) else {
        tracing::warn!("stream speed: no hook for this build; the title's rule stays");
        return;
    };
    SAYS.store(value.is_some(), Relaxed);
    MODE.store(mode as usize + 1, Relaxed);
    MOTION.store(base + m.motion, Relaxed);
    let f = m.demote;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, its entry compared by
    // the call; the replacement has the function's signature and no title code runs yet.
    match unsafe { vint_loader::replace(base + f.rva, f.entry, motion_band as *const () as usize) }
    {
        Ok(()) => tracing::info!("stream speed: {mode:?}, at title+{:#x}", f.rva),
        Err(e) => tracing::warn!(
            "stream speed: title+{:#x} not replaced: {e}; the title's rule stays",
            f.rva
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_things_ahead_are_kept_unless_told_otherwise() {
        for default in [None, Some(""), Some("on"), Some("4")] {
            assert_eq!(mode_of(default), Some(Mode::Large));
        }
        assert_eq!(mode_of(Some("0")), None);
        assert_eq!(mode_of(Some(" 0 ")), None);
        assert_eq!(mode_of(Some("count")), Some(Mode::Count));
        assert_eq!(mode_of(Some("1")), Some(Mode::Large));
        assert_eq!(mode_of(Some(" 2 ")), Some(Mode::LargeAndUnsized));
        assert_eq!(mode_of(Some("3")), Some(Mode::Ahead));
    }

    #[test]
    fn sizes_sort_as_the_title_sorts_them() {
        assert_eq!(sort(None), Of::Unsized);
        assert_eq!(sort(Some(6.99)), Of::Small);
        assert_eq!(sort(Some(7.0)), Of::Large);
        assert_eq!(sort(Some(f32::NAN)), Of::Small);
    }

    #[test]
    fn counting_answers_as_the_title() {
        for new in 1..=3 {
            for turned in [false, true] {
                for of in [Of::Unsized, Of::Small, Of::Large] {
                    assert_eq!(
                        band(Mode::Count, new, of, turned),
                        title_band(new, of, turned)
                    );
                }
            }
        }
        assert_eq!(title_band(3, Of::Large, false), 2);
        assert_eq!(title_band(1, Of::Large, false), 1);
        assert_eq!(title_band(3, Of::Large, true), 1);
        assert_eq!(title_band(3, Of::Unsized, false), 0);
    }

    #[test]
    fn only_what_is_ahead_is_kept_and_nothing_is_raised_past_the_ask() {
        for new in 1..=3 {
            assert_eq!(band(Mode::Large, new, Of::Large, false), new);
            assert_eq!(band(Mode::Large, new, Of::Unsized, false), 0);
            assert_eq!(band(Mode::LargeAndUnsized, new, Of::Unsized, false), new);
            assert_eq!(band(Mode::Large, new, Of::Small, false), 0);
            assert_eq!(band(Mode::LargeAndUnsized, new, Of::Small, false), 0);
            assert_eq!(band(Mode::Ahead, new, Of::Small, false), new);
            for mode in [Mode::Large, Mode::LargeAndUnsized, Mode::Ahead] {
                for of in [Of::Unsized, Of::Small, Of::Large] {
                    assert_eq!(band(mode, new, of, true), title_band(new, of, true));
                }
            }
        }
    }

    #[test]
    fn a_band_that_does_not_rise_is_passed_on() {
        // Neither the record nor the motion state is read.
        assert_eq!(motion_band(1, 3, std::ptr::null()), 1);
        assert_eq!(motion_band(2, 2, std::ptr::null()), 2);
    }

    #[test]
    fn at_speed_the_state_and_record_are_read_where_the_title_reads_them() {
        #[repr(align(16))]
        struct Block([u8; 0x100]);
        let mut motion = Block([0; 0x100]);
        let mut record = Block([0; 0x100]);
        let put =
            |b: &mut Block, at: usize, v: f32| b.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut motion, 0x10, 30.0);
        put(&mut motion, 0x30, 28.0);
        motion.0[0x1D] = 1;
        put(&mut record, 0xC8, 40.0);
        MOTION.store(motion.0.as_ptr() as usize, Relaxed);
        MODE.store(Mode::Large as usize + 1, Relaxed);
        assert_eq!(motion_band(3, 0, record.0.as_ptr()), 3);
        assert_eq!(motion_band(3, 0, std::ptr::null()), 0);
        MODE.store(Mode::Count as usize + 1, Relaxed);
        assert_eq!(motion_band(3, 0, record.0.as_ptr()), 2);
    }
}
