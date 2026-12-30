use enginehook_seam::sitetable::ImageIdentity;

use crate::title_rows::{Missing, row};

/// Where the title keeps the figures of its frame timing.
pub struct Timers {
    /// The frame time, in microseconds.
    pub frame_us: usize,
    /// The frame limiter's switch.
    pub limiter_on: usize,
    pub timers: [usize; 7],
}

/// The title's timers on the image `observed`.
pub fn timers(observed: &ImageIdentity) -> Result<Timers, Missing> {
    let row = row("timer-longest-step", observed)?;
    let mut timers = [0; 7];
    for (index, timer) in timers.iter_mut().enumerate() {
        *timer = row.field(&format!("timer_{index}_rva"))?;
    }
    Ok(Timers { frame_us: row.field("frame_us_rva")?, limiter_on: row.field("limiter_on_rva")?, timers })
}

pub fn max_step_on() -> bool {
    std::env::var_os("ENGINEHOOK_MAX_STEP").is_none_or(|v| v != "0")
}

/// The rip-relative operand of the instruction that ends at `next` and reads
/// `target`.
fn step_displacement(next: usize, target: usize) -> Option<[u8; 4]> {
    let disp = i32::try_from(target as i64 - next as i64).ok()?;
    Some(disp.to_le_bytes())
}

#[cfg(windows)]
pub unsafe fn apply_max_step(base: usize, size: usize, observed: &ImageIdentity) -> Result<(), String> {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let row = row("timer-longest-step", observed).map_err(|why| why.to_string())?;
    let target = row.field("quarter_second_rva").map_err(|why| why.to_string())?;
    if target + 4 > size {
        return Err("outside the image".to_owned());
    }
    if !unsafe { row.is_in(base, size) } {
        return Err("the title's bytes differ".to_owned());
    }
    let longest = unsafe { ((base + target) as *const f32).read_unaligned() };
    if longest != 0.25 {
        return Err("the title's constant differs".to_owned());
    }
    let disp = step_displacement(row.at + row.bytes().len(), target).ok_or("too far")?;
    let at = base + row.at + row.bytes().len() - 4;
    let mut old = 0;
    if unsafe { VirtualProtect(at as *const _, 4, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return Err("Windows would not make it writable".to_owned());
    }
    unsafe { std::ptr::copy_nonoverlapping(disp.as_ptr(), at as *mut u8, 4) };
    let mut back = 0;
    unsafe {
        VirtualProtect(at as *const _, 4, old, &mut back);
        FlushInstructionCache(GetCurrentProcess(), at as *const _, 4);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::title_rows::known;

    #[test]
    fn the_longest_step_points_at_the_quarter_second() {
        let row = row("timer-longest-step", &known()).unwrap();
        let next = row.at + row.bytes().len();
        assert_eq!(row.leads_to(), 0x6159ec0);
        assert_eq!(step_displacement(next, 0x6159ec0).as_ref().map(|d| &d[..]), Some(&row.bytes()[4..]));
        assert_eq!(step_displacement(next, row.field("quarter_second_rva").unwrap()), Some([0x57, 0x3c, 0xf3, 0x03]));
        assert_eq!(step_displacement(0, usize::MAX / 2), None);
    }

    #[test]
    fn the_timers_are_all_named() {
        let timers = timers(&known()).unwrap();
        assert!(timers.timers.iter().all(|&rva| rva != 0));
        assert!(super::timers(&ImageIdentity::unknown()).is_err());
    }
}
